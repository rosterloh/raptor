//! Device diagnostics (#191): validating and recording crash and reboot
//! reports, the hourly limits, and the sweep that expires reports. Grouping is in
//! [`super::crash_group`], uptime in [`super::health`] and heartbeats in
//! [`super::heartbeat`].
//!
//! A device may give a report an id and send it again until it gets an answer:
//! a repeat is answered from the first report and changes nothing (#266).
//!
//! Limits and retention go by when raptor received a report (`created_at`),
//! never by the device's own clock, which may say 1970.

use crate::domain::artifact::gc_blob;
use crate::domain::deployment::active_action;
use crate::domain::health::{ABNORMAL_REBOOTS, Contact, contact};
use crate::domain::quota::assert_quota;
use crate::domain::{crash_group, health};
use crate::entity::{crash_report, distribution_set, heartbeat, reboot_report, target};
use crate::error::AppError;
use crate::state::AppState;
use crate::storage::StoredArtifact;
use crate::util::now_ms;
use sea_orm::sea_query::{Expr, ExprTrait};
use sea_orm::{
    ActiveModelTrait, ActiveValue::Set, ColumnTrait, ConnectionTrait, EntityTrait, PaginatorTrait,
    QueryFilter, QueryOrder, QuerySelect, Select, SqlErr,
};
use serde::{Deserialize, Deserializer};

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

pub(super) const BOOT_ID_MAX: usize = 64;
const PROGRAM_MAX: usize = 256;
pub(super) const VERSION_MAX: usize = 128;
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
    #[serde(default, deserialize_with = "report_id")]
    pub report_id: Option<String>,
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

    /// As stored: a JSON array of lowercase hex.
    fn build_ids_json(&self) -> String {
        let ids: Vec<String> = self.build_ids.iter().map(|b| b.to_lowercase()).collect();
        serde_json::json!(ids).to_string()
    }
}

#[derive(Debug, Deserialize)]
pub struct RebootBody {
    pub reason: String,
    pub boot_id: String,
    /// Epoch millis on the device's clock.
    pub time: i64,
    pub software_version: Option<String>,
    #[serde(default, deserialize_with = "report_id")]
    pub report_id: Option<String>,
}

impl RebootBody {
    pub fn validate(&self) -> Result<(), AppError> {
        check_text("boot_id", &self.boot_id, BOOT_ID_MAX)?;
        if let Some(v) = &self.software_version {
            check_text("software_version", v, VERSION_MAX)?;
        }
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

/// A hyphenated UUID, lowercased so that its case doesn't matter.
pub(super) fn report_id<'de, D: Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    let Some(id) = Option::<String>::deserialize(d)? else {
        return Ok(None);
    };
    let uuid = id.len() == 36
        && id.bytes().enumerate().all(|(i, c)| match i {
            8 | 13 | 18 | 23 => c == b'-',
            _ => c.is_ascii_hexdigit(),
        });
    if !uuid {
        return Err(serde::de::Error::custom(
            "report_id must be a UUID such as 123e4567-e89b-42d3-a456-426614174000",
        ));
    }
    Ok(Some(id.to_ascii_lowercase()))
}

/// Control characters are refused because Postgres can't store a NUL.
pub(super) fn check_text(what: &str, v: &str, max: usize) -> Result<(), AppError> {
    if v.trim().is_empty() || v.chars().count() > max || v.chars().any(char::is_control) {
        return Err(AppError::BadRequest(format!(
            "{what} must be 1 to {max} characters with no control characters"
        )));
    }
    Ok(())
}

/// Rejects the report that would take the target past its hourly limit, with
/// `RateLimited` saying when there is room again.
pub async fn assert_crash_quota(st: &AppState, t: &target::Model) -> Result<(), AppError> {
    let sent = crash_report::Entity::find().filter(crash_report::Column::TargetId.eq(t.id));
    let limit = st.cfg.diagnostics.max_crashes_per_hour;
    let created_at = crash_report::Column::CreatedAt;
    assert_hourly_quota(&st.db, sent, created_at, limit, "hourly crash report", t).await
}

