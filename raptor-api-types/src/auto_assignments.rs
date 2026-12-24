//! Auto-assignment resource (hawkBit 1.2.0 `MgmtAutoAssignment*`): a target
//! query and distribution set, assigned to every matching target, with an
//! approval gate and a start/pause/resume lifecycle.

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Body of `POST /rest/v1/autoassignments`
/// (`MgmtAutoAssignmentRestRequestBodyPost`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct AutoAssignmentCreate {
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub description: Option<String>,
    pub target_filter_query: String,
    pub distribution_set_id: i64,
    /// Epoch millis before which the auto-assignment does not run.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub start_at: Option<i64>,
    /// `forced` (default), `soft` or `downloadonly`.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub action_type: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub weight: Option<i32>,
    /// Defaults to whether the confirmation flow is enabled.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub confirmation_required: Option<bool>,
}

/// Body of `PUT /rest/v1/autoassignments/{id}`: only the name and description
/// can change. Omitted fields are left unchanged.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct AutoAssignmentUpdate {
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub description: Option<String>,
}

/// An auto-assignment (`MgmtAutoAssignmentResponseBody`). `status` is one of
/// `waiting_for_approval`, `approval_denied`, `ready`, `paused`, `running`.
/// Unlike rollouts, hawkBit spells the decider `approvalDecidedBy` here.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct AutoAssignmentRest {
    pub id: i64,
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub description: Option<String>,
    pub target_filter_query: String,
    pub distribution_set_id: i64,
    pub status: String,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub start_at: Option<i64>,
    pub action_type: String,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub weight: Option<i32>,
    #[serde(default)]
    pub confirmation_required: bool,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub approval_decided_by: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub approval_remark: Option<String>,
    pub created_at: i64,
    pub last_modified_at: i64,
    #[serde(rename = "_links", default)]
    pub links: Value,
}
