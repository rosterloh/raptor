//! Heartbeats (#269): a device's account of an interval it was up, by a clock
//! that wall-clock changes don't affect. [`super::health`] counts them.
//!
//! Crashes are counted from crash reports alone. A heartbeat's own number only
//! says that its interval was not crash-free, as reports can be refused by the
//! hourly limit. So does a crash report or a fault reboot from within the
//! interval, whichever arrives first; both times are the device's. If that time
//! is in no counted interval, as from a clock that is not set, the failure
//! belongs to the interval its report arrived in, by raptor's clock, until a
//! late heartbeat turns up that does contain it.

use crate::domain::diagnostics::{
    BOOT_ID_MAX, VERSION_MAX, assert_hourly_quota, check_text, log_repeat, report_id, running_set,
};
use crate::domain::health::{self, ABNORMAL_REBOOTS, Measured};
use crate::entity::{crash_report, distribution_set, ds_health, heartbeat, reboot_report, target};
use crate::error::AppError;
use crate::state::AppState;
use crate::util::now_ms;
use sea_orm::sea_query::{Expr, ExprTrait};
use sea_orm::{
    ActiveModelTrait, ActiveValue::Set, ColumnTrait, Condition, ConnectionTrait, EntityTrait,
    QueryFilter, QueryOrder, QuerySelect, QueryTrait, TransactionTrait,
};
use serde::{Deserialize, Deserializer};
use std::collections::BTreeMap;

const DURATION_MAX_MS: i64 = 24 * 60 * 60 * 1000;
/// How long before an interval a report may arrive and still be in it. Intervals
/// don't meet exactly: `time` may be in whole seconds, and an agent starts late.
const GAP_MS: i64 = 5 * 60 * 1000;
const METRICS_MAX: usize = 32;
const METRIC_NAME_MAX: usize = 64;

/// Unknown keys are ignored, as in a crash manifest.
#[derive(Debug, Deserialize)]
pub struct HeartbeatBody {
    /// Required, unlike in other reports: an agent repeats these routinely.
    #[serde(deserialize_with = "required_id")]
    pub report_id: String,
    pub boot_id: String,
    /// End of the interval, epoch millis on the device's clock.
    pub time: i64,
    pub duration_ms: i64,
    pub uptime_ms: Option<i64>,
    pub software_version: Option<String>,
    pub crashes: u32,
    #[serde(default)]
    pub metrics: BTreeMap<String, f64>,
}

fn required_id<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    report_id(d)?.ok_or_else(|| serde::de::Error::custom("report_id must not be null"))
}

impl HeartbeatBody {
    pub fn validate(&self) -> Result<(), AppError> {
        let bad = |m: String| Err(AppError::BadRequest(m));
        check_text("boot_id", &self.boot_id, BOOT_ID_MAX)?;
        if let Some(v) = &self.software_version {
            check_text("software_version", v, VERSION_MAX)?;
        }
        if self.time < 0 || self.uptime_ms.is_some_and(|u| u < 0) {
            return bad("time and uptime_ms must not be negative".into());
        }
        if !(0..=DURATION_MAX_MS).contains(&self.duration_ms) {
            return bad(format!("duration_ms must be 0 to {DURATION_MAX_MS}"));
        }
        if self.metrics.len() > METRICS_MAX {
            return bad(format!("more than {METRICS_MAX} metrics"));
        }
        for (name, value) in &self.metrics {
            check_text("a metric's name", name, METRIC_NAME_MAX)?;
            if !value.is_finite() {
                return bad(format!("metric {name:?} must be a finite number"));
            }
        }
        Ok(())
    }
}

