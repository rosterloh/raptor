//! `auto_assignment`: a FIQL query plus a distribution set assigned to every
//! matching target, with hawkBit 1.2.0's approval gate and lifecycle.

use sea_orm::entity::prelude::*;

#[derive(Clone, Debug, PartialEq, DeriveEntityModel)]
#[sea_orm(table_name = "auto_assignment")]
pub struct Model {
    #[sea_orm(primary_key)]
    pub id: i64,
    pub name: String,
    pub description: Option<String>,
    /// FIQL query evaluated against targets.
    pub query: String,
    pub ds_id: i64,
    /// `forced`, `soft` or `downloadonly`.
    pub action_type: String,
    /// Stored and reported; raptor has no action weights to apply it to.
    pub weight: Option<i32>,
    /// With the confirmation flow on, `false` skips confirmation for the
    /// actions this creates.
    pub confirmation_required: bool,
    /// Not run before this epoch-millis time.
    pub start_at: Option<i64>,
    /// `waiting_for_approval`, `approval_denied`, `ready`, `paused` or `running`.
    pub status: String,
    pub approval_decided_by: Option<String>,
    pub approval_remark: Option<String>,
    /// The target filter this belongs to, when created through `autoAssignDS`
    /// (or migrated from one).
    pub target_filter_id: Option<i64>,
    pub created_at: i64,
    pub updated_at: i64,
    /// Tenant this row belongs to — see `target::Model::tenant` for the rationale.
    #[sea_orm(default_value = "DEFAULT")]
    pub tenant: String,
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
