//! hawkBit 1.2.0's auto-assignment entity (#211): auto-assignment moves off
//! `target_filter` into its own table with an approval gate and lifecycle.
//!
//! Every filter with an auto-assign set becomes a `running` auto-assignment
//! named after it and linked by `target_filter_id`, as hawkBit's own
//! `V1_20_3__auto_assignment_approval` migration does. `confirmation_required`
//! is `true` on migrated rows: it only matters with the confirmation flow on,
//! where `true` is what those filters already did.
//!
//! No foreign keys, like the tables the tenant migration rebuilt on SQLite:
//! the code deletes auto-assignments with their set or filter.

use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[derive(DeriveIden)]
enum AutoAssignment {
    Table,
    Id,
    Tenant,
    Name,
    Description,
    Query,
    DsId,
    ActionType,
    Weight,
    ConfirmationRequired,
    StartAt,
    Status,
    ApprovalDecidedBy,
    ApprovalRemark,
    TargetFilterId,
    CreatedAt,
    UpdatedAt,
}

#[derive(DeriveIden)]
enum TargetFilter {
    Table,
    AutoAssignDsId,
    AutoAssignActionType,
}

const NAME_INDEX: &str = "auto_assignment_tenant_name";

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.create_table(
            Table::create()
                .table(AutoAssignment::Table)
                .if_not_exists()
                .col(
                    ColumnDef::new(AutoAssignment::Id)
                        .big_integer()
                        .not_null()
                        .auto_increment()
                        .primary_key(),
                )
                .col(
                    ColumnDef::new(AutoAssignment::Tenant)
                        .string()
                        .not_null()
                        .default("DEFAULT"),
                )
                .col(ColumnDef::new(AutoAssignment::Name).string().not_null())
                .col(ColumnDef::new(AutoAssignment::Description).string().null())
                .col(ColumnDef::new(AutoAssignment::Query).text().not_null())
                .col(
                    ColumnDef::new(AutoAssignment::DsId)
                        .big_integer()
                        .not_null(),
                )
                .col(
                    ColumnDef::new(AutoAssignment::ActionType)
                        .string()
                        .not_null(),
                )
                .col(ColumnDef::new(AutoAssignment::Weight).integer().null())
                .col(
                    ColumnDef::new(AutoAssignment::ConfirmationRequired)
                        .boolean()
                        .not_null()
                        .default(true),
                )
                .col(ColumnDef::new(AutoAssignment::StartAt).big_integer().null())
                .col(ColumnDef::new(AutoAssignment::Status).string().not_null())
                .col(
                    ColumnDef::new(AutoAssignment::ApprovalDecidedBy)
                        .string()
                        .null(),
                )
                .col(
                    ColumnDef::new(AutoAssignment::ApprovalRemark)
                        .string()
                        .null(),
                )
                .col(
                    ColumnDef::new(AutoAssignment::TargetFilterId)
                        .big_integer()
                        .null(),
                )
                .col(
                    ColumnDef::new(AutoAssignment::CreatedAt)
                        .big_integer()
                        .not_null(),
                )
                .col(
                    ColumnDef::new(AutoAssignment::UpdatedAt)
                        .big_integer()
                        .not_null(),
                )
                .to_owned(),
        )
        .await?;
        m.create_index(
            Index::create()
                .name(NAME_INDEX)
                .table(AutoAssignment::Table)
                .col(AutoAssignment::Tenant)
                .col(AutoAssignment::Name)
                .unique()
                .to_owned(),
        )
        .await?;
        m.get_connection()
            .execute_unprepared(
                "INSERT INTO auto_assignment (tenant, name, query, ds_id, action_type, \
                 confirmation_required, status, target_filter_id, created_at, updated_at) \
                 SELECT tenant, name, query, auto_assign_ds_id, \
                 COALESCE(auto_assign_action_type, 'forced'), TRUE, 'running', id, \
                 updated_at, updated_at \
                 FROM target_filter WHERE auto_assign_ds_id IS NOT NULL",
            )
            .await?;
        // One column per statement: SQLite takes a single ALTER action.
        for col in [
            TargetFilter::AutoAssignDsId,
            TargetFilter::AutoAssignActionType,
        ] {
            m.alter_table(
                Table::alter()
                    .table(TargetFilter::Table)
                    .drop_column(col)
                    .to_owned(),
            )
            .await?;
        }
        Ok(())
    }

    /// Filter-linked auto-assignments go back onto their filters; standalone
    /// ones, approval state and lifecycle are lost.
    async fn down(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.alter_table(
            Table::alter()
                .table(TargetFilter::Table)
                .add_column(ColumnDef::new(TargetFilter::AutoAssignDsId).big_integer())
                .to_owned(),
        )
        .await?;
        m.alter_table(
            Table::alter()
                .table(TargetFilter::Table)
                .add_column(ColumnDef::new(TargetFilter::AutoAssignActionType).string())
                .to_owned(),
        )
        .await?;
        m.get_connection()
            .execute_unprepared(
                "UPDATE target_filter SET \
                 auto_assign_ds_id = (SELECT a.ds_id FROM auto_assignment a \
                   WHERE a.target_filter_id = target_filter.id), \
                 auto_assign_action_type = (SELECT a.action_type FROM auto_assignment a \
                   WHERE a.target_filter_id = target_filter.id)",
            )
            .await?;
        m.drop_table(Table::drop().table(AutoAssignment::Table).to_owned())
            .await
    }
}
