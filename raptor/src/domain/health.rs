//! Crash-free hours per distribution set (#192), estimated from when devices
//! contact raptor: polls, attribute uploads, crash and reboot reports, and the
//! feedback that marks a set installed.
//!
//! The time between two contacts is uptime of the installed set, unless it is
//! longer than [`GAPS`] polling intervals; then nothing is credited, as the
//! device may have been off. Uptime in a clock hour with a crash is not
//! crash-free. Everything goes by raptor's clock.
//!
//! Tracking never fails a request: [`contact`] logs its errors.

use crate::entity::{ds_health, target_uptime};
use crate::error::AppError;
use crate::state::AppState;
use crate::util::now_ms;
use sea_orm::sea_query::{Expr, ExprTrait, OnConflict};
use sea_orm::{
    ActiveValue::Set, ColumnTrait, ConnectionTrait, EntityTrait, QueryFilter, QuerySelect,
    TransactionTrait,
};
use std::time::Duration;

const HOUR_MS: i64 = 60 * 60 * 1000;
/// Polling intervals a device may stay silent and still count as up.
const GAPS: i64 = 3;
/// The most a poll waits for its tracking write.
const POLL_WAIT: Duration = Duration::from_millis(250);
/// Tries before giving up on a target that other requests keep updating.
const TRIES: usize = 5;

/// Reboot reasons that mean the device went down on a fault.
pub const ABNORMAL_REBOOTS: [&str; 8] = [
    "hardware_watchdog",
    "software_watchdog",
    "kernel_panic",
    "assertion",
    "cpu_fault",
    "memory_fault",
    "clock_fault",
    "security_fault",
];

/// What a contact says about the device.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Contact {
    /// It is up. A poll also carries the interval it was just told.
    Alive(Option<Duration>),
    /// It crashed while running the set `on`, which may be one it has not
    /// reported installed yet.
    Crash { on: Option<i64> },
    /// It rebooted, for a fault of the set `on` if `abnormal`.
    Reboot { abnormal: bool, on: Option<i64> },
}

/// Uptime to add to a set, and how much of it is not crash-free.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
struct Credit {
    uptime: i64,
    crashed: i64,
}

/// The arithmetic part of a `target_uptime` row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Clock {
    last_contact: i64,
    max_gap: i64,
    hour: i64,
    hour_ms: i64,
    hour_crashed: bool,
}

impl Clock {
    fn start(now: i64, max_gap: i64) -> Self {
        Self {
            last_contact: now,
            max_gap,
            hour: now.div_euclid(HOUR_MS),
            hour_ms: 0,
            hour_crashed: false,
        }
    }

    fn enter(&mut self, hour: i64) {
        if self.hour != hour {
            *self = Self {
                hour,
                hour_ms: 0,
                hour_crashed: false,
                ..*self
            };
        }
    }

    /// Moves to `now`, crediting the time since the last contact hour by hour.
    fn advance(&mut self, now: i64) -> Credit {
        let mut credit = Credit::default();
        if (0..=self.max_gap).contains(&(now - self.last_contact)) {
            let mut from = self.last_contact;
            while from < now {
                let hour = from.div_euclid(HOUR_MS);
                let to = Ord::min(now, (hour + 1) * HOUR_MS);
                self.enter(hour);
                self.hour_ms += to - from;
                credit.uptime += to - from;
                if self.hour_crashed {
                    credit.crashed += to - from;
                }
                from = to;
            }
        }
        self.enter(now.div_euclid(HOUR_MS));
        self.last_contact = now;
        credit
    }

    /// Marks the current hour, returning its uptime credited as crash-free
    /// until now.
    fn crash(&mut self) -> i64 {
        if std::mem::replace(&mut self.hour_crashed, true) {
            0
        } else {
            self.hour_ms
        }
    }
}

