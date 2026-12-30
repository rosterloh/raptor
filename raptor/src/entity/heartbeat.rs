//! `heartbeat`: a device's account of an interval it was up (#269).

use sea_orm::entity::prelude::*;

#[derive(Clone, Debug, PartialEq, DeriveEntityModel)]
#[sea_orm(table_name = "heartbeat")]
pub struct Model {
    #[sea_orm(primary_key)]
    pub id: i64,
    pub target_id: i64,
    /// The device's own id for this report, a lowercase UUID; unique per target.
    pub report_id: String,
    /// The set it counts for.
    pub ds_id: Option<i64>,
    pub boot_id: String,
    pub software_version: Option<String>,
    /// End of the interval by the device's own clock, epoch millis.
    pub occurred_at: i64,
    pub duration_ms: i64,
    /// Time since boot at `occurred_at`.
    pub uptime_ms: Option<i64>,
    pub crashes: i64,
    /// JSON object of names to numbers.
    #[sea_orm(column_type = "Text")]
    pub metrics: String,
    /// The part of `duration_ms` added to `ds_id`'s uptime.
    pub counted_ms: i64,
    /// Whether that part is not crash-free.
    pub crashed: bool,
    /// When raptor received the report.
    pub created_at: i64,
    /// Tenant this row belongs to — see `target::Model::tenant` for the rationale.
    #[sea_orm(default_value = "DEFAULT")]
    pub tenant: String,
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
