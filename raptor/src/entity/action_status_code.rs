//! `action_status_code`: a catalogue entry naming a device-reported status
//! code. Linked to `action_status.code` by value only.

use sea_orm::entity::prelude::*;

#[derive(Clone, Debug, PartialEq, DeriveEntityModel)]
#[sea_orm(table_name = "action_status_code")]
pub struct Model {
    #[sea_orm(primary_key)]
    pub id: i64,
    #[sea_orm(default_value = "DEFAULT")]
    pub tenant: String,
    pub code: i32,
    pub name: String,
    pub description: Option<String>,
    /// 0 (`TRACE`) to 4 (`ERROR`), as hawkBit stores it, so sorting follows the level.
    pub severity: i32,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