/// Records a contact from the target, whose installed set is now `ds_id`.
/// Does nothing while `[diagnostics]` is off. Never fails; the error is logged.
pub async fn contact(st: &AppState, target_id: i64, ds_id: Option<i64>, what: Contact) {
    if !st.cfg.diagnostics.enabled {
        return;
    }
    let work = track(st, target_id, ds_id, what);
    let result = match what {
        // The device is waiting, and the next poll makes up for a lost one.
        // Dropping `work` rolls its transaction back.
        Contact::Alive(_) => tokio::time::timeout(POLL_WAIT, work).await,
        _ => Ok(work.await),
    };
    match result {
        Ok(Ok(())) => {}
        Ok(Err(e)) => tracing::warn!(error = ?e, target_id, "uptime not tracked"),
        Err(_) => tracing::warn!(target_id, "uptime not tracked: database too slow"),
    }
}

async fn track(
    st: &AppState,
    target_id: i64,
    ds_id: Option<i64>,
    what: Contact,
) -> Result<(), AppError> {
    for _ in 0..TRIES {
        if try_track(st, target_id, ds_id, what).await? {
            return Ok(());
        }
    }
    Err(AppError::Conflict(
        "too many concurrent contacts from one target".into(),
    ))
}

/// `false` if another request updated the target first.
async fn try_track(
    st: &AppState,
    target_id: i64,
    ds_id: Option<i64>,
    what: Contact,
) -> Result<bool, AppError> {
    use target_uptime::Column as U;
    let row = target_uptime::Entity::find()
        .filter(U::TargetId.eq(target_id))
        .one(&st.db)
        .await?;
    let now = now_ms();
    let gap = |d: Duration| (d.as_millis() as i64).saturating_mul(GAPS);
    let told = match what {
        Contact::Alive(interval) => interval.map(gap),
        _ => None,
    };
    let (mut clock, tracked) = match &row {
        Some(r) => (
            Clock {
                last_contact: r.last_contact,
                max_gap: r.max_gap_ms,
                hour: r.hour,
                hour_ms: r.hour_ms,
                hour_crashed: r.hour_crashed,
            },
            r.ds_id,
        ),
        None => (Clock::start(now, gap(st.cfg.ddi.polling_duration())), None),
    };

    let credit = clock.advance(now);
    if tracked != ds_id {
        // Another set's crash doesn't spoil this one's hour.
        clock.hour_ms = 0;
        clock.hour_crashed = false;
    }
    let mut event = ds_health::ActiveModel::default();
    let failed = match what {
        Contact::Crash { on } => {
            event.crashes = Set(1);
            on
        }
        Contact::Reboot { abnormal: true, on } => {
            event.abnormal_reboots = Set(1);
            on
        }
        _ => None,
    };
    // The clock is the installed set's; a failure of another set only counts.
    if failed.is_some() && failed == ds_id {
        event.crashed_ms = Set(clock.crash());
    }
    if let Some(told) = told {
        clock.max_gap = told;
    }

    let txn = st.db.begin().await?;
    // A write comes first and only succeeds on the row as read above, so of two
    // concurrent contacts one credits the interval and the other starts over.
    let written = match &row {
        Some(r) => {
            target_uptime::Entity::update_many()
                .col_expr(U::DsId, Expr::value(ds_id))
                .col_expr(U::LastContact, Expr::value(clock.last_contact))
                .col_expr(U::MaxGapMs, Expr::value(clock.max_gap))
                .col_expr(U::Hour, Expr::value(clock.hour))
                .col_expr(U::HourMs, Expr::value(clock.hour_ms))
                .col_expr(U::HourCrashed, Expr::value(clock.hour_crashed))
                .col_expr(U::Version, Expr::value(r.version + 1))
                .filter(U::Id.eq(r.id))
                .filter(U::Version.eq(r.version))
                .exec(&txn)
                .await?
                .rows_affected
        }
        None => insert_uptime(&txn, target_id, ds_id, &clock).await?,
    };
    if written == 0 {
        return Ok(false);
    }
    if let Some(ds) = tracked.filter(|_| credit != Credit::default()) {
        let row = ds_health::ActiveModel {
            uptime_ms: Set(credit.uptime),
            crashed_ms: Set(credit.crashed),
            ..Default::default()
        };
        add_health(&txn, ds, target_id, now, row).await?;
    }
    if let Some(ds) = ds_id.filter(|_| tracked != ds_id) {
        add_health(&txn, ds, target_id, now, Default::default()).await?;
    }
    if let Some(ds) = failed {
        add_health(&txn, ds, target_id, now, event).await?;
    }
    txn.commit().await?;
    Ok(true)
}

