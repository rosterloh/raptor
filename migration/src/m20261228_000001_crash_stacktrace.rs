//! The stacktrace of a crash report that also has a core (issue #267). One
//! column per `ALTER TABLE`: SQLite can't add several at once.

use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[derive(DeriveIden)]
enum CrashReport {
    Table,
    StacktraceSha256,
    StacktraceSize,
}

const INDEX: &str = "crash_report_stacktrace_sha256";

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, m: &SchemaManager) -> Result<(), DbErr> {
        for col in [
            ColumnDef::new(CrashReport::StacktraceSha256)
                .string()
                .null()
                .to_owned(),
            ColumnDef::new(CrashReport::StacktraceSize)
                .big_integer()
                .not_null()
                .default(0)
                .to_owned(),
        ] {
            m.alter_table(
                Table::alter()
                    .table(CrashReport::Table)
                    .add_column(col)
                    .to_owned(),
            )
            .await?;
        }
        // Blob reference checks.
        m.create_index(
            Index::create()
                .name(INDEX)
                .table(CrashReport::Table)
                .col(CrashReport::StacktraceSha256)
                .to_owned(),
        )
        .await
    }

    async fn down(&self, m: &SchemaManager) -> Result<(), DbErr> {
        m.drop_index(
            Index::drop()
                .name(INDEX)
                .table(CrashReport::Table)
                .to_owned(),
        )
        .await?;
        for col in [CrashReport::StacktraceSize, CrashReport::StacktraceSha256] {
            m.alter_table(
                Table::alter()
                    .table(CrashReport::Table)
                    .drop_column(col)
                    .to_owned(),
            )
            .await?;
        }
        Ok(())
    }
}