/// [`assert_crash_quota`] for any kind of report, given those the target `sent`.
pub(super) async fn assert_hourly_quota<C: ConnectionTrait, E: EntityTrait>(
    conn: &C,
    sent: Select<E>,
    created_at: E::Column,
    limit: u32,
    what: &str,
    t: &target::Model,
) -> Result<(), AppError>
where
    E::Model: Send + Sync,
{
    if limit == 0 {
        return Ok(());
    }
    let now = now_ms();
    let recent = sent.filter(created_at.gt(now - HOUR_MS));
    let message = match assert_quota(
        recent.clone().count(conn).await?,
        1,
        limit,
        what,
        &format!("target {}", t.controller_id),
    ) {
        Err(AppError::QuotaExceeded(message)) => message,
        other => return other,
    };
    // There is room once fewer than `limit` are left, so when the `limit`th
    // newest is an hour old.
    let blocking: Option<i64> = recent
        .select_only()
        .column(created_at)
        .order_by_desc(created_at)
        .offset(u64::from(limit) - 1)
        .limit(1)
        .into_tuple()
        .one(conn)
        .await?;
    let wait_ms = blocking.map_or(0, |at| at + HOUR_MS - now);
    Err(AppError::RateLimited {
        message,
        retry_after_secs: Ord::max(wait_ms, 1).unsigned_abs().div_ceil(1000),
    })
}

/// The target's installed set, and the one it was running when it made a report
/// naming `version`. That is the installed set unless only the set of its open
/// action has that version: the device booted it but has not reported success.
pub(super) async fn running_set(
    st: &AppState,
    target_id: i64,
    version: Option<&str>,
) -> Result<(Option<i64>, Option<i64>), AppError> {
    let pending = match version {
        Some(_) => active_action(&st.db, target_id).await?.map(|a| a.ds_id),
        None => None,
    };
    // Read again, after the action: an upload can take minutes, and the device
    // may have reported success meanwhile.
    let installed = target::Entity::find_by_id(target_id)
        .one(&st.db)
        .await?
        .and_then(|t| t.installed_ds_id);
    let (Some(version), Some(pending)) = (version, pending) else {
        return Ok((installed, installed));
    };
    let candidates = [installed, Some(pending)];
    let sets = distribution_set::Entity::find()
        .filter(distribution_set::Column::Id.is_in(candidates.into_iter().flatten()))
        .all(&st.db)
        .await?;
    let named = |id: &i64| {
        sets.iter()
            .any(|ds| ds.id == *id && ds.version.trim() == version.trim())
    };
    let running = candidates.into_iter().flatten().find(named).or(installed);
    Ok((installed, running))
}

/// The report this target already sent under this id.
pub async fn first_crash(
    st: &AppState,
    target_id: i64,
    report_id: Option<&str>,
) -> Result<Option<crash_report::Model>, AppError> {
    let Some(id) = report_id else {
        return Ok(None);
    };
    Ok(crash_report::Entity::find()
        .filter(crash_report::Column::TargetId.eq(target_id))
        .filter(crash_report::Column::ReportId.eq(id))
        .one(&st.db)
        .await?)
}

/// What a crash report came with, besides its manifest.
#[derive(Default)]
pub struct CrashBlobs {
    pub coredump: Option<StoredArtifact>,
    pub stacktrace: Option<StoredArtifact>,
    pub log: Option<StoredArtifact>,
}

/// The sha256 of a crash's core, stacktrace and log.
pub type CrashShas = [Option<String>; 3];

/// The sha256 and size of a report's stacktrace, sent with a core or alone.
pub fn stacktrace_blob(r: &crash_report::Model) -> Option<(&str, i64)> {
    if r.attachment_type == STACKTRACE {
        return Some((&r.attachment_sha256, r.attachment_size));
    }
    Some((r.stacktrace_sha256.as_deref()?, r.stacktrace_size))
}

/// Logs that a crash was answered from `first`; `sent` is what came this time.
pub fn log_repeated_crash(
    t: &target::Model,
    first: &crash_report::Model,
    m: &CrashManifest,
    sent: &CrashShas,
) {
    let stored: CrashShas = [
        (first.attachment_type == COREDUMP).then(|| first.attachment_sha256.clone()),
        stacktrace_blob(first).map(|(sha256, _)| sha256.to_owned()),
        first.log_sha256.clone(),
    ];
    let same = first.boot_id == m.boot_id
        && first.occurred_at == m.time
        && first.program == m.program
        && first.uptime_ms == m.uptime_ms
        && first.signal == m.signal
        && first.software_version == m.software_version
        && first.build_ids == m.build_ids_json()
        && stored == *sent;
    log_repeat("crash", t, first.id, first.report_id.as_deref(), same);
}