/// `0` if the target got a row meanwhile.
async fn insert_uptime<C: ConnectionTrait>(
    conn: &C,
    target_id: i64,
    ds_id: Option<i64>,
    clock: &Clock,
) -> Result<u64, AppError> {
    use target_uptime::Column as U;
    let stmt = target_uptime::Entity::insert(target_uptime::ActiveModel {
        target_id: Set(target_id),
        ds_id: Set(ds_id),
        last_contact: Set(clock.last_contact),
        max_gap_ms: Set(clock.max_gap),
        hour: Set(clock.hour),
        hour_ms: Set(clock.hour_ms),
        hour_crashed: Set(clock.hour_crashed),
        version: Set(0),
        ..Default::default()
    })
    .on_conflict(
        OnConflict::columns([U::Tenant, U::TargetId])
            .do_nothing()
            .to_owned(),
    );
    Ok(stmt.exec_without_returning(conn).await?)
}

/// Adds the values set on `add` to the pair's row, starting it if needed.
async fn add_health<C: ConnectionTrait>(
    conn: &C,
    ds_id: i64,
    target_id: i64,
    now: i64,
    add: ds_health::ActiveModel,
) -> Result<(), AppError> {
    use ds_health::Column as H;
    let row = ds_health::ActiveModel {
        ds_id: Set(ds_id),
        target_id: Set(target_id),
        uptime_ms: Set(add.uptime_ms.try_as_ref().copied().unwrap_or(0)),
        crashed_ms: Set(add.crashed_ms.try_as_ref().copied().unwrap_or(0)),
        crashes: Set(add.crashes.try_as_ref().copied().unwrap_or(0)),
        abnormal_reboots: Set(add.abnormal_reboots.try_as_ref().copied().unwrap_or(0)),
        since: Set(now),
        ..Default::default()
    };
    let mut merge = OnConflict::columns([H::Tenant, H::DsId, H::TargetId]);
    for c in [H::UptimeMs, H::CrashedMs, H::Crashes, H::AbnormalReboots] {
        let new = Expr::col((sea_orm::sea_query::Alias::new("excluded"), c));
        merge.value(c, Expr::col((ds_health::Entity, c)).add(new));
    }
    ds_health::Entity::insert(row)
        .on_conflict(merge)
        .exec_without_returning(conn)
        .await?;
    Ok(())
}

/// A set's totals over every target that ran it.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Totals {
    pub uptime_ms: i64,
    pub crashed_ms: i64,
    pub crashes: i64,
    pub abnormal_reboots: i64,
    pub affected_targets: i64,
    pub since: Option<i64>,
}

