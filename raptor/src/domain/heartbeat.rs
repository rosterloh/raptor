//! Heartbeats (#269): a device's account of an interval it was up, by a clock
//! that wall-clock changes don't affect. [`super::health`] counts them.
//!
//! Crashes are counted from crash reports alone. A heartbeat's own number only
//! says that its interval was not crash-free, as reports can be refused by the
//! hourly limit. So does a crash report or a fault reboot from within the
//! interval, whichever arrives first; both times are the device's.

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
    PaginatorTrait, QueryFilter, QueryOrder, QuerySelect, TransactionTrait,
};
use serde::{Deserialize, Deserializer};
use std::collections::BTreeMap;

const DURATION_MAX_MS: i64 = 24 * 60 * 60 * 1000;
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

    let crashed = b.crashes > 0 || failed_in(&txn, t.id, b.time - b.duration_ms, b.time).await?;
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
        created_at: Set(now_ms()),
        ..Default::default()
    }
    .insert(&txn)
    .await?;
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

/// Whether the target reported a crash or a fault reboot from `from..to`.
async fn failed_in<C: ConnectionTrait>(
    conn: &C,
    target_id: i64,
    from: i64,
    to: i64,
) -> Result<bool, AppError> {
    use {crash_report::Column as C, reboot_report::Column as R};
    let crashes = crash_report::Entity::find()
        .filter(C::TargetId.eq(target_id))
        .filter(C::OccurredAt.gte(from))
        .filter(C::OccurredAt.lt(to))
        .count(conn)
        .await?;
    let reboots = reboot_report::Entity::find()
        .filter(R::TargetId.eq(target_id))
        .filter(R::OccurredAt.gte(from))
        .filter(R::OccurredAt.lt(to))
        .filter(R::Reason.is_in(ABNORMAL_REBOOTS))
        .count(conn)
        .await?;
    Ok(crashes + reboots > 0)
}

/// Marks the heartbeats whose interval contains `time`, returning the time per
/// set that is no longer crash-free.
pub(super) async fn spoil<C: ConnectionTrait>(
    conn: &C,
    target_id: i64,
    time: i64,
) -> Result<BTreeMap<i64, i64>, AppError> {
    use heartbeat::Column as H;
    let hit = Condition::all()
        .add(H::TargetId.eq(target_id))
        .add(H::Crashed.eq(false))
        .add(H::OccurredAt.gt(time))
        .add(
            H::OccurredAt
                .into_expr()
                .sub(H::DurationMs.into_expr())
                .lte(time),
        );
    let rows: Vec<(Option<i64>, i64)> = heartbeat::Entity::find()
        .select_only()
        .column(H::DsId)
        .column(H::CountedMs)
        .filter(hit.clone())
        .into_tuple()
        .all(conn)
        .await?;
    heartbeat::Entity::update_many()
        .col_expr(H::Crashed, Expr::value(true))
        .filter(hit)
        .exec(conn)
        .await?;
    let mut spoiled = BTreeMap::new();
    for (ds, ms) in rows {
        if let Some(ds) = ds.filter(|_| ms > 0) {
            *spoiled.entry(ds).or_default() += ms;
        }
    }
    Ok(spoiled)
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
