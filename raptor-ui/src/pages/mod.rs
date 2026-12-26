//! Route-level page components, one module per route in `main`'s `Route`
//! enum; re-exported here so `main` can import them flatly.

mod actions;
mod crash_groups;
mod dashboard;
mod distributions;
mod ds_detail;
mod login;
mod module_detail;
mod modules;
mod not_found;
mod rollout_detail;
mod rollouts;
mod shell;
mod tags;
mod target_detail;
mod target_filters;
mod targets;
mod types;
mod users;

pub use actions::Actions;
pub use crash_groups::{CrashGroupDetail, CrashGroups};
pub use dashboard::Dashboard;
pub use distributions::Distributions;
pub use ds_detail::DsDetail;
pub use login::Login;
pub use module_detail::{ModuleDetail, SigningKey};
pub use modules::Modules;
pub use not_found::NotFound;
pub use rollout_detail::RolloutDetail;
pub use rollouts::Rollouts;
pub use shell::Shell;
pub use tags::{EntityTags, TagFilter, TagKind, Tags};
pub use target_detail::TargetDetail;
pub use target_filters::TargetFilters;
pub use targets::Targets;
pub use types::Types;
pub use users::Users;
