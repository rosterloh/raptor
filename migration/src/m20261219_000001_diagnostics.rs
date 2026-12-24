//! Crash and reboot reports from devices (issue #191). Attachment bytes live
//! in the artifact store; these rows hold their sha256. `ds_id` has no foreign
//! key, like `target.installed_ds_id`: deleting a set clears it.

use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[derive(DeriveIden)]
enum CrashReport {
    Table,
    Id,
    Tenant,
    TargetId,
    DsId,
    BootId,
    UptimeMs,
    OccurredAt,
    Signal,
    Program,
    SoftwareVersion,
    BuildIds,
    AttachmentType,
    AttachmentSha256,
    AttachmentSize,
    LogSha256,
    LogSize,
    CreatedAt,
}

#[derive(DeriveIden)]
enum RebootReport {
    Table,
    Id,
    Tenant,
    TargetId,
    Reason,
    BootId,
    OccurredAt,
    CreatedAt,
}

#[derive(DeriveIden)]
enum Target {
    Table,
    Id,
}

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.create_table(
            Table::create()
                .table(CrashReport::Table)
                .if_not_exists()
                .col(
                    ColumnDef::new(CrashReport::Id)
                        .big_integer()
                        .not_null()
                        .auto_increment()
                        .primary_key(),
                )
                .col(
                    ColumnDef::new(CrashReport::Tenant)
                        .string()
                        .not_null()
                        .default("DEFAULT"),
                )
                .col(
                    ColumnDef::new(CrashReport::TargetId)
                        .big_integer()
                        .not_null(),
                )
                .col(ColumnDef::new(CrashReport::DsId).big_integer().null())
                .col(ColumnDef::new(CrashReport::BootId).string().not_null())
                .col(ColumnDef::new(CrashReport::UptimeMs).big_integer().null())
                .col(
                    ColumnDef::new(CrashReport::OccurredAt)
                        .big_integer()
                        .not_null(),
                )
                .col(ColumnDef::new(CrashReport::Signal).integer().null())
                .col(ColumnDef::new(CrashReport::Program).string().not_null())
                .col(ColumnDef::new(CrashReport::SoftwareVersion).string().null())
                .col(ColumnDef::new(CrashReport::BuildIds).text().not_null())
                .col(
                    ColumnDef::new(CrashReport::AttachmentType)
                        .string()
                        .not_null(),
                )
                .col(
                    ColumnDef::new(CrashReport::AttachmentSha256)
                        .string()
                        .not_null(),
                )
                .col(
                    ColumnDef::new(CrashReport::AttachmentSize)
                        .big_integer()
                        .not_null(),
                )
                .col(ColumnDef::new(CrashReport::LogSha256).string().null())
                .col(
                    ColumnDef::new(CrashReport::LogSize)
                        .big_integer()
                        .not_null()
                        .default(0),
                )
                .col(
                    ColumnDef::new(CrashReport::CreatedAt)
                        .big_integer()
                        .not_null(),
                )
                .foreign_key(
                    ForeignKey::create()
                        .from(CrashReport::Table, CrashReport::TargetId)
                        .to(Target::Table, Target::Id),
                )
                .to_owned(),
        )
        .await?;
        m.create_table(
            Table::create()
                .table(RebootReport::Table)
                .if_not_exists()
                .col(
                    ColumnDef::new(RebootReport::Id)
                        .big_integer()
                        .not_null()
                        .auto_increment()
                        .primary_key(),
                )
                .col(
                    ColumnDef::new(RebootReport::Tenant)
                        .string()
                        .not_null()
                        .default("DEFAULT"),
                )
                .col(
                    ColumnDef::new(RebootReport::TargetId)
                        .big_integer()
                        .not_null(),
                )
                .col(ColumnDef::new(RebootReport::Reason).string().not_null())
                .col(ColumnDef::new(RebootReport::BootId).string().not_null())
                .col(
                    ColumnDef::new(RebootReport::OccurredAt)
                        .big_integer()
                        .not_null(),
                )
                .col(
                    ColumnDef::new(RebootReport::CreatedAt)
                        .big_integer()
                        .not_null(),
                )
                .foreign_key(
                    ForeignKey::create()
                        .from(RebootReport::Table, RebootReport::TargetId)
                        .to(Target::Table, Target::Id),
                )
                .to_owned(),
        )
        .await?;
        for index in [
            // The hourly limit and the per-target list.
            Index::create()
                .name("crash_report_tenant_target_created")
                .table(CrashReport::Table)
                .col(CrashReport::Tenant)
                .col(CrashReport::TargetId)
                .col(CrashReport::CreatedAt)
                .to_owned(),
            Index::create()
                .name("reboot_report_tenant_target_created")
                .table(RebootReport::Table)
                .col(RebootReport::Tenant)
                .col(RebootReport::TargetId)
                .col(RebootReport::CreatedAt)
                .to_owned(),
            // The retention sweep, oldest first.
            Index::create()
                .name("crash_report_created")
                .table(CrashReport::Table)
                .col(CrashReport::CreatedAt)
                .to_owned(),
            Index::create()
                .name("reboot_report_created")
                .table(RebootReport::Table)
                .col(RebootReport::CreatedAt)
                .to_owned(),
            // Blob reference checks.
            Index::create()
                .name("crash_report_attachment_sha256")
                .table(CrashReport::Table)
                .col(CrashReport::AttachmentSha256)
                .to_owned(),
            Index::create()
                .name("crash_report_log_sha256")
                .table(CrashReport::Table)
                .col(CrashReport::LogSha256)
                .to_owned(),
        ] {
            m.create_index(index).await?;
        }
        Ok(())
    }

    async fn down(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.drop_table(Table::drop().table(RebootReport::Table).to_owned())
            .await?;
        m.drop_table(Table::drop().table(CrashReport::Table).to_owned())
            .await
    }
}
