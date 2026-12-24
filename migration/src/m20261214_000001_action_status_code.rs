//! Action status code catalogue (issue #217): names and severities for the
//! codes devices report. Linked to `action_status.code` by value only. `code`
//! is unique per tenant through a named index, not an inline `unique_key()`,
//! so it can change later without a SQLite table rebuild.

use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[derive(DeriveIden)]
enum ActionStatusCode {
    Table,
    Id,
    Tenant,
    Code,
    Name,
    Description,
    Severity,
    CreatedAt,
    UpdatedAt,
}

#[derive(DeriveIden)]
enum ActionStatus {
    Table,
    Code,
}

const UNIQUE: &str = "action_status_code_tenant_code";
// The undocumented-codes listing scans distinct `action_status.code`.
const STATUS_CODE: &str = "action_status_code_idx";

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.create_table(
            Table::create()
                .table(ActionStatusCode::Table)
                .if_not_exists()
                .col(
                    ColumnDef::new(ActionStatusCode::Id)
                        .big_integer()
                        .not_null()
                        .auto_increment()
                        .primary_key(),
                )
                .col(
                    ColumnDef::new(ActionStatusCode::Tenant)
                        .string()
                        .not_null()
                        .default("DEFAULT"),
                )
                .col(ColumnDef::new(ActionStatusCode::Code).integer().not_null())
                .col(
                    ColumnDef::new(ActionStatusCode::Name)
                        .string_len(128)
                        .not_null(),
                )
                .col(
                    ColumnDef::new(ActionStatusCode::Description)
                        .string_len(512)
                        .null(),
                )
                .col(
                    ColumnDef::new(ActionStatusCode::Severity)
                        .integer()
                        .not_null(),
                )
                .col(
                    ColumnDef::new(ActionStatusCode::CreatedAt)
                        .big_integer()
                        .not_null(),
                )
                .col(
                    ColumnDef::new(ActionStatusCode::UpdatedAt)
                        .big_integer()
                        .not_null(),
                )
                .to_owned(),
        )
        .await?;
        m.create_index(
            Index::create()
                .name(UNIQUE)
                .table(ActionStatusCode::Table)
                .col(ActionStatusCode::Tenant)
                .col(ActionStatusCode::Code)
                .unique()
                .to_owned(),
        )
        .await?;
        m.create_index(
            Index::create()
                .if_not_exists()
                .name(STATUS_CODE)
                .table(ActionStatus::Table)
                .col(ActionStatus::Code)
                .to_owned(),
        )
        .await
    }

    async fn down(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.drop_index(
            Index::drop()
                .name(STATUS_CODE)
                .table(ActionStatus::Table)
                .to_owned(),
        )
        .await?;
        m.drop_table(Table::drop().table(ActionStatusCode::Table).to_owned())
            .await
    }
}
