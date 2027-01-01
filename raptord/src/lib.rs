//! The parts of `raptord`, raptor's device agent. Collectors write reports to
//! the [`spool`]; one [`uploader`] sends them.

pub mod config;
pub mod coredump;
pub mod heartbeat;
pub mod reboot;
pub mod spool;
pub mod status;
pub mod uploader;
