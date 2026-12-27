//! `reboot_report`: why a device says it last rebooted.

use sea_orm::entity::prelude::*;

#[derive(Clone, Debug, PartialEq, DeriveEntityModel)]
#[sea_orm(table_name = "reboot_report")]
pub struct Model {
    #[sea_orm(primary_key)]
    pub id: i64,
    pub target_id: i64,
    /// The device's own id for this report, a lowercase UUID; unique per target.
    pub report_id: Option<String>,
    /// One of `domain::diagnostics::REBOOT_REASONS`.
    pub reason: String,
    pub boot_id: String,
    pub software_version: Option<String>,
    /// The device's own time, epoch millis.
    pub occurred_at: i64,
    /// When raptor received the report.
    pub created_at: i64,
    /// Tenant this row belongs to — see `target::Model::tenant` for the rationale.
    #[sea_orm(default_value = "DEFAULT")]
    pub tenant: String,
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
