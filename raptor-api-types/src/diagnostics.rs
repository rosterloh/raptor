//! Crash and reboot reports and heartbeats (`/rest/v1/targets/{id}/crashes`,
//! `/reboots` and `/heartbeats`),
//! crash groups and set health: raptor extensions with no hawkBit equivalent.

use crate::distribution_sets::DsRef;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

/// Answer to a device's `POST /{tenant}/diag/v1/{controllerId}/...`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct DiagnosticReportCreated {
    pub id: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct CrashReportRest {
    pub id: i64,
    pub program: String,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub signal: Option<i32>,
    pub boot_id: String,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub uptime_ms: Option<i64>,
    /// Crash time on the device's clock, epoch millis.
    pub time: i64,
    /// The version the device reported, whatever set is installed.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub software_version: Option<String>,
    /// The set the crash counts against: of the installed and the pending set,
    /// the one with that version, otherwise the installed one.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub distribution_set_id: Option<i64>,
    #[serde(default)]
    pub build_ids: Vec<String>,
    /// `coredump` (gzipped ELF core) or `stacktrace` (JSON); `coredump` when
    /// the report has both.
    pub attachment_type: String,
    pub attachment_size: i64,
    pub attachment_sha256: String,
    /// The stacktrace that came with a core. `None` when either came alone.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub stacktrace_size: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub stacktrace_sha256: Option<String>,
    /// `None` when the report came without a log.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub log_size: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub log_sha256: Option<String>,
    /// The target that crashed.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub controller_id: Option<String>,
    /// `None` until the report has been grouped.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub crash_group_id: Option<i64>,
    /// When raptor received the report, epoch millis.
    pub created_at: i64,
    #[serde(rename = "_links", default)]
    pub links: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct RebootReportRest {
    pub id: i64,
    pub reason: String,
    /// The reason is a fault: a watchdog, a kernel panic and the like.
    #[serde(default)]
    pub abnormal: bool,
    pub boot_id: String,
    /// Reboot time on the device's clock, epoch millis.
    pub time: i64,
    /// The version the device reported.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub software_version: Option<String>,
    /// When raptor received the report, epoch millis.
    pub created_at: i64,
}

/// A device's account of an interval it was up.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct HeartbeatRest {
    pub id: i64,
    pub boot_id: String,
    /// End of the interval on the device's clock, epoch millis.
    pub time: i64,
    /// How long the device was up in the interval.
    pub duration_ms: i64,
    /// Time since boot at `time`.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub uptime_ms: Option<i64>,
    /// The version the device reported.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub software_version: Option<String>,
    /// The set the interval counts for.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub distribution_set_id: Option<i64>,
    /// Crashes the device saw in the interval, reported or not.
    pub crashes: i64,
    #[serde(default)]
    pub metrics: BTreeMap<String, f64>,
    /// When raptor received the heartbeat, epoch millis.
    pub created_at: i64,
}

/// Crashes with the same signature (`/rest/v1/crashgroups`). The totals include
/// reports retention has since deleted.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct CrashGroupRest {
    pub id: i64,
    /// Such as `app: SIGSEGV in libfoo.so+0x1234`.
    pub title: String,
    /// File name of the program that crashed.
    pub program: String,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub signal: Option<i32>,
    pub count: i64,
    pub affected_targets: i64,
    /// First and last report, by raptor's clock, epoch millis.
    pub first_seen: i64,
    pub last_seen: i64,
    /// Sets it counts against, without deleted ones.
    #[serde(default)]
    pub distribution_sets: Vec<DsRef>,
    #[serde(rename = "_links", default)]
    pub links: Value,
}

/// `GET /rest/v1/distributionsets/{id}/health`. Hours are measured by heartbeats
/// where devices send them, otherwise estimated from when they contact raptor.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct DsHealthRest {
    pub crash_count: i64,
    /// Reboots the device blamed on a fault, such as a watchdog.
    pub abnormal_reboots: i64,
    /// Targets with a crash or an abnormal reboot on this set.
    pub affected_targets: i64,
    /// `measured_hours` and `estimated_hours` together.
    pub operational_hours: f64,
    #[serde(default)]
    pub measured_hours: f64,
    #[serde(default)]
    pub estimated_hours: f64,
    pub crash_free_hours: f64,
    /// `None` until some uptime is recorded.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub crash_free_percent: Option<f64>,
    /// Start of the earliest time counted for this set, epoch millis.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub since: Option<i64>,
}

/// `GET /rest/v1/targets/{id}/health`: [`DsHealthRest`] for one target on the
/// set it has installed, all zero without one, and its latest reports on any set.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct TargetHealthRest {
    pub crash_count: i64,
    pub abnormal_reboots: i64,
    pub operational_hours: f64,
    pub measured_hours: f64,
    pub estimated_hours: f64,
    pub crash_free_hours: f64,
    /// `None` until some uptime is recorded.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub crash_free_percent: Option<f64>,
    /// Start of the earliest time counted on this set, epoch millis.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub since: Option<i64>,
    /// The last to arrive, by raptor's clock. Retention deletes reports, so
    /// this and `last_crash_at` can be missing when the counts are not zero.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub last_reboot: Option<RebootReportRest>,
    /// When raptor received the latest crash report, epoch millis.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub last_crash_at: Option<i64>,
}