pub(super) fn log_repeat(
    kind: &str,
    t: &target::Model,
    id: i64,
    report_id: Option<&str>,
    same: bool,
) {
    let controller_id = &t.controller_id;
    if same {
        tracing::info!(%controller_id, kind, id, report_id, "report repeated");
    } else {
        tracing::warn!(
            %controller_id, kind, id, report_id,
            "report_id used again for a different report, which was dropped"
        );
    }
}

/// Records a crash whose blobs are already in the store, or returns the first
/// report if this is a repeat. The caller has a claim on the blobs until then,
/// which removes them if no row came to use them.
pub async fn record_crash(
    st: &AppState,
    t: &target::Model,
    m: CrashManifest,
    blobs: &CrashBlobs,
) -> Result<crash_report::Model, AppError> {
    let CrashBlobs {
        coredump,
        stacktrace,
        log,
    } = blobs;
    let (attachment_type, attachment, beside_core) = match (coredump, stacktrace) {
        (Some(core), trace) => (COREDUMP, core, trace.as_ref()),
        (None, Some(trace)) => (STACKTRACE, trace, None),
        (None, None) => {
            return Err(AppError::BadRequest(
                "multipart field 'coredump' or 'stacktrace' missing".into(),
            ));
        }
    };
    let repeat = async |e: AppError| match first_crash(st, t.id, m.report_id.as_deref()).await? {
        Some(first) => {
            let sent = [coredump, stacktrace, log].map(|b| b.as_ref().map(|b| b.sha256.clone()));
            log_repeated_crash(t, &first, &m, &sent);
            Ok(first)
        }
        None => Err(e),
    };
    // Again, now the upload is done: parallel ones all passed the first check.
    match assert_crash_quota(st, t).await {
        // The last place may have gone to another upload of this very report.
        Err(e @ AppError::RateLimited { .. }) => return repeat(e).await,
        other => other?,
    }
    let (installed, running) = running_set(st, t.id, m.software_version.as_deref()).await?;
    let inserted = crash_report::ActiveModel {
        target_id: Set(t.id),
        report_id: Set(m.report_id.clone()),
        ds_id: Set(running),
        boot_id: Set(m.boot_id.clone()),
        uptime_ms: Set(m.uptime_ms),
        occurred_at: Set(m.time),
        signal: Set(m.signal),
        program: Set(m.program.clone()),
        software_version: Set(m.software_version.clone()),
        build_ids: Set(m.build_ids_json()),
        attachment_type: Set(attachment_type.into()),
        attachment_sha256: Set(attachment.sha256.clone()),
        attachment_size: Set(attachment.size),
        stacktrace_sha256: Set(beside_core.map(|s| s.sha256.clone())),
        stacktrace_size: Set(beside_core.map_or(0, |s| s.size)),
        log_sha256: Set(log.as_ref().map(|l| l.sha256.clone())),
        log_size: Set(log.as_ref().map_or(0, |l| l.size)),
        created_at: Set(now_ms()),
        ..Default::default()
    }
    .insert(&st.db)
    .await;
    let r = match inserted {
        Err(e) if is_duplicate(&e) => return repeat(e.into()).await,
        other => other?,
    };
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
    let what = Contact::Crash {
        on: running,
        time: r.occurred_at,
        arrived: r.created_at,
    };
    contact(st, t.id, installed, what).await;
    Ok(r)
}

fn is_duplicate(e: &sea_orm::DbErr) -> bool {
    matches!(e.sql_err(), Some(SqlErr::UniqueConstraintViolation(_)))
}

