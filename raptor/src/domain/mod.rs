//! Business rules shared between the mgmt and DDI handlers: deployment
//! assignment/feedback state machine, maintenance-window evaluation, rollout
//! scheduling/evaluation, auto-assignment, quota enforcement,
//! distribution-set invalidation, automatic action cleanup, release
//! retention, the running-version cross-check, MCUboot image inspection,
//! and device diagnostics.
//! Kept free of axum types so handlers stay thin wrappers over these functions.

pub mod artifact;
pub mod auto_assignment;
pub mod cleanup;
pub mod crash_group;
pub mod deployment;
pub mod diagnostics;
pub mod distribution_set;
pub mod health;
pub mod heartbeat;
pub mod maintenance;
pub mod mcuboot;
pub mod quota;
pub mod retention;
pub mod rollout;
pub mod version_check;
