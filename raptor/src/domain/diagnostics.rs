//! Device diagnostics (#191): validating and recording crash and reboot
//! reports, the hourly crash limit, and the sweep that expires both. Grouping
//! is in [`super::crash_group`], uptime in [`super::health`].
//!
//! Limits and retention go by when raptor received a report (`created_at`),
//! never by the device's own clock, which may say 1970.

use crate::domain::artifact::gc_blob;
use crate::domain::health::{ABNORMAL_REBOOTS, Contact, contact};
use crate::domain::quota::assert_quota;
use crate::domain::{crash_group, health};
use crate::entity::{crash_report, reboot_report, target};
use crate::error::AppError;
use crate::state::AppState;
use crate::storage::StoredArtifact;
use crate::util::now_ms;
use sea_orm::sea_query::{Expr, ExprTrait};
use sea_orm::{
    ActiveModelTrait, ActiveValue::Set, ColumnTrait, ConnectionTrait, EntityTrait, PaginatorTrait,
    QueryFilter, QueryOrder, QuerySelect,
};
use serde::Deserialize;

pub const COREDUMP: &str = "coredump";
pub const STACKTRACE: &str = "stacktrace";

/// Why a device rebooted. raptor's own names.
pub const REBOOT_REASONS: [&str; 23] = [
    "unknown",
    "power_on",
    "user_shutdown",
    "user_reset",
    "software_reset",
    "button_reset",
    "pin_reset",
    "firmware_update",
    "firmware_update_failed",
    "low_power",
    "brown_out",
    "deep_sleep",
    "debugger",
    "self_test",
    "hardware_watchdog",
    "software_watchdog",
    "kernel_panic",
    "assertion",
    "cpu_fault",
    "memory_fault",
    "clock_fault",
    "security_fault",
    "over_temperature",
];

const HOUR_MS: i64 = 60 * 60 * 1000;
const DAY_MS: i64 = 24 * HOUR_MS;

/// Rows per statement in the sweep, bounding its `IN (...)` lists.
const BATCH: u64 = 1000;

const BOOT_ID_MAX: usize = 64;
const PROGRAM_MAX: usize = 256;
const VERSION_MAX: usize = 128;
const BUILD_IDS_MAX: usize = 512;
/// Hex digits; a GNU build-id is usually 40 (SHA-1).
const BUILD_ID_LEN_MAX: usize = 64;

/// The `manifest` part of a crash report. Unknown keys are ignored, so a newer
/// device script can talk to an older server.
#[derive(Debug, Deserialize)]
pub struct CrashManifest {
    pub boot_id: String,
    /// Epoch millis on the device's clock.
    pub time: i64,
    pub program: String,
    pub uptime_ms: Option<i64>,
    pub signal: Option<i32>,
    pub software_version: Option<String>,
    #[serde(default)]
    pub build_ids: Vec<String>,
}

impl CrashManifest {
    pub fn validate(&self) -> Result<(), AppError> {
        check_text("boot_id", &self.boot_id, BOOT_ID_MAX)?;
        check_text("program", &self.program, PROGRAM_MAX)?;
        if let Some(v) = &self.software_version {
            check_text("software_version", v, VERSION_MAX)?;
        }
        if self.uptime_ms.is_some_and(|u| u < 0) {
            return Err(AppError::BadRequest(
                "uptime_ms must not be negative".into(),
            ));
        }
        if self.build_ids.len() > BUILD_IDS_MAX {
            return Err(AppError::BadRequest(format!(
                "more than {BUILD_IDS_MAX} build_ids"
            )));
        }
        if let Some(b) = self.build_ids.iter().find(|b| {
            b.is_empty() || b.len() > BUILD_ID_LEN_MAX || !b.bytes().all(|c| c.is_ascii_hexdigit())
        }) {
            return Err(AppError::BadRequest(format!("invalid build id {b:.80?}")));
        }
        Ok(())
    }
}

#[derive(Debug, Deserialize)]
pub struct RebootBody {
    pub reason: String,
    pub boot_id: String,
    /// Epoch millis on the device's clock.
    pub time: i64,
}

impl RebootBody {
    pub fn validate(&self) -> Result<(), AppError> {
        check_text("boot_id", &self.boot_id, BOOT_ID_MAX)?;
        if !REBOOT_REASONS.contains(&self.reason.as_str()) {
            return Err(AppError::BadRequest(format!(
                "unknown reboot reason {:.40?}; expected one of {}",
                self.reason,
                REBOOT_REASONS.join(", ")
            )));
        }
        Ok(())
    }
}

/// Control characters are refused because Postgres can't store a NUL.
fn check_text(what: &str, v: &str, max: usize) -> Result<(), AppError> {
    if v.trim().is_empty() || v.chars().count() > max || v.chars().any(char::is_control) {
        return Err(AppError::BadRequest(format!(
            "{what} must be 1 to {max} characters with no control characters"
        )));
    }
    Ok(())
}

