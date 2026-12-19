//! Public signing keys registered on a software-module type (#197). Unique
//! per type through a named index, not an inline `unique_key()`, so it can
//! change later without a SQLite table rebuild.

use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[derive(DeriveIden)]
enum SmTypeKey {
    Table,
    Id,
    Tenant,
    SmTypeId,
    Algorithm,
    KeyHash,
    Pem,
    CreatedAt,
}

#[derive(DeriveIden)]
enum SoftwareModuleType {
    Table,
    Id,
}

const UNIQUE: &str = "sm_type_key_tenant_type_hash";

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.create_table(
            Table::create()
                .table(SmTypeKey::Table)
                .if_not_exists()
                .col(
                    ColumnDef::new(SmTypeKey::Id)
                        .big_integer()
                        .not_null()
                        .auto_increment()
                        .primary_key(),
                )
                .col(
                    ColumnDef::new(SmTypeKey::Tenant)
                        .string()
                        .not_null()
                        .default("DEFAULT"),
                )
                .col(ColumnDef::new(SmTypeKey::SmTypeId).big_integer().not_null())
                .col(
                    ColumnDef::new(SmTypeKey::Algorithm)
                        .string_len(32)
                        .not_null(),
                )
                .col(ColumnDef::new(SmTypeKey::KeyHash).string_len(64).not_null())
                .col(ColumnDef::new(SmTypeKey::Pem).text().not_null())
                .col(
                    ColumnDef::new(SmTypeKey::CreatedAt)
                        .big_integer()
                        .not_null(),
                )
                .foreign_key(
                    ForeignKey::create()
                        .from(SmTypeKey::Table, SmTypeKey::SmTypeId)
                        .to(SoftwareModuleType::Table, SoftwareModuleType::Id),
                )
                .to_owned(),
        )
        .await?;
        m.create_index(
            Index::create()
                .name(UNIQUE)
                .table(SmTypeKey::Table)
                .col(SmTypeKey::Tenant)
                .col(SmTypeKey::SmTypeId)
                .col(SmTypeKey::KeyHash)
                .unique()
                .to_owned(),
        )
        .await
    }

    async fn down(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.drop_table(Table::drop().table(SmTypeKey::Table).to_owned())
            .await
    }
}
