//! Repeatable diagnostics reports (issue #266): the id a device gives a report,
//! unique per target, and the version it was running when it rebooted. Reports
//! without an id stay unlimited, as both databases allow repeated NULLs in a
//! unique index. One column per `ALTER TABLE`: SQLite can't add several at once.

use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[derive(DeriveIden)]
enum CrashReport {
    Table,
    Tenant,
    TargetId,
    ReportId,
}

#[derive(DeriveIden)]
enum RebootReport {
    Table,
    Tenant,
    TargetId,
    ReportId,
    SoftwareVersion,
}

const CRASH_UNIQUE: &str = "crash_report_tenant_target_report";
const REBOOT_UNIQUE: &str = "reboot_report_tenant_target_report";

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.alter_table(
            Table::alter()
                .table(CrashReport::Table)
                .add_column(ColumnDef::new(CrashReport::ReportId).string().null())
                .to_owned(),
        )
        .await?;
        for col in [RebootReport::ReportId, RebootReport::SoftwareVersion] {
            m.alter_table(
                Table::alter()
                    .table(RebootReport::Table)
                    .add_column(ColumnDef::new(col).string().null())
                    .to_owned(),
            )
            .await?;
        }
        m.create_index(
            Index::create()
                .name(CRASH_UNIQUE)
                .table(CrashReport::Table)
                .col(CrashReport::Tenant)
                .col(CrashReport::TargetId)
                .col(CrashReport::ReportId)
                .unique()
                .to_owned(),
        )
        .await?;
        m.create_index(
            Index::create()
                .name(REBOOT_UNIQUE)
                .table(RebootReport::Table)
                .col(RebootReport::Tenant)
                .col(RebootReport::TargetId)
                .col(RebootReport::ReportId)
                .unique()
                .to_owned(),
        )
        .await
    }

    async fn down(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.drop_index(
            Index::drop()
                .name(REBOOT_UNIQUE)
                .table(RebootReport::Table)
                .to_owned(),
        )
        .await?;
        m.drop_index(
            Index::drop()
                .name(CRASH_UNIQUE)
                .table(CrashReport::Table)
                .to_owned(),
        )
        .await?;
        for col in [RebootReport::SoftwareVersion, RebootReport::ReportId] {
            m.alter_table(
                Table::alter()
                    .table(RebootReport::Table)
                    .drop_column(col)
                    .to_owned(),
            )
            .await?;
        }
        m.alter_table(
            Table::alter()
                .table(CrashReport::Table)
                .drop_column(CrashReport::ReportId)
                .to_owned(),
        )
        .await
    }
}
