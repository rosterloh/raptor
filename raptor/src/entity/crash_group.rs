//! `crash_group`: crashes that share a signature. The totals are recomputed from
//! `crash_group_target` and outlive the reports they counted.

use sea_orm::entity::prelude::*;

#[derive(Clone, Debug, PartialEq, DeriveEntityModel)]
#[sea_orm(table_name = "crash_group")]
pub struct Model {
    #[sea_orm(primary_key)]
    pub id: i64,
    /// Hex sha256, see `domain::crash_group::signature`.
    pub signature: String,
    pub title: String,
    /// File name of the program, not its path.
    pub program: String,
    pub signal: Option<i32>,
    pub count: i64,
    pub affected_targets: i64,
    /// First and last report, by raptor's clock.
    pub first_seen: i64,
    pub last_seen: i64,
    /// Tenant this row belongs to — see `target::Model::tenant` for the rationale.
    #[sea_orm(default_value = "DEFAULT")]
    pub tenant: String,
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
