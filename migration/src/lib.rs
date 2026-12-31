//! `Migrator`: the ordered list of schema migrations, applied by `raptor`'s
//! `main` on startup via `Migrator::up`. Each `mNNN...` submodule is one
//! migration; add new ones here in chronological order.

pub use sea_orm_migration::prelude::*;

mod m20260704_000001_initial;
mod m20260712_000001_rollout;
mod m20260720_000001_target_filter;
mod m20260721_000001_confirmation;
mod m20260722_000001_ds_invalidate;
mod m20260723_000001_metadata;
mod m20260723_000001_types_crud;
mod m20260726_000001_tags;
mod m20260727_000001_request_attributes;
mod m20260727_000002_action_type;
mod m20260727_000003_rollout_action_type;
mod m20260809_000001_action_deployment_fetch_count;
mod m20260823_000001_action_maintenance_window;
mod m20260823_000002_target_group;
mod m20260826_000001_tenant;
mod m20260831_000001_rollout_approval;
mod m20260907_000001_rollout_group_purged_counts;
mod m20260917_000001_dynamic_rollouts;
mod m20261112_000001_users;
mod m20261116_000001_action_status_code_external_ref;
mod m20261214_000001_action_status_code;
mod m20261215_000001_auto_assignment;
mod m20261219_000001_diagnostics;
mod m20261224_000001_crash_groups;
mod m20261226_000001_sm_type_key;
mod m20261227_000001_report_id;
mod m20261228_000001_crash_stacktrace;
mod m20261230_000001_heartbeat;

pub struct Migrator;

#[async_trait::async_trait]
impl MigratorTrait for Migrator {
    fn migrations() -> Vec<Box<dyn MigrationTrait>> {
        vec![
            Box::new(m20260704_000001_initial::Migration),
            Box::new(m20260712_000001_rollout::Migration),
            Box::new(m20260720_000001_target_filter::Migration),
            Box::new(m20260721_000001_confirmation::Migration),
            Box::new(m20260722_000001_ds_invalidate::Migration),
            Box::new(m20260723_000001_metadata::Migration),
            Box::new(m20260723_000001_types_crud::Migration),
            Box::new(m20260726_000001_tags::Migration),
            Box::new(m20260727_000001_request_attributes::Migration),
            Box::new(m20260727_000002_action_type::Migration),
            Box::new(m20260727_000003_rollout_action_type::Migration),
            Box::new(m20260809_000001_action_deployment_fetch_count::Migration),
            Box::new(m20260823_000001_action_maintenance_window::Migration),
            Box::new(m20260823_000002_target_group::Migration),
            Box::new(m20260826_000001_tenant::Migration),
            Box::new(m20260831_000001_rollout_approval::Migration),
            Box::new(m20260907_000001_rollout_group_purged_counts::Migration),
            Box::new(m20260917_000001_dynamic_rollouts::Migration),
            Box::new(m20261112_000001_users::Migration),
            Box::new(m20261116_000001_action_status_code_external_ref::Migration),
            Box::new(m20261214_000001_action_status_code::Migration),
            Box::new(m20261215_000001_auto_assignment::Migration),
            Box::new(m20261219_000001_diagnostics::Migration),
            Box::new(m20261224_000001_crash_groups::Migration),
            Box::new(m20261226_000001_sm_type_key::Migration),
            Box::new(m20261227_000001_report_id::Migration),
            Box::new(m20261228_000001_crash_stacktrace::Migration),
            Box::new(m20261230_000001_heartbeat::Migration),
        ]
    }
}