/// Rejects the report that would take the target past its hourly limit.
pub async fn assert_crash_quota(st: &AppState, t: &target::Model) -> Result<(), AppError> {
    let limit = st.cfg.diagnostics.max_crashes_per_hour;
    if limit == 0 {
        return Ok(());
    }
    let recent = crash_report::Entity::find()
        .filter(crash_report::Column::TargetId.eq(t.id))
        .filter(crash_report::Column::CreatedAt.gt(now_ms() - HOUR_MS))
        .count(&st.db)
        .await?;
    assert_quota(
        recent,
        1,
        limit,
        "hourly crash report",
        &format!("target {}", t.controller_id),
    )
}

/// Records a crash whose blobs are already in the store. The caller removes
/// those blobs if this fails.
pub async fn record_crash(
    st: &AppState,
    t: &target::Model,
    m: CrashManifest,
    attachment_type: &str,
    attachment: &StoredArtifact,
    log: Option<&StoredArtifact>,
) -> Result<crash_report::Model, AppError> {
    // Again, now the upload is done: parallel ones all passed the first check.
    assert_crash_quota(st, t).await?;
    let build_ids: Vec<String> = m.build_ids.iter().map(|b| b.to_lowercase()).collect();
    let r = crash_report::ActiveModel {
        target_id: Set(t.id),
        ds_id: Set(t.installed_ds_id),
        boot_id: Set(m.boot_id),
        uptime_ms: Set(m.uptime_ms),
        occurred_at: Set(m.time),
        signal: Set(m.signal),
        program: Set(m.program),
        software_version: Set(m.software_version),
        build_ids: Set(serde_json::json!(build_ids).to_string()),
        attachment_type: Set(attachment_type.into()),
        attachment_sha256: Set(attachment.sha256.clone()),
        attachment_size: Set(attachment.size),
        log_sha256: Set(log.map(|l| l.sha256.clone())),
        log_size: Set(log.map_or(0, |l| l.size)),
        created_at: Set(now_ms()),
        ..Default::default()
    }
    .insert(&st.db)
    .await?;
    tracing::info!(
        controller_id = %t.controller_id,
        crash_id = r.id,
        program = %r.program,
        signal = r.signal,
        "crash reported"
    );
    // The report is stored, so neither step may fail the request: that would
    // delete its blobs. The sweep retries the grouping.
    if let Err(e) = crash_group::group_report(st, &r).await {
        tracing::warn!(error = ?e, crash_id = r.id, "crash not grouped");
    }
    contact(st, t.id, t.installed_ds_id, Contact::Crash).await;
    Ok(r)
}

pub async fn record_reboot(
    st: &AppState,
    t: &target::Model,
    b: RebootBody,
) -> Result<reboot_report::Model, AppError> {
    let r = reboot_report::ActiveModel {
        target_id: Set(t.id),
        reason: Set(b.reason),
        boot_id: Set(b.boot_id),
        occurred_at: Set(b.time),
        created_at: Set(now_ms()),
        ..Default::default()
    }
    .insert(&st.db)
    .await?;
    tracing::info!(
        controller_id = %t.controller_id,
        reason = %r.reason,
        "reboot reported"
    );
    let abnormal = ABNORMAL_REBOOTS.contains(&r.reason.as_str());
    contact(st, t.id, t.installed_ds_id, Contact::Reboot { abnormal }).await;
    Ok(r)
}

/// Deletes a target's reports, returning the sha256 of every blob they held,
/// for [`gc_blob`] once the caller has committed.
pub(crate) async fn delete_for_target<C: ConnectionTrait>(
    conn: &C,
    target_id: i64,
) -> Result<Vec<String>, AppError> {
    let crashes = crash_report::Entity::find()
        .filter(crash_report::Column::TargetId.eq(target_id))
        .all(conn)
        .await?;
    crash_report::Entity::delete_many()
        .filter(crash_report::Column::TargetId.eq(target_id))
        .exec(conn)
        .await?;
    reboot_report::Entity::delete_many()
        .filter(reboot_report::Column::TargetId.eq(target_id))
        .exec(conn)
        .await?;
    crash_group::delete_for_target(conn, target_id).await?;
    health::delete_for_target(conn, target_id).await?;
    Ok(shas(&crashes))
}

/// Forgets a set that is being deleted, with its health; its crash reports stay.
pub(crate) async fn clear_ds<C: ConnectionTrait>(conn: &C, ds_id: i64) -> Result<(), AppError> {
    crash_report::Entity::update_many()
        .col_expr(crash_report::Column::DsId, Expr::value(None::<i64>))
        .filter(crash_report::Column::DsId.eq(ds_id))
        .exec(conn)
        .await?;
    health::delete_for_ds(conn, ds_id).await
}

/// Distinct blobs the given reports hold.
fn shas(rows: &[crash_report::Model]) -> Vec<String> {
    let mut v: Vec<String> = rows
        .iter()
        .flat_map(|r| std::iter::once(&r.attachment_sha256).chain(&r.log_sha256))
        .cloned()
        .collect();
    v.sort();
    v.dedup();
    v
}

/// What one sweep removed.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Swept {
    pub crashes: u64,
    pub reboots: u64,
    pub blobs: u64,
}

