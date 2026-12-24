//! Crash and reboot reports (`/rest/v1/targets/{id}/crashes` and `/reboots`),
//! a raptor extension with no hawkBit equivalent.

use serde::{Deserialize, Serialize};
use serde_json::Value;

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
    /// The target's installed set when the report arrived.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub distribution_set_id: Option<i64>,
    #[serde(default)]
    pub build_ids: Vec<String>,
    /// `coredump` (gzipped ELF core) or `stacktrace` (JSON).
    pub attachment_type: String,
    pub attachment_size: i64,
    pub attachment_sha256: String,
    /// `None` when the report came without a log.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub log_size: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub log_sha256: Option<String>,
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
    pub boot_id: String,
    /// Reboot time on the device's clock, epoch millis.
    pub time: i64,
    /// When raptor received the report, epoch millis.
    pub created_at: i64,
}
