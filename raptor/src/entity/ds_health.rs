//! `ds_health`: uptime and crashes of one target on one distribution set.

use sea_orm::entity::prelude::*;

#[derive(Clone, Debug, PartialEq, DeriveEntityModel)]
#[sea_orm(table_name = "ds_health")]
pub struct Model {
    #[sea_orm(primary_key)]
    pub id: i64,
    pub ds_id: i64,
    pub target_id: i64,
    pub uptime_ms: i64,
    /// The part of `uptime_ms` that isn't crash-free: clock hours with a crash,
    /// and heartbeats that had one.
    pub crashed_ms: i64,
    /// The part of `uptime_ms` that heartbeats measured; the rest is estimated.
    pub measured_ms: i64,
    pub crashes: i64,
    pub abnormal_reboots: i64,
    /// When tracking began for this pair, or the earliest time counted if a
    /// heartbeat covered some from before.
    pub since: i64,
    /// Tenant this row belongs to — see `target::Model::tenant` for the rationale.
    #[sea_orm(default_value = "DEFAULT")]
    pub tenant: String,
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