/// Records a heartbeat and counts its interval, both or neither. Returns its id,
/// or the first one's if this is a repeat.
pub async fn record_heartbeat(
    st: &AppState,
    t: &target::Model,
    b: HeartbeatBody,
) -> Result<i64, AppError> {
    let (installed, running) = running_set(st, t.id, b.software_version.as_deref()).await?;
    let ds_id = set_then(st, t.id, running, b.software_version.as_deref()).await?;

    let txn = st.db.begin().await?;
    let row = health::lock(st, &txn, t.id).await?;
    let sent = heartbeat::Entity::find().filter(heartbeat::Column::TargetId.eq(t.id));
    let first = sent
        .clone()
        .filter(heartbeat::Column::ReportId.eq(&b.report_id))
        .one(&txn)
        .await?;
    let metrics = serde_json::json!(b.metrics).to_string();
    if let Some(first) = first {
        let same = first.boot_id == b.boot_id
            && first.occurred_at == b.time
            && first.duration_ms == b.duration_ms
            && first.uptime_ms == b.uptime_ms
            && first.software_version == b.software_version
            && first.crashes == i64::from(b.crashes)
            && first.metrics == metrics;
        log_repeat("heartbeat", t, first.id, Some(&first.report_id), same);
        return Ok(first.id);
    }
    let limit = st.cfg.diagnostics.max_heartbeats_per_hour;
    let created_at = heartbeat::Column::CreatedAt;
    assert_hourly_quota(&txn, sent, created_at, limit, "hourly heartbeat", t).await?;

    let now = now_ms();
    let span = Span::new(b.time, b.duration_ms, now);
    let failures = failures(&txn, t.id, &span).await?;
    let crashed = b.crashes > 0 || !failures.is_empty();
    let interval = Measured {
        ds_id,
        time: b.time,
        duration_ms: b.duration_ms,
        crashed,
    };
    let counted_ms = health::measure(&txn, &row, installed, interval).await?;
    let r = heartbeat::ActiveModel {
        target_id: Set(t.id),
        report_id: Set(b.report_id),
        ds_id: Set(ds_id),
        boot_id: Set(b.boot_id),
        software_version: Set(b.software_version),
        occurred_at: Set(b.time),
        duration_ms: Set(b.duration_ms),
        uptime_ms: Set(b.uptime_ms),
        crashes: Set(b.crashes.into()),
        metrics: Set(metrics),
        counted_ms: Set(counted_ms),
        crashed: Set(crashed),
        created_at: Set(now),
        ..Default::default()
    }
    .insert(&txn)
    .await?;
    if counted_ms > 0 {
        for (ds, ms) in unspoil(&txn, t.id, r.id, &failures).await? {
            health::add_crashed(&txn, ds, t.id, -ms).await?;
        }
    }
    txn.commit().await?;
    tracing::debug!(controller_id = %t.controller_id, id = r.id, counted_ms, "heartbeat");
    Ok(r.id)
}

/// `running`, unless only a set the target ran earlier has the version: a
/// heartbeat may arrive days late, after an update.
async fn set_then(
    st: &AppState,
    target_id: i64,
    running: Option<i64>,
    version: Option<&str>,
) -> Result<Option<i64>, AppError> {
    let Some(version) = version else {
        return Ok(running);
    };
    let earlier: Vec<i64> = ds_health::Entity::find()
        .select_only()
        .column(ds_health::Column::DsId)
        .filter(ds_health::Column::TargetId.eq(target_id))
        .order_by_desc(ds_health::Column::Id)
        .into_tuple()
        .all(&st.db)
        .await?;
    let candidates: Vec<i64> = running.into_iter().chain(earlier).collect();
    let versions: Vec<(i64, String)> = distribution_set::Entity::find()
        .select_only()
        .column(distribution_set::Column::Id)
        .column(distribution_set::Column::Version)
        .filter(distribution_set::Column::Id.is_in(candidates.iter().copied()))
        .into_tuple()
        .all(&st.db)
        .await?;
    let named = |id: &i64| {
        versions
            .iter()
            .any(|(ds, v)| ds == id && v.trim() == version.trim())
    };
    Ok(candidates.into_iter().find(named).or(running))
}

/// A heartbeat's interval, start inclusive and end exclusive.
struct Span {
    duration_ms: i64,
    /// Its end by the device's clock, and by raptor's.
    time: i64,
    end: i64,
}

impl Span {
    fn new(time: i64, duration_ms: i64, created_at: i64) -> Self {
        Self {
            duration_ms,
            time,
            end: Ord::min(time, created_at),
        }
    }

    fn of(h: &heartbeat::Model) -> Self {
        Self::new(h.occurred_at, h.duration_ms, h.created_at)
    }

    /// Where a report arrives that is in it.
    fn arrivals(&self) -> std::ops::Range<i64> {
        self.end - self.duration_ms - GAP_MS..self.end
    }
}

