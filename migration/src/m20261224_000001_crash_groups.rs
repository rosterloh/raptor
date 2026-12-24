//! Crash groups and per-set health (issue #192). `crash_group` totals are
//! recomputed from `crash_group_target`, so they outlive the reports. No
//! `ds_id` has a foreign key, as in `crash_report`; `0` stands for "no set" in
//! `crash_group_target` because a NULL would defeat its unique index.

use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[derive(DeriveIden)]
enum CrashGroup {
    Table,
    Id,
    Tenant,
    Signature,
    Title,
    Program,
    Signal,
    Count,
    AffectedTargets,
    FirstSeen,
    LastSeen,
}

#[derive(DeriveIden)]
enum CrashGroupTarget {
    Table,
    Id,
    Tenant,
    GroupId,
    TargetId,
    DsId,
    Count,
    FirstSeen,
    LastSeen,
}

#[derive(DeriveIden)]
enum TargetUptime {
    Table,
    Id,
    Tenant,
    TargetId,
    DsId,
    LastContact,
    MaxGapMs,
    Hour,
    HourMs,
    HourCrashed,
    Version,
}

#[derive(DeriveIden)]
enum DsHealth {
    Table,
    Id,
    Tenant,
    DsId,
    TargetId,
    UptimeMs,
    CrashedMs,
    Crashes,
    AbnormalReboots,
    Since,
}

#[derive(DeriveIden)]
enum CrashReport {
    Table,
    GroupId,
}

#[derive(DeriveIden)]
enum Target {
    Table,
    Id,
}

const REPORT_GROUP_INDEX: &str = "crash_report_group";

fn id(c: impl IntoIden) -> ColumnDef {
    big(c).auto_increment().primary_key().to_owned()
}

fn tenant(c: impl IntoIden) -> ColumnDef {
    ColumnDef::new(c)
        .string()
        .not_null()
        .default("DEFAULT")
        .to_owned()
}

fn big(c: impl IntoIden) -> ColumnDef {
    ColumnDef::new(c).big_integer().not_null().to_owned()
}

