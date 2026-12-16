//! `sm_type_key`: a public signing key registered on a software-module type
//! (#197). Uploads to a module of a type with keys must be signed by one.

use sea_orm::entity::prelude::*;

#[derive(Clone, Debug, PartialEq, DeriveEntityModel)]
#[sea_orm(table_name = "sm_type_key")]
pub struct Model {
    #[sea_orm(primary_key)]
    pub id: i64,
    #[sea_orm(default_value = "DEFAULT")]
    pub tenant: String,
    pub sm_type_id: i64,
    /// `ecdsa-p256`, `ecdsa-p384`, `ed25519`, `rsa-2048` or `rsa-3072`.
    pub algorithm: String,
    /// Lowercase hex SHA-256 of the key bytes imgtool hashes into `KEYHASH`.
    pub key_hash: String,
    pub pem: String,
    pub created_at: i64,
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