/// When the reports of the crashes and fault reboots arrived that belong to the
/// interval.
async fn failures<C: ConnectionTrait>(
    conn: &C,
    target_id: i64,
    s: &Span,
) -> Result<Vec<i64>, AppError> {
    use {crash_report::Column as C, heartbeat::Column as H, reboot_report::Column as R};
    let by_time = |time: Expr| {
        time.clone()
            .gte(s.time - s.duration_ms)
            .and(time.lt(s.time))
    };
    // Unless its time, or an interval that ended earlier, says otherwise.
    let by_arrival = |arrived: Expr, time: Expr| {
        let earlier = counted(target_id)
            .add(H::OccurredAt.into_expr().gt(arrived.clone()))
            .add(H::CreatedAt.into_expr().gt(arrived.clone()))
            .add(H::OccurredAt.lt(s.end).or(H::CreatedAt.lt(s.end)));
        let other = |which: Condition| {
            let ids = heartbeat::Entity::find().select_only().column(H::Id);
            Expr::exists(ids.filter(which).into_query())
        };
        let arrivals = s.arrivals();
        arrived
            .clone()
            .gte(arrivals.start)
            .and(arrived.lt(arrivals.end))
            .and(other(counted_around(target_id, time)).not())
            .and(other(earlier).not())
    };
    let mut found: Vec<i64> = Vec::new();
    // Not one query with `or`, so that each uses its index.
    for which in [
        by_time(C::OccurredAt.into_expr()),
        by_arrival(C::CreatedAt.into_expr(), C::OccurredAt.into_expr()),
    ] {
        let crashes = crash_report::Entity::find()
            .select_only()
            .column(C::CreatedAt)
            .filter(C::TargetId.eq(target_id))
            .filter(which);
        found.extend(crashes.into_tuple::<i64>().all(conn).await?);
    }
    for which in [
        by_time(R::OccurredAt.into_expr()),
        by_arrival(R::CreatedAt.into_expr(), R::OccurredAt.into_expr()),
    ] {
        let reboots = reboot_report::Entity::find()
            .select_only()
            .column(R::CreatedAt)
            .filter(R::TargetId.eq(target_id))
            .filter(R::Reason.is_in(ABNORMAL_REBOOTS))
            .filter(which);
        found.extend(reboots.into_tuple::<i64>().all(conn).await?);
    }
    Ok(found)
}

/// The target's heartbeats that counted for something.
fn counted(target_id: i64) -> Condition {
    use heartbeat::Column as H;
    Condition::all()
        .add(H::TargetId.eq(target_id))
        .add(H::CountedMs.gt(0))
}

/// Those of them with `time` in their interval.
fn counted_around(target_id: i64, time: impl Into<Expr>) -> Condition {
    use heartbeat::Column as H;
    let time = time.into();
    let start = H::OccurredAt.into_expr().sub(H::DurationMs.into_expr());
    counted(target_id)
        .add(H::OccurredAt.into_expr().gt(time.clone()))
        .add(start.lte(time))
}

/// Marks the heartbeats that a failure at `time`, reported at `arrived`, belongs
/// to, returning the time per set that is no longer crash-free.
pub(super) async fn spoil<C: ConnectionTrait>(
    conn: &C,
    target_id: i64,
    time: i64,
    arrived: i64,
) -> Result<BTreeMap<i64, i64>, AppError> {
    use heartbeat::Column as H;
    let mut hit = heartbeat::Entity::find()
        .filter(counted_around(target_id, time))
        .all(conn)
        .await?;
    if hit.is_empty() {
        // Only there if it was recorded since the report arrived. Otherwise the
        // next heartbeat finds the report.
        let since = heartbeat::Entity::find()
            .filter(counted(target_id))
            .filter(H::OccurredAt.gt(arrived))
            .filter(H::CreatedAt.gt(arrived))
            .all(conn)
            .await?;
        let next = since.into_iter().min_by_key(|h| Span::of(h).end);
        hit.extend(next.filter(|h| Span::of(h).arrivals().contains(&arrived)));
    }
    hit.retain(|h| !h.crashed);
    mark(conn, hit, true).await
}

/// The heartbeat `id` has taken over the failures that arrived at `arrived`.
/// Clears the others they arrived in, returning the time per set that is
/// crash-free again.
async fn unspoil<C: ConnectionTrait>(
    conn: &C,
    target_id: i64,
    id: i64,
    arrived: &[i64],
) -> Result<BTreeMap<i64, i64>, AppError> {
    use heartbeat::Column as H;
    let Some(&first) = arrived.iter().min() else {
        return Ok(BTreeMap::new());
    };
    let spoiled = heartbeat::Entity::find()
        .filter(counted(target_id))
        .filter(H::Id.ne(id))
        .filter(H::CreatedAt.gt(first))
        .filter(H::Crashed.eq(true))
        .filter(H::Crashes.eq(0))
        .all(conn)
        .await?;
    let mut free = Vec::new();
    for h in spoiled {
        let s = Span::of(&h);
        if arrived.iter().any(|a| s.arrivals().contains(a))
            && failures(conn, target_id, &s).await?.is_empty()
        {
            free.push(h);
        }
    }
    mark(conn, free, false).await
}

