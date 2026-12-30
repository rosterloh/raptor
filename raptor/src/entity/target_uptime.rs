//! `target_uptime`: where uptime tracking stands for one target, see
//! `domain::health`.

use sea_orm::entity::prelude::*;

#[derive(Clone, Debug, PartialEq, DeriveEntityModel)]
#[sea_orm(table_name = "target_uptime")]
pub struct Model {
    #[sea_orm(primary_key)]
    pub id: i64,
    pub target_id: i64,
    /// The set the running interval belongs to.
    pub ds_id: Option<i64>,
    pub last_contact: i64,
    /// Longest silence after `last_contact` still counted as uptime.
    pub max_gap_ms: i64,
    /// Clock hour of the last contact (epoch millis / 3 600 000), the uptime
    /// credited to `ds_id` in it, and whether the device crashed in it.
    pub hour: i64,
    pub hour_ms: i64,
    pub hour_crashed: bool,
    /// JSON list of the `[from, to]` spans already counted as uptime, on
    /// raptor's clock; see `domain::health::Spans`.
    #[sea_orm(column_type = "Text")]
    pub counted: String,
    /// Until then the target's uptime comes from heartbeats, not from contacts.
    pub measured_until: i64,
    /// Bumped by every write, so concurrent contacts can't credit twice.
    pub version: i64,
    /// Tenant this row belongs to — see `target::Model::tenant` for the rationale.
    #[sea_orm(default_value = "DEFAULT")]
    pub tenant: String,
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
