//! Shared Management API DTOs for raptor, a hawkBit-compatible OTA update
//! server. Types are organized into resource-oriented submodules but all
//! re-exported at the crate root, so `raptor_api_types::Foo` keeps working
//! regardless of which module `Foo` lives in.
//!
//! Compiles to wasm32: serde/serde_json only, no other dependencies.

mod action_status_codes;
mod actions;
mod auto_assignments;
mod common;
mod diagnostics;
mod distribution_sets;
mod events;
mod metadata;
mod rollouts;
mod software_modules;
mod tags;
mod target_filters;
mod targets;
mod users;

pub use action_status_codes::*;
pub use actions::*;
pub use auto_assignments::*;
pub use common::*;
pub use diagnostics::*;
pub use distribution_sets::*;
pub use events::*;
pub use metadata::*;
pub use rollouts::*;
pub use software_modules::*;
pub use tags::*;
pub use target_filters::*;
pub use targets::*;
pub use users::*;

#[cfg(test)]
mod tests;