/// Sets whether heartbeats are not crash-free, returning their time per set.
async fn mark<C: ConnectionTrait>(
    conn: &C,
    rows: Vec<heartbeat::Model>,
    crashed: bool,
) -> Result<BTreeMap<i64, i64>, AppError> {
    use heartbeat::Column as H;
    let mut sums = BTreeMap::new();
    if rows.is_empty() {
        return Ok(sums);
    }
    heartbeat::Entity::update_many()
        .col_expr(H::Crashed, Expr::value(crashed))
        .filter(H::Id.is_in(rows.iter().map(|h| h.id)))
        .exec(conn)
        .await?;
    for h in rows {
        if let Some(ds) = h.ds_id {
            *sums.entry(ds).or_default() += h.counted_ms;
        }
    }
    Ok(sums)
}

pub(super) async fn delete_for_target<C: ConnectionTrait>(
    conn: &C,
    target_id: i64,
) -> Result<(), AppError> {
    heartbeat::Entity::delete_many()
        .filter(heartbeat::Column::TargetId.eq(target_id))
        .exec(conn)
        .await?;
    Ok(())
}

/// Forgets a set that is being deleted; its heartbeats stay.
pub(super) async fn clear_ds<C: ConnectionTrait>(conn: &C, ds_id: i64) -> Result<(), AppError> {
    heartbeat::Entity::update_many()
        .col_expr(heartbeat::Column::DsId, Expr::value(None::<i64>))
        .filter(heartbeat::Column::DsId.eq(ds_id))
        .exec(conn)
        .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn body(edit: Value) -> bool {
        let mut b = json!({
            "report_id": "123e4567-e89b-42d3-a456-426614174000", "boot_id": "b", "time": 0,
            "duration_ms": 0, "crashes": 0
        });
        for (k, v) in edit.as_object().unwrap() {
            b[k] = v.clone();
        }
        serde_json::from_value::<HeartbeatBody>(b).is_ok_and(|b| b.validate().is_ok())
    }

    #[test]
    fn bounds() {
        let metrics = |n: usize| {
            let m = (0..n).map(|i| (i.to_string(), json!(i)));
            json!({"metrics": m.collect::<serde_json::Map<_, _>>()})
        };
        for ok in [
            json!({"some_future_key": 1}),
            json!({"duration_ms": DURATION_MAX_MS, "uptime_ms": 0, "software_version": null}),
            json!({"metrics": {"a": -1.5e300, "x".repeat(METRIC_NAME_MAX): 0}}),
            metrics(METRICS_MAX),
        ] {
            assert!(body(ok.clone()), "{ok}");
        }
        for bad in [
            json!({"report_id": null}),
            json!({"report_id": "1"}),
            json!({"boot_id": ""}),
            json!({"time": -1}),
            json!({"uptime_ms": -1}),
            json!({"duration_ms": -1}),
            json!({"duration_ms": DURATION_MAX_MS + 1}),
            json!({"crashes": -1}),
            json!({"metrics": {"a": "1"}}),
            json!({"metrics": {"a": null}}),
            json!({"metrics": {"a": {"b": 1}}}),
            json!({"metrics": {"": 1}}),
            json!({"metrics": {"a\u{0}": 1}}),
            json!({"metrics": {"x".repeat(METRIC_NAME_MAX + 1): 1}}),
            metrics(METRICS_MAX + 1),
        ] {
            assert!(!body(bad.clone()), "{bad}");
        }
        // JSON has no infinity, but a number can overflow to one.
        assert!(serde_json::from_str::<BTreeMap<String, f64>>(r#"{"a": 1e999}"#).is_err());
        let mut b = serde_json::from_value::<HeartbeatBody>(json!({
            "report_id": "123e4567-e89b-42d3-a456-426614174000", "boot_id": "b", "time": 0,
            "duration_ms": 0, "crashes": 0
        }))
        .unwrap();
        b.metrics.insert("a".into(), f64::INFINITY);
        assert!(b.validate().is_err());
    }
}