/// Deletes reports past `retention_days`, then the oldest crash reports until
/// the rest fit in `max_total_bytes`. Also groups reports that have no group,
/// and drops groups not seen for `retention_days`.
pub async fn run_sweep(st: &AppState) -> Result<Swept, AppError> {
    let cfg = &st.cfg.diagnostics;
    let mut swept = Swept::default();
    if cfg.retention_days > 0 {
        let cutoff = now_ms() - i64::from(cfg.retention_days) * DAY_MS;
        loop {
            let rows = oldest_crashes()
                .filter(crash_report::Column::CreatedAt.lt(cutoff))
                .all(&st.db)
                .await?;
            if rows.is_empty() {
                break;
            }
            delete_crashes(st, &rows, &mut swept).await?;
        }
        loop {
            let ids: Vec<i64> = reboot_report::Entity::find()
                .select_only()
                .column(reboot_report::Column::Id)
                .filter(reboot_report::Column::CreatedAt.lt(cutoff))
                .limit(BATCH)
                .into_tuple()
                .all(&st.db)
                .await?;
            if ids.is_empty() {
                break;
            }
            swept.reboots += reboot_report::Entity::delete_many()
                .filter(reboot_report::Column::Id.is_in(ids))
                .exec(&st.db)
                .await?
                .rows_affected;
        }
        let groups = crash_group::expire(st, cutoff).await?;
        if groups > 0 {
            tracing::info!(groups, "expired crash groups");
        }
    }
    let grouped = crash_group::group_pending(st).await?;
    if grouped > 0 {
        tracing::info!(crashes = grouped, "grouped earlier crash reports");
    }
    if cfg.max_total_bytes > 0 {
        let max = i64::try_from(cfg.max_total_bytes).unwrap_or(i64::MAX);
        let mut excess = total_bytes(st).await? - max;
        while excess > 0 {
            let mut rows = oldest_crashes().all(&st.db).await?;
            if rows.is_empty() {
                break;
            }
            let mut n = 0;
            while excess > 0 && n < rows.len() {
                excess -= rows[n].attachment_size + rows[n].log_size;
                n += 1;
            }
            rows.truncate(n);
            delete_crashes(st, &rows, &mut swept).await?;
        }
    }
    Ok(swept)
}

fn oldest_crashes() -> sea_orm::Select<crash_report::Entity> {
    crash_report::Entity::find()
        .order_by_asc(crash_report::Column::CreatedAt)
        .order_by_asc(crash_report::Column::Id)
        .limit(BATCH)
}

/// Sum of every report's attachment and log size. A blob two reports share
/// counts twice, so this can overstate what is on disk but never understate it.
async fn total_bytes(st: &AppState) -> Result<i64, AppError> {
    let size = crash_report::Column::AttachmentSize
        .into_expr()
        .add(crash_report::Column::LogSize.into_expr());
    Ok(crash_report::Entity::find()
        .select_only()
        // Postgres sums bigints to a numeric.
        .expr(size.sum().cast_as("BIGINT"))
        .into_tuple::<Option<i64>>()
        .one(&st.db)
        .await?
        .flatten()
        .unwrap_or(0))
}

/// Rows first, then the blobs nothing references any more.
async fn delete_crashes(
    st: &AppState,
    rows: &[crash_report::Model],
    swept: &mut Swept,
) -> Result<(), AppError> {
    swept.crashes += crash_report::Entity::delete_many()
        .filter(crash_report::Column::Id.is_in(rows.iter().map(|r| r.id)))
        .exec(&st.db)
        .await?
        .rows_affected;
    for sha in shas(rows) {
        if gc_blob(st, &sha).await? {
            swept.blobs += 1;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn manifest(edit: serde_json::Value) -> Result<(), AppError> {
        let mut m = serde_json::json!({"boot_id": "b", "time": 0, "program": "/usr/bin/app"});
        for (k, v) in edit.as_object().unwrap() {
            m[k] = v.clone();
        }
        serde_json::from_value::<CrashManifest>(m)
            .unwrap()
            .validate()
    }

    #[test]
    fn manifest_bounds() {
        let ok = |v| assert!(manifest(v).is_ok());
        let bad = |v| assert!(manifest(v).is_err());
        ok(serde_json::json!({"some_future_key": 1}));
        ok(serde_json::json!({"build_ids": ["ABCDEF0123"], "uptime_ms": 0}));
        ok(serde_json::json!({"boot_id": "x".repeat(BOOT_ID_MAX)}));
        bad(serde_json::json!({"boot_id": "x".repeat(BOOT_ID_MAX + 1)}));
        bad(serde_json::json!({"boot_id": " "}));
        bad(serde_json::json!({"program": "a\u{0}b"}));
        bad(serde_json::json!({"uptime_ms": -1}));
        bad(serde_json::json!({"build_ids": ["not-hex"]}));
        bad(serde_json::json!({"build_ids": [""]}));
        bad(serde_json::json!({"build_ids": vec!["ab"; BUILD_IDS_MAX + 1]}));
    }
}