pub async fn totals(st: &AppState, ds_id: i64) -> Result<Totals, AppError> {
    use ds_health::Column as H;
    let sum = |c: H| c.into_expr().sum().cast_as("BIGINT");
    let affected = || H::Crashes.gt(0).or(H::AbnormalReboots.gt(0));
    type Row = (
        Option<i64>,
        Option<i64>,
        Option<i64>,
        Option<i64>,
        Option<i64>,
    );
    let row: Option<Row> = ds_health::Entity::find()
        .select_only()
        .expr(sum(H::UptimeMs))
        .expr(sum(H::CrashedMs))
        .expr(sum(H::Crashes))
        .expr(sum(H::AbnormalReboots))
        .expr(H::Since.into_expr().min())
        .filter(H::DsId.eq(ds_id))
        .into_tuple()
        .one(&st.db)
        .await?;
    let (uptime, crashed, crashes, reboots, since) = row.unwrap_or_default();
    let affected_targets = sea_orm::PaginatorTrait::count(
        ds_health::Entity::find()
            .filter(H::DsId.eq(ds_id))
            .filter(affected()),
        &st.db,
    )
    .await?;
    Ok(Totals {
        uptime_ms: uptime.unwrap_or(0),
        crashed_ms: crashed.unwrap_or(0),
        crashes: crashes.unwrap_or(0),
        abnormal_reboots: reboots.unwrap_or(0),
        affected_targets: affected_targets as i64,
        since,
    })
}

pub(crate) async fn delete_for_target<C: ConnectionTrait>(
    conn: &C,
    target_id: i64,
) -> Result<(), AppError> {
    target_uptime::Entity::delete_many()
        .filter(target_uptime::Column::TargetId.eq(target_id))
        .exec(conn)
        .await?;
    ds_health::Entity::delete_many()
        .filter(ds_health::Column::TargetId.eq(target_id))
        .exec(conn)
        .await?;
    Ok(())
}

/// Drops a set that is being deleted, and the intervals running on it.
pub(crate) async fn delete_for_ds<C: ConnectionTrait>(
    conn: &C,
    ds_id: i64,
) -> Result<(), AppError> {
    use target_uptime::Column as U;
    target_uptime::Entity::update_many()
        .col_expr(U::DsId, Expr::value(None::<i64>))
        .col_expr(U::Version, U::Version.into_expr().add(1))
        .filter(U::DsId.eq(ds_id))
        .exec(conn)
        .await?;
    ds_health::Entity::delete_many()
        .filter(ds_health::Column::DsId.eq(ds_id))
        .exec(conn)
        .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const MIN: i64 = 60_000;

    fn credit(uptime: i64, crashed: i64) -> Credit {
        Credit { uptime, crashed }
    }

    #[test]
    fn short_gaps_are_uptime_and_long_ones_are_not() {
        let mut c = Clock::start(0, 15 * MIN);
        assert_eq!(c.advance(5 * MIN), credit(5 * MIN, 0));
        assert_eq!(c.advance(20 * MIN), credit(15 * MIN, 0));
        assert_eq!(c.advance(20 * MIN), credit(0, 0));
        assert_eq!(c.advance(35 * MIN + 1), credit(0, 0));
        // Counting resumes from the contact that ended the gap.
        assert_eq!(c.advance(36 * MIN), credit(MIN - 1, 0));
    }

    #[test]
    fn a_crash_spoils_its_whole_clock_hour_once() {
        let mut c = Clock::start(50 * MIN, 30 * MIN);
        c.advance(70 * MIN);
        c.advance(80 * MIN);
        // 20 minutes into the second hour; the first hour stays crash-free.
        assert_eq!(c.crash(), 20 * MIN);
        assert_eq!(c.crash(), 0);
        assert_eq!(c.advance(110 * MIN), credit(30 * MIN, 30 * MIN));
        assert_eq!(c.advance(130 * MIN), credit(20 * MIN, 10 * MIN));
        assert_eq!(c.crash(), 10 * MIN);
    }

    #[test]
    fn a_gap_past_the_hour_clears_the_crash() {
        let mut c = Clock::start(0, 10 * MIN);
        c.crash();
        c.advance(3 * HOUR_MS);
        assert_eq!(c.advance(3 * HOUR_MS + MIN), credit(MIN, 0));
    }

    #[test]
    fn a_clock_set_back_credits_nothing() {
        let mut c = Clock::start(5 * HOUR_MS, 10 * MIN);
        assert_eq!(c.advance(HOUR_MS), credit(0, 0));
        assert_eq!(c.advance(HOUR_MS + MIN), credit(MIN, 0));
    }
}