/// Records a reboot, or returns the first report if this is a repeat.
pub async fn record_reboot(
    st: &AppState,
    t: &target::Model,
    b: RebootBody,
) -> Result<reboot_report::Model, AppError> {
    let (installed, running) = running_set(st, t.id, b.software_version.as_deref()).await?;
    let inserted = reboot_report::ActiveModel {
        target_id: Set(t.id),
        report_id: Set(b.report_id.clone()),
        reason: Set(b.reason.clone()),
        boot_id: Set(b.boot_id.clone()),
        software_version: Set(b.software_version.clone()),
        occurred_at: Set(b.time),
        created_at: Set(now_ms()),
        ..Default::default()
    }
    .insert(&st.db)
    .await;
    let r = match inserted {
        Err(e) if is_duplicate(&e) => {
            let first = reboot_report::Entity::find()
                .filter(reboot_report::Column::TargetId.eq(t.id))
                .filter(reboot_report::Column::ReportId.eq(b.report_id))
                .one(&st.db)
                .await?
                .ok_or(e)?;
            let same = first.reason == b.reason
                && first.boot_id == b.boot_id
                && first.occurred_at == b.time
                && first.software_version == b.software_version;
            log_repeat("reboot", t, first.id, first.report_id.as_deref(), same);
            return Ok(first);
        }
        other => other?,
    };
    tracing::info!(
        controller_id = %t.controller_id,
        reason = %r.reason,
        "reboot reported"
    );
    let abnormal = ABNORMAL_REBOOTS.contains(&r.reason.as_str());
    let what = Contact::Reboot {
        abnormal,
        on: running,
        time: r.occurred_at,
        arrived: r.created_at,
    };
    contact(st, t.id, installed, what).await;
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
        .flat_map(|r| {
            std::iter::once(&r.attachment_sha256)
                .chain(&r.stacktrace_sha256)
                .chain(&r.log_sha256)
        })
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
    pub heartbeats: u64,
    pub blobs: u64,
}

/// Deletes reports past `retention_days` and heartbeats past
/// `heartbeat_retention_days`, then the oldest crash reports until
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
        let (id, created_at) = (reboot_report::Column::Id, reboot_report::Column::CreatedAt);
        swept.reboots = expire::<reboot_report::Entity>(st, id, created_at, cutoff).await?;
        let groups = crash_group::expire(st, cutoff).await?;
        if groups > 0 {
            tracing::info!(groups, "expired crash groups");
        }
    }
    if cfg.heartbeat_retention_days > 0 {
        let cutoff = now_ms() - i64::from(cfg.heartbeat_retention_days) * DAY_MS;
        let (id, created_at) = (heartbeat::Column::Id, heartbeat::Column::CreatedAt);
        swept.heartbeats = expire::<heartbeat::Entity>(st, id, created_at, cutoff).await?;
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
                excess -= rows[n].attachment_size + rows[n].stacktrace_size + rows[n].log_size;
                n += 1;
            }
            rows.truncate(n);
            delete_crashes(st, &rows, &mut swept).await?;
        }
    }
    Ok(swept)
}

/// Deletes the rows created before `cutoff`, returning how many.
async fn expire<E: EntityTrait>(
    st: &AppState,
    id: E::Column,
    created_at: E::Column,
    cutoff: i64,
) -> Result<u64, AppError> {
    let mut deleted = 0;
    loop {
        let ids: Vec<i64> = E::find()
            .select_only()
            .column(id)
            .filter(created_at.lt(cutoff))
            .limit(BATCH)
            .into_tuple()
            .all(&st.db)
            .await?;
        if ids.is_empty() {
            return Ok(deleted);
        }
        deleted += E::delete_many()
            .filter(id.is_in(ids))
            .exec(&st.db)
            .await?
            .rows_affected;
    }
}

fn oldest_crashes() -> sea_orm::Select<crash_report::Entity> {
    crash_report::Entity::find()
        .order_by_asc(crash_report::Column::CreatedAt)
        .order_by_asc(crash_report::Column::Id)
        .limit(BATCH)
}

/// Sum of the sizes of every report's attachments and log. A blob two reports
/// share counts twice, so this can overstate what is on disk but never
/// understate it.
async fn total_bytes(st: &AppState) -> Result<i64, AppError> {
    let size = crash_report::Column::AttachmentSize
        .into_expr()
        .add(crash_report::Column::StacktraceSize.into_expr())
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
