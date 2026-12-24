//! `crash_group_target`: how often one target hit one crash group on one set.

use sea_orm::entity::prelude::*;

#[derive(Clone, Debug, PartialEq, DeriveEntityModel)]
#[sea_orm(table_name = "crash_group_target")]
pub struct Model {
    #[sea_orm(primary_key)]
    pub id: i64,
    pub group_id: i64,
    pub target_id: i64,
    /// `0` when no set was installed. Stays after the set is deleted; ids are
    /// never reused.
    pub ds_id: i64,
    pub count: i64,
    pub first_seen: i64,
    pub last_seen: i64,
    /// Tenant this row belongs to — see `target::Model::tenant` for the rationale.
    #[sea_orm(default_value = "DEFAULT")]
    pub tenant: String,
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
