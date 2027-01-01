//! Crash-free hours per distribution set (#192): measured by heartbeats (#269)
//! for a target that sends them, otherwise estimated from when it contacts
//! raptor: polls, attribute uploads, crash and reboot reports, and the feedback
//! that marks a set installed.
//!
//! The time between two contacts is uptime of the installed set, unless it is
//! longer than [`GAPS`] polling intervals; then nothing is credited, as the
//! device may have been off. Uptime in a clock hour with a crash is not
//! crash-free. Everything goes by raptor's clock.
//!
//! No moment on that clock counts twice for a target: [`Spans`] holds the time
//! already counted, and a heartbeat only adds what is not in there. Every write
//! goes through the target's `target_uptime` row, one at a time.
//!
//! Tracking never fails a request: [`contact`] logs its errors.

use crate::domain::heartbeat;
use crate::entity::{ds_health, target_uptime};
use crate::error::AppError;
use crate::state::AppState;
use crate::util::now_ms;
use sea_orm::sea_query::{Expr, ExprTrait, OnConflict};
use sea_orm::{
    ActiveValue::Set, ColumnTrait, ConnectionTrait, DatabaseTransaction, EntityTrait, QueryFilter,
    QuerySelect, QueryTrait, TransactionTrait,
};
use serde::{Deserialize, Serialize};
use std::time::Duration;

