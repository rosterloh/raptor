//! Action status code catalogue (`/rest/v1/action-status-codes`): names and
//! severities for the numeric codes devices report on feedback (hawkBit
//! `MgmtActionStatusCode*`).

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// hawkBit `MgmtActionStatusCodeSeverity`, lowest first.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord, Default)]
#[serde(rename_all = "UPPERCASE")]
pub enum ActionStatusCodeSeverity {
    Trace,
    Debug,
    #[default]
    Info,
    Warn,
    Error,
}

impl ActionStatusCodeSeverity {
    /// Every level, lowest first: index `i` is the level stored as `i`.
    pub const ALL: [Self; 5] = [
        Self::Trace,
        Self::Debug,
        Self::Info,
        Self::Warn,
        Self::Error,
    ];

    /// The wire name, e.g. `"WARN"`.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Trace => "TRACE",
            Self::Debug => "DEBUG",
            Self::Info => "INFO",
            Self::Warn => "WARN",
            Self::Error => "ERROR",
        }
    }
}

/// A catalogue entry (hawkBit `MgmtActionStatusCode`). hawkBit omits null
/// fields here, so `description` is left out when unset.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ActionStatusCodeRest {
    pub id: i64,
    pub code: i32,
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub description: Option<String>,
    pub severity: ActionStatusCodeSeverity,
    pub created_at: i64,
    pub last_modified_at: i64,
    #[serde(rename = "_links", default)]
    pub links: Value,
}

/// Body of `POST /rest/v1/action-status-codes` (hawkBit
/// `MgmtActionStatusCodeRequestBodyPost`). `severity` defaults to `INFO`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ActionStatusCodeCreate {
    pub code: i32,
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub description: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub severity: Option<ActionStatusCodeSeverity>,
}

/// Body of `PUT /rest/v1/action-status-codes/{id}` (hawkBit
/// `MgmtActionStatusCodeRequestBodyPut`). Omitted fields are left unchanged;
/// the code itself cannot change.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct ActionStatusCodeUpdate {
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub description: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub severity: Option<ActionStatusCodeSeverity>,
}

/// One element of `GET /rest/v1/action-status-codes/undocumented` (hawkBit
/// `MgmtUndocumentedActionStatusCode`): a code reported on an action status
/// with no catalogue entry.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct UndocumentedActionStatusCode {
    pub code: i32,
}
