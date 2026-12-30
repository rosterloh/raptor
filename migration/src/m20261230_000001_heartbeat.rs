//! Heartbeats (issue #269) and what uptime tracking needs to count them next to
//! polls: the time already counted per target, until when it is measured, and
//! how much of a set's uptime was.

use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[derive(DeriveIden)]
enum Heartbeat {
    Table,
    Id,
    Tenant,
    TargetId,
    ReportId,
    DsId,
    BootId,
    SoftwareVersion,
    OccurredAt,
    DurationMs,
    UptimeMs,
    Crashes,
    Metrics,
    CountedMs,
    Crashed,
    CreatedAt,
}

#[derive(DeriveIden)]
enum TargetUptime {
    Table,
    Counted,
    MeasuredUntil,
}

#[derive(DeriveIden)]
enum DsHealth {
    Table,
    MeasuredMs,
}

#[derive(DeriveIden)]
enum Target {
    Table,
    Id,
}

#[derive(DeriveIden)]
enum CrashReport {
    Table,
    TargetId,
    OccurredAt,
    CreatedAt,
}

#[derive(DeriveIden)]
enum RebootReport {
    Table,
    TargetId,
    OccurredAt,
    CreatedAt,
}

fn big(c: impl IntoIden) -> ColumnDef {
    ColumnDef::new(c).big_integer().not_null().to_owned()
}

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.create_table(
            Table::create()
                .table(Heartbeat::Table)
                .col(big(Heartbeat::Id).auto_increment().primary_key())
                .col(
                    ColumnDef::new(Heartbeat::Tenant)
                        .string()
                        .not_null()
                        .default("DEFAULT"),
                )
                .col(big(Heartbeat::TargetId))
                .col(ColumnDef::new(Heartbeat::ReportId).string().not_null())
                .col(ColumnDef::new(Heartbeat::DsId).big_integer().null())
                .col(ColumnDef::new(Heartbeat::BootId).string().not_null())
                .col(ColumnDef::new(Heartbeat::SoftwareVersion).string().null())
                .col(big(Heartbeat::OccurredAt))
                .col(big(Heartbeat::DurationMs))
                .col(ColumnDef::new(Heartbeat::UptimeMs).big_integer().null())
                .col(big(Heartbeat::Crashes))
                .col(ColumnDef::new(Heartbeat::Metrics).text().not_null())
                .col(big(Heartbeat::CountedMs))
                .col(ColumnDef::new(Heartbeat::Crashed).boolean().not_null())
                .col(big(Heartbeat::CreatedAt))
                .foreign_key(
                    ForeignKey::create()
                        .from(Heartbeat::Table, Heartbeat::TargetId)
                        .to(Target::Table, Target::Id),
                )
                .to_owned(),
        )
        .await?;
        for index in [
            Index::create()
                .name("heartbeat_tenant_target_report")
                .table(Heartbeat::Table)
                .col(Heartbeat::Tenant)
                .col(Heartbeat::TargetId)
                .col(Heartbeat::ReportId)
                .unique()
                .to_owned(),
            // The hourly limit and the per-target list, which look up by target alone.
            Index::create()
                .name("heartbeat_target_created")
                .table(Heartbeat::Table)
                .col(Heartbeat::TargetId)
                .col(Heartbeat::CreatedAt)
                .to_owned(),
            // The retention sweep.
            Index::create()
                .name("heartbeat_created")
                .table(Heartbeat::Table)
                .col(Heartbeat::CreatedAt)
                .to_owned(),
            // Deleting a set.
            Index::create()
                .name("heartbeat_ds")
                .table(Heartbeat::Table)
                .col(Heartbeat::DsId)
                .to_owned(),
            // The failures in an interval, by either time, looked up while holding
            // the target's row.
            Index::create()
                .name("crash_report_target_occurred")
                .table(CrashReport::Table)
                .col(CrashReport::TargetId)
                .col(CrashReport::OccurredAt)
                .to_owned(),
            Index::create()
                .name("crash_report_target_created")
                .table(CrashReport::Table)
                .col(CrashReport::TargetId)
                .col(CrashReport::CreatedAt)
                .to_owned(),
            Index::create()
                .name("reboot_report_target_occurred")
                .table(RebootReport::Table)
                .col(RebootReport::TargetId)
                .col(RebootReport::OccurredAt)
                .to_owned(),
            Index::create()
                .name("reboot_report_target_created")
                .table(RebootReport::Table)
                .col(RebootReport::TargetId)
                .col(RebootReport::CreatedAt)
                .to_owned(),
        ] {
            m.create_index(index).await?;
        }
        // One column per `ALTER TABLE`: SQLite can't add several at once.
        for col in [
            ColumnDef::new(TargetUptime::Counted)
                .text()
                .not_null()
                .default("[]")
                .to_owned(),
            big(TargetUptime::MeasuredUntil).default(0).to_owned(),
        ] {
            m.alter_table(
                Table::alter()
                    .table(TargetUptime::Table)
                    .add_column(col)
                    .to_owned(),
            )
            .await?;
        }
        // What the estimate counted before now isn't known in detail, so a
        // heartbeat can't count any of it.
        m.get_connection()
            .execute_unprepared(
                "UPDATE target_uptime SET counted = '[[0,' || CAST(last_contact AS TEXT) || ']]'",
            )
            .await?;
        m.alter_table(
            Table::alter()
                .table(DsHealth::Table)
                .add_column(big(DsHealth::MeasuredMs).default(0))
                .to_owned(),
        )
        .await
    }

    async fn down(&self, m: &SchemaManager) -> Result<(), DbErr> {
        for (name, table) in [
            (
                "reboot_report_target_created",
                RebootReport::Table.into_table_ref(),
            ),
            (
                "reboot_report_target_occurred",
                RebootReport::Table.into_table_ref(),
            ),
            (
                "crash_report_target_created",
                CrashReport::Table.into_table_ref(),
            ),
            (
                "crash_report_target_occurred",
                CrashReport::Table.into_table_ref(),
            ),
        ] {
            m.drop_index(Index::drop().name(name).table(table).to_owned())
                .await?;
        }
        m.alter_table(
            Table::alter()
                .table(DsHealth::Table)
                .drop_column(DsHealth::MeasuredMs)
                .to_owned(),
        )
        .await?;
        for col in [TargetUptime::MeasuredUntil, TargetUptime::Counted] {
            m.alter_table(
                Table::alter()
                    .table(TargetUptime::Table)
                    .drop_column(col)
                    .to_owned(),
            )
            .await?;
        }
        m.drop_table(Table::drop().table(Heartbeat::Table).to_owned())
            .await
    }
}