const HOUR_MS: i64 = 60 * 60 * 1000;
/// Polling intervals a device may stay silent and still count as up.
const GAPS: i64 = 3;
/// Heartbeats a target may miss before contacts count again, and the least time
/// between two of them: a shutdown sends one early.
const MISSED: i64 = 3;
const HEARTBEAT_MS: i64 = HOUR_MS;
/// The most time between two that is waited for: a first heartbeat, or one after
/// an outage, can cover a day.
const HEARTBEAT_MAX_MS: i64 = 4 * HOUR_MS;
/// A heartbeat from longer ago counts for nothing: either it says little about
/// today, or the device's clock was not set. raptord keeps reports as long.
const LATE_MS: i64 = 30 * 24 * HOUR_MS;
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
    /// reported installed yet. `time` is the device's own, `arrived` raptor's.
    Crash {
        on: Option<i64>,
        time: i64,
        arrived: i64,
    },
    /// It rebooted, for a fault of the set `on` if `abnormal`.
    Reboot {
        abnormal: bool,
        on: Option<i64>,
        time: i64,
        arrived: i64,
    },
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
    fn of(r: &target_uptime::Model) -> Self {
        Self {
            last_contact: r.last_contact,
            max_gap: r.max_gap_ms,
            hour: r.hour,
            hour_ms: r.hour_ms,
            hour_crashed: r.hour_crashed,
        }
    }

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
        self.skip(now);
        credit
    }

    /// Moves to `now` without crediting anything.
    fn skip(&mut self, now: i64) {
        self.enter(now.div_euclid(HOUR_MS));
        self.last_contact = now;
    }

    /// Another set's crash doesn't spoil this one's hour.
    fn change_set(&mut self) {
        self.hour_ms = 0;
        self.hour_crashed = false;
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

/// The time already counted as a target's uptime: `[from, to]` in epoch millis,
/// ascending and apart.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Spans(Vec<(i64, i64)>);

impl Spans {
    /// Keeps the row that every poll rewrites under 2 KB.
    const MAX: usize = 64;

    fn parse(json: &str) -> Result<Self, AppError> {
        serde_json::from_str(json).map_err(|e| AppError::Io(std::io::Error::other(e)))
    }

    fn json(&self) -> String {
        serde_json::json!(self).to_string()
    }

    /// How much of `from..to` is not counted yet.
    fn free(&self, from: i64, to: i64) -> i64 {
        let taken = |&(a, b): &(i64, i64)| Ord::max(Ord::min(b, to) - Ord::max(a, from), 0);
        to - from - self.0.iter().map(taken).sum::<i64>()
    }

    /// The first moment from `at` on that is not counted yet.
    fn first_free(&self, at: i64) -> i64 {
        let within = |at, &(a, b): &(i64, i64)| if a <= at { Ord::max(at, b) } else { at };
        self.0.iter().fold(at, within)
    }

    /// Counts `from..to`, and forgets what is too old for a heartbeat to ask.
    fn add(&mut self, mut from: i64, mut to: i64, now: i64) {
        self.0.retain(|&(a, b)| {
            let touches = a <= to && from <= b;
            if touches {
                (from, to) = (Ord::min(a, from), Ord::max(b, to));
            }
            !touches && b >= now - LATE_MS
        });
        let at = self.0.partition_point(|&(a, _)| a < from);
        self.0.insert(at, (from, to));
        // Closing the smallest gap may lose a heartbeat some time, but never
        // counts any twice.
        while self.0.len() > Self::MAX {
            let gap = |i: &usize| self.0[i + 1].0 - self.0[*i].1;
            if let Some(i) = (0..self.0.len() - 1).min_by_key(gap) {
                self.0[i].1 = self.0.remove(i + 1).1;
            }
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
    let (txn, row) = match what {
        Contact::Alive(_) => {
            let row = target_uptime::Entity::find()
                .filter(U::TargetId.eq(target_id))
                .one(&st.db)
                .await?;
            (st.db.begin().await?, row)
        }
        // Nothing makes up for a lost report, so it waits its turn.
        _ => {
            let txn = st.db.begin().await?;
            let row = lock(st, &txn, target_id).await?;
            (txn, Some(row))
        }
    };
    let now = now_ms();
    let gap = |d: Duration| (d.as_millis() as i64).saturating_mul(GAPS);
    let told = match what {
        Contact::Alive(interval) => interval.map(gap),
        _ => None,
    };
    let (mut clock, tracked) = match &row {
        Some(r) => (Clock::of(r), r.ds_id),
        None => (Clock::start(now, gap(st.cfg.ddi.polling_duration())), None),
    };
    let mut counted = match &row {
        Some(r) => Spans::parse(&r.counted)?,
        None => Spans::default(),
    };
    let measured_until = row.as_ref().map_or(0, |r| r.measured_until);

    let mut credit = Credit::default();
    if now < measured_until {
        clock.skip(now);
    } else {
        let since = clock.last_contact;
        credit = clock.advance(now);
        // Without a set nobody is credited, so a heartbeat still may be.
        if credit.uptime > 0 && tracked.is_some() {
            counted.add(since, now, now);
        }
    }
    if tracked != ds_id {
        clock.change_set();
    }
    let mut event = ds_health::ActiveModel::default();
    let (failed, failed_at) = match what {
        Contact::Crash { on, time, arrived } => {
            event.crashes = Set(1);
            (on, Some((time, arrived)))
        }
        Contact::Reboot {
            abnormal: true,
            on,
            time,
            arrived,
        } => {
            event.abnormal_reboots = Set(1);
            (on, Some((time, arrived)))
        }
        _ => (None, None),
    };
    // The clock is the installed set's; a failure of another set only counts.
    if failed.is_some() && failed == ds_id {
        event.crashed_ms = Set(clock.crash());
    }
    if let Some(told) = told {
        clock.max_gap = told;
    }

    // A write comes first and only succeeds on the row as read above, so of two
    // concurrent contacts one credits the interval and the other starts over.
    let written = match &row {
        Some(r) => update_uptime(&txn, r, ds_id, &clock, &counted, measured_until).await?,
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
    if let Some((time, arrived)) = failed_at {
        for (ds, crashed) in heartbeat::spoil(&txn, target_id, time, arrived).await? {
            add_crashed(&txn, ds, target_id, crashed).await?;
        }
    }
    txn.commit().await?;
    Ok(true)
}

/// Holds the target's row until `txn` ends, creating it if needed, so that
/// everything read after this is current. The first statement of `txn`.
pub(super) async fn lock(
    st: &AppState,
    txn: &DatabaseTransaction,
    target_id: i64,
) -> Result<target_uptime::Model, AppError> {
    use target_uptime::Column as U;
    let gap = (st.cfg.ddi.polling_duration().as_millis() as i64).saturating_mul(GAPS);
    insert_uptime(txn, target_id, None, &Clock::start(now_ms(), gap)).await?;
    target_uptime::Entity::update_many()
        .col_expr(U::Version, U::Version.into_expr().add(1))
        .filter(U::TargetId.eq(target_id))
        .exec(txn)
        .await?;
    target_uptime::Entity::find()
        .filter(U::TargetId.eq(target_id))
        .one(txn)
        .await?
        .ok_or(AppError::NotFound("target"))
}

/// An interval a device says it was up.
pub(super) struct Measured {
    /// The set it ran.
    pub ds_id: Option<i64>,
    /// When the interval ended, by the device's clock.
    pub time: i64,
    pub duration_ms: i64,
    pub crashed: bool,
}

/// Credits an interval, less what was counted before, and returns how much that
/// was. From here on the target's contacts count for nothing until it has
/// missed a few heartbeats. `row` comes from [`lock`].
pub(super) async fn measure(
    txn: &DatabaseTransaction,
    row: &target_uptime::Model,
    installed: Option<i64>,
    m: Measured,
) -> Result<i64, AppError> {
    let now = now_ms();
    let to = Ord::min(m.time, now);
    let from = to - m.duration_ms;
    if from < now - LATE_MS {
        return Ok(0);
    }
    let mut clock = Clock::of(row);
    clock.skip(now);
    let mut counted = Spans::parse(&row.counted)?;
    let mut ms = 0;
    let since = counted.first_free(from);
    if m.ds_id.is_some() {
        ms = counted.free(from, to);
        counted.add(from, to, now);
    }
    if row.ds_id != installed {
        clock.change_set();
    }
    let until = now + MISSED * m.duration_ms.clamp(HEARTBEAT_MS, HEARTBEAT_MAX_MS);
    let until = Ord::max(row.measured_until, until);
    if update_uptime(txn, row, installed, &clock, &counted, until).await? == 0 {
        return Err(AppError::NotFound("target"));
    }
    if let Some(ds) = installed.filter(|_| row.ds_id != installed) {
        add_health(txn, ds, row.target_id, now, Default::default()).await?;
    }
    if let Some(ds) = m.ds_id.filter(|_| ms > 0) {
        let credit = ds_health::ActiveModel {
            uptime_ms: Set(ms),
            measured_ms: Set(ms),
            crashed_ms: Set(if m.crashed { ms } else { 0 }),
            ..Default::default()
        };
        add_health(txn, ds, row.target_id, since, credit).await?;
    }
    Ok(ms)
}

/// Writes the row as long as it is still at `r.version`; `0` if it is not.
async fn update_uptime<C: ConnectionTrait>(
    conn: &C,
    r: &target_uptime::Model,
    ds_id: Option<i64>,
    clock: &Clock,
    counted: &Spans,
    measured_until: i64,
) -> Result<u64, AppError> {
    use target_uptime::Column as U;
    Ok(target_uptime::Entity::update_many()
        .col_expr(U::DsId, Expr::value(ds_id))
        .col_expr(U::LastContact, Expr::value(clock.last_contact))
        .col_expr(U::MaxGapMs, Expr::value(clock.max_gap))
        .col_expr(U::Hour, Expr::value(clock.hour))
        .col_expr(U::HourMs, Expr::value(clock.hour_ms))
        .col_expr(U::HourCrashed, Expr::value(clock.hour_crashed))
        .col_expr(U::Counted, Expr::value(counted.json()))
        .col_expr(U::MeasuredUntil, Expr::value(measured_until))
        .col_expr(U::Version, Expr::value(r.version + 1))
        .filter(U::Id.eq(r.id))
        .filter(U::Version.eq(r.version))
        .exec(conn)
        .await?
        .rows_affected)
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
        counted: Set(Spans::default().json()),
        measured_until: Set(0),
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

/// Changes how much of the pair's uptime is not crash-free.
pub(super) async fn add_crashed<C: ConnectionTrait>(
    conn: &C,
    ds_id: i64,
    target_id: i64,
    ms: i64,
) -> Result<(), AppError> {
    let row = ds_health::ActiveModel {
        crashed_ms: Set(ms),
        ..Default::default()
    };
    add_health(conn, ds_id, target_id, now_ms(), row).await
}

/// Adds the values set on `add` to the pair's row, starting it at `since` if
/// needed. Uptime from before the row's own `since` moves that back.
async fn add_health<C: ConnectionTrait>(
    conn: &C,
    ds_id: i64,
    target_id: i64,
    since: i64,
    add: ds_health::ActiveModel,
) -> Result<(), AppError> {
    use ds_health::Column as H;
    let row = ds_health::ActiveModel {
        ds_id: Set(ds_id),
        target_id: Set(target_id),
        uptime_ms: Set(add.uptime_ms.try_as_ref().copied().unwrap_or(0)),
        crashed_ms: Set(add.crashed_ms.try_as_ref().copied().unwrap_or(0)),
        measured_ms: Set(add.measured_ms.try_as_ref().copied().unwrap_or(0)),
        crashes: Set(add.crashes.try_as_ref().copied().unwrap_or(0)),
        abnormal_reboots: Set(add.abnormal_reboots.try_as_ref().copied().unwrap_or(0)),
        since: Set(since),
        ..Default::default()
    };
    let old = |c: H| Expr::col((ds_health::Entity, c));
    let new = |c: H| Expr::col((sea_orm::sea_query::Alias::new("excluded"), c));
    let mut merge = OnConflict::columns([H::Tenant, H::DsId, H::TargetId]);
    for c in [
        H::UptimeMs,
        H::CrashedMs,
        H::MeasuredMs,
        H::Crashes,
        H::AbnormalReboots,
    ] {
        merge.value(c, old(c).add(new(c)));
    }
    let earlier = new(H::UptimeMs).gt(0).and(new(H::Since).lt(old(H::Since)));
    // Not `min`: it is `least` on Postgres.
    let since = Expr::case(earlier, new(H::Since)).finally(old(H::Since));
    merge.value(H::Since, since);
    ds_health::Entity::insert(row)
        .on_conflict(merge)
        .exec_without_returning(conn)
        .await?;
    Ok(())
}

/// A set's totals over every target that ran it, or over one of them.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Totals {
    pub uptime_ms: i64,
    pub crashed_ms: i64,
    /// The part of `uptime_ms` from heartbeats.
    pub measured_ms: i64,
    pub crashes: i64,
    pub abnormal_reboots: i64,
    pub affected_targets: i64,
    pub since: Option<i64>,
}

/// Only what `target_id` did on the set, if given.
pub async fn totals(st: &AppState, ds_id: i64, target_id: Option<i64>) -> Result<Totals, AppError> {
    use ds_health::Column as H;
    let rows = ds_health::Entity::find()
        .filter(H::DsId.eq(ds_id))
        .apply_if(target_id, |q, t| q.filter(H::TargetId.eq(t)));
    let sum = |c: H| c.into_expr().sum().cast_as("BIGINT");
    let affected = || H::Crashes.gt(0).or(H::AbnormalReboots.gt(0));
    type Row = (
        Option<i64>,
        Option<i64>,
        Option<i64>,
        Option<i64>,
        Option<i64>,
        Option<i64>,
    );
    let row: Option<Row> = rows
        .clone()
        .select_only()
        .expr(sum(H::UptimeMs))
        .expr(sum(H::CrashedMs))
        .expr(sum(H::MeasuredMs))
        .expr(sum(H::Crashes))
        .expr(sum(H::AbnormalReboots))
        .expr(H::Since.into_expr().min())
        .into_tuple()
        .one(&st.db)
        .await?;
    let (uptime, crashed, measured, crashes, reboots, since) = row.unwrap_or_default();
    let affected_targets = sea_orm::PaginatorTrait::count(rows.filter(affected()), &st.db).await?;
    Ok(Totals {
        uptime_ms: uptime.unwrap_or(0),
        crashed_ms: crashed.unwrap_or(0),
        measured_ms: measured.unwrap_or(0),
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
    // After the row that a heartbeat being recorded holds.
    heartbeat::delete_for_target(conn, target_id).await?;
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
    heartbeat::clear_ds(conn, ds_id).await?;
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
    fn spans_count_each_moment_once() {
        let mut s = Spans::default();
        assert_eq!(s.free(10, 20), 10);
        s.add(10, 20, 0);
        s.add(30, 40, 0);
        assert_eq!((s.free(10, 20), s.free(12, 18)), (0, 0));
        assert_eq!((s.free(0, 50), s.free(15, 35)), (30, 10));
        assert_eq!((s.first_free(5), s.first_free(10)), (5, 20));
        assert_eq!((s.first_free(20), s.first_free(35)), (20, 40));
        // In between, touching both.
        s.add(20, 30, 0);
        assert_eq!(s, Spans(vec![(10, 40)]));
        s.add(0, 5, 0);
        s.add(50, 60, 0);
        assert_eq!(s, Spans(vec![(0, 5), (10, 40), (50, 60)]));
        assert_eq!(Spans::parse(&s.json()).unwrap(), s);
        // A heartbeat can't reach the first one any more.
        s.add(70, 80, LATE_MS + 6);
        assert_eq!(s, Spans(vec![(10, 40), (50, 60), (70, 80)]));
    }

    #[test]
    fn too_many_spans_close_the_smallest_gap() {
        let mut s = Spans::default();
        for i in 0..Spans::MAX as i64 {
            s.add(i * 100, i * 100 + 50, 0);
        }
        s.add(-10, -1, 0);
        assert_eq!(s.0.len(), Spans::MAX);
        assert_eq!(s.0[0], (-10, 50));
        assert_eq!(s.free(-10, 50), 0);
    }

    #[test]
    fn a_clock_set_back_credits_nothing() {
        let mut c = Clock::start(5 * HOUR_MS, 10 * MIN);
        assert_eq!(c.advance(HOUR_MS), credit(0, 0));
        assert_eq!(c.advance(HOUR_MS + MIN), credit(MIN, 0));
    }
}
