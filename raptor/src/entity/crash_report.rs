//! `crash_report`: one crash a device reported. The core, stacktrace and log
//! tail are blobs in the artifact store, named by sha256.

use sea_orm::entity::prelude::*;

#[derive(Clone, Debug, PartialEq, DeriveEntityModel)]
#[sea_orm(table_name = "crash_report")]
pub struct Model {
    #[sea_orm(primary_key)]
    pub id: i64,
    pub target_id: i64,
    /// The device's own id for this report, a lowercase UUID; unique per target.
    pub report_id: Option<String>,
    /// The set it counts against, see `domain::diagnostics::running_set`;
    /// cleared when that set is deleted.
    pub ds_id: Option<i64>,
    pub boot_id: String,
    pub uptime_ms: Option<i64>,
    /// When the device says it crashed, epoch millis. Device clocks lie, so
    /// limits and retention use `created_at`.
    pub occurred_at: i64,
    pub signal: Option<i32>,
    pub program: String,
    pub software_version: Option<String>,
    /// JSON array of GNU build-ids, lowercase hex.
    pub build_ids: String,
    /// `coredump` or `stacktrace`; `coredump` if it came with both.
    pub attachment_type: String,
    pub attachment_sha256: String,
    pub attachment_size: i64,
    /// The stacktrace that came with a core; one sent alone is the attachment.
    pub stacktrace_sha256: Option<String>,
    /// `0` without one.
    pub stacktrace_size: i64,
    pub log_sha256: Option<String>,
    /// `0` without a log.
    pub log_size: i64,
    /// When raptor received the report.
    pub created_at: i64,
    /// Its `crash_group`; `None` until grouped, which the sweep retries.
    pub group_id: Option<i64>,
    /// Tenant this row belongs to — see `target::Model::tenant` for the rationale.
    #[sea_orm(default_value = "DEFAULT")]
    pub tenant: String,
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