fn text(c: impl IntoIden) -> ColumnDef {
    ColumnDef::new(c).string().not_null().to_owned()
}

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.create_table(
            Table::create()
                .table(CrashGroup::Table)
                .col(id(CrashGroup::Id))
                .col(tenant(CrashGroup::Tenant))
                .col(text(CrashGroup::Signature))
                .col(text(CrashGroup::Title))
                .col(text(CrashGroup::Program))
                .col(ColumnDef::new(CrashGroup::Signal).integer().null())
                .col(big(CrashGroup::Count))
                .col(big(CrashGroup::AffectedTargets))
                .col(big(CrashGroup::FirstSeen))
                .col(big(CrashGroup::LastSeen))
                .to_owned(),
        )
        .await?;
        m.create_table(
            Table::create()
                .table(CrashGroupTarget::Table)
                .col(id(CrashGroupTarget::Id))
                .col(tenant(CrashGroupTarget::Tenant))
                .col(big(CrashGroupTarget::GroupId))
                .col(big(CrashGroupTarget::TargetId))
                .col(big(CrashGroupTarget::DsId))
                .col(big(CrashGroupTarget::Count))
                .col(big(CrashGroupTarget::FirstSeen))
                .col(big(CrashGroupTarget::LastSeen))
                .foreign_key(
                    ForeignKey::create()
                        .from(CrashGroupTarget::Table, CrashGroupTarget::GroupId)
                        .to(CrashGroup::Table, CrashGroup::Id),
                )
                .foreign_key(
                    ForeignKey::create()
                        .from(CrashGroupTarget::Table, CrashGroupTarget::TargetId)
                        .to(Target::Table, Target::Id),
                )
                .to_owned(),
        )
        .await?;
        m.create_table(
            Table::create()
                .table(TargetUptime::Table)
                .col(id(TargetUptime::Id))
                .col(tenant(TargetUptime::Tenant))
                .col(big(TargetUptime::TargetId))
                .col(ColumnDef::new(TargetUptime::DsId).big_integer().null())
                .col(big(TargetUptime::LastContact))
                .col(big(TargetUptime::MaxGapMs))
                .col(big(TargetUptime::Hour))
                .col(big(TargetUptime::HourMs))
                .col(
                    ColumnDef::new(TargetUptime::HourCrashed)
                        .boolean()
                        .not_null(),
                )
                .col(big(TargetUptime::Version))
                .foreign_key(
                    ForeignKey::create()
                        .from(TargetUptime::Table, TargetUptime::TargetId)
                        .to(Target::Table, Target::Id),
                )
                .to_owned(),
        )
        .await?;
        m.create_table(
            Table::create()
                .table(DsHealth::Table)
                .col(id(DsHealth::Id))
                .col(tenant(DsHealth::Tenant))
                .col(big(DsHealth::DsId))
                .col(big(DsHealth::TargetId))
                .col(big(DsHealth::UptimeMs))
                .col(big(DsHealth::CrashedMs))
                .col(big(DsHealth::Crashes))
                .col(big(DsHealth::AbnormalReboots))
                .col(big(DsHealth::Since))
                .foreign_key(
                    ForeignKey::create()
                        .from(DsHealth::Table, DsHealth::TargetId)
                        .to(Target::Table, Target::Id),
                )
                .to_owned(),
        )
        .await?;
        m.alter_table(
            Table::alter()
                .table(CrashReport::Table)
                .add_column(ColumnDef::new(CrashReport::GroupId).big_integer().null())
                .to_owned(),
        )
        .await?;
        for index in [
            Index::create()
                .name("crash_group_tenant_signature")
                .table(CrashGroup::Table)
                .col(CrashGroup::Tenant)
                .col(CrashGroup::Signature)
                .unique()
                .to_owned(),
            Index::create()
                .name("crash_group_tenant_last_seen")
                .table(CrashGroup::Table)
                .col(CrashGroup::Tenant)
                .col(CrashGroup::LastSeen)
                .to_owned(),
            Index::create()
                .name("crash_group_target_tenant_group_target_ds")
                .table(CrashGroupTarget::Table)
                .col(CrashGroupTarget::Tenant)
                .col(CrashGroupTarget::GroupId)
                .col(CrashGroupTarget::TargetId)
                .col(CrashGroupTarget::DsId)
                .unique()
                .to_owned(),
            Index::create()
                .name("crash_group_target_group")
                .table(CrashGroupTarget::Table)
                .col(CrashGroupTarget::GroupId)
                .to_owned(),
            Index::create()
                .name("crash_group_target_target")
                .table(CrashGroupTarget::Table)
                .col(CrashGroupTarget::TargetId)
                .to_owned(),
            Index::create()
                .name("crash_group_target_ds")
                .table(CrashGroupTarget::Table)
                .col(CrashGroupTarget::DsId)
                .to_owned(),
            Index::create()
                .name("target_uptime_tenant_target")
                .table(TargetUptime::Table)
                .col(TargetUptime::Tenant)
                .col(TargetUptime::TargetId)
                .unique()
                .to_owned(),
            // Every poll looks its row up by target alone.
            Index::create()
                .name("target_uptime_target")
                .table(TargetUptime::Table)
                .col(TargetUptime::TargetId)
                .to_owned(),
            Index::create()
                .name("ds_health_tenant_ds_target")
                .table(DsHealth::Table)
                .col(DsHealth::Tenant)
                .col(DsHealth::DsId)
                .col(DsHealth::TargetId)
                .unique()
                .to_owned(),
            Index::create()
                .name("ds_health_ds")
                .table(DsHealth::Table)
                .col(DsHealth::DsId)
                .to_owned(),
            Index::create()
                .name("ds_health_target")
                .table(DsHealth::Table)
                .col(DsHealth::TargetId)
                .to_owned(),
            Index::create()
                .name(REPORT_GROUP_INDEX)
                .table(CrashReport::Table)
                .col(CrashReport::GroupId)
                .to_owned(),
        ] {
            m.create_index(index).await?;
        }
        Ok(())
    }

    async fn down(&self, m: &SchemaManager) -> Result<(), DbErr> {
        // SQLite refuses to drop an indexed column.
        m.drop_index(
            Index::drop()
                .name(REPORT_GROUP_INDEX)
                .table(CrashReport::Table)
                .to_owned(),
        )
        .await?;
        m.alter_table(
            Table::alter()
                .table(CrashReport::Table)
                .drop_column(CrashReport::GroupId)
                .to_owned(),
        )
        .await?;
        m.drop_table(Table::drop().table(DsHealth::Table).to_owned())
            .await?;
        m.drop_table(Table::drop().table(TargetUptime::Table).to_owned())
            .await?;
        m.drop_table(Table::drop().table(CrashGroupTarget::Table).to_owned())
            .await?;
        m.drop_table(Table::drop().table(CrashGroup::Table).to_owned())
            .await
    }
}
