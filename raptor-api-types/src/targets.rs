//! Target resource: the `MgmtTarget` DTO, its poll status and auto-confirm
//! state, create/update request bodies, and target-type CRUD bodies.

use crate::distribution_sets::DsRef;
use crate::tags::TagRef;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Controller polling cadence info embedded in [`TargetRest`] (hawkBit
/// `MgmtPollStatus`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PollStatus {
    pub last_request_at: i64,
    pub next_expected_request_at: i64,
    pub overdue: bool,
}

/// A managed device (hawkBit `MgmtTarget`), keyed by `controllerId`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct TargetRest {
    pub controller_id: String,
    pub name: String,
    pub description: Option<String>,
    pub update_status: String,
    /// Omitted for callers without hawkBit's `READ_TARGET_SECURITY_TOKEN`.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub security_token: Option<String>,
    pub created_at: i64,
    pub last_modified_at: i64,
    pub address: Option<String>,
    pub ip_address: Option<String>,
    pub last_controller_request_at: Option<i64>,
    pub poll_status: Option<PollStatus>,
    /// Assigned target type id, if any (hawkBit `targetType`).
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub target_type: Option<i64>,
    /// hawkBit `group`: the target's organisational placement, `/`-separated for
    /// hierarchy (`plant-a/line-3`). Omitted when unset, so a target with no
    /// group serialises exactly as it did before this field existed.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub group: Option<String>,
    /// Whether the DDI base poll is currently asking this device to (re-)send
    /// its attributes (hawkBit `requestAttributes`).
    #[serde(default)]
    pub request_attributes: bool,
    /// The set the device reports as installed. raptor extension, additive: in
    /// hawkBit this is only the `installedDS` sub-resource, so a list view could
    /// otherwise only get it one request per row.
    ///
    /// Populated by the list and single-target endpoints; omitted elsewhere,
    /// which is why it is optional rather than always present.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub installed_ds: Option<DsRef>,
    /// The set the device has been told to install. Differs from
    /// [`Self::installed_ds`] exactly while an update is in flight or has failed,
    /// which is what makes the pair worth showing together.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub assigned_ds: Option<DsRef>,
    /// Tags carried by this target. Also a raptor extension — the reverse lookup
    /// in hawkBit is per tag, not per target.
    #[serde(skip_serializing_if = "Vec::is_empty", default)]
    pub tags: Vec<TagRef>,
    /// Set when the device's `[ddi] version_attribute` disagrees with the
    /// installed set's version, e.g. after an A/B fallback. raptor extension,
    /// filled like [`Self::installed_ds`] and omitted when there is no mismatch.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub version_mismatch: Option<VersionMismatch>,
    #[serde(rename = "_links", default)]
    pub links: Value,
}

/// The running version a device reports against the one raptor recorded as
/// installed (see [`TargetRest::version_mismatch`]).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct VersionMismatch {
    /// The value of the device's version attribute.
    pub reported: String,
    /// The `version` of the target's installed distribution set.
    pub expected: String,
}

/// Body of `POST /rest/v1/targets` (hawkBit `MgmtTargetRequestBody`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct TargetCreate {
    pub controller_id: String,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub description: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub security_token: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub target_type: Option<i64>,
    /// hawkBit `group` (`MgmtTargetRequestBody.group`).
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub group: Option<String>,
}

/// Body of `PUT /rest/v1/targets/{id}`. Omitted fields are left unchanged.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct TargetUpdate {
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub description: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub security_token: Option<String>,
    /// Set to `true` to make the next DDI base poll re-advertise `configData`,
    /// asking the device to re-send its attributes (hawkBit
    /// `MgmtTargetRequestBody.requestAttributes`).
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub request_attributes: Option<bool>,
    /// Move the target into a group. Omitting it leaves the current group
    /// alone; as with `description`, there is no way to clear one back to unset
    /// through this body.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub group: Option<String>,
}

/// Body of `POST /rest/v1/targettypes` (hawkBit
/// `MgmtTargetTypeRequestBodyPost`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct TargetTypeCreate {
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub description: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub colour: Option<String>,
    #[serde(default)]
    pub compatibledistributionsettypes: Vec<crate::common::TypeRef>,
}

/// Body of `PUT /rest/v1/targettypes/{id}`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(rename_all = "camelCase")]
pub struct TargetTypeUpdate {
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub description: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub colour: Option<String>,
}

/// A target type (hawkBit `MgmtTargetType`): the type catalogue entry a
/// [`TargetRest`] references via its `targetType` id, carrying the
/// compatible-distribution-set-type list as `_links`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct TargetTypeRest {
    pub id: i64,
    pub name: String,
    pub description: Option<String>,
    pub colour: Option<String>,
    pub deleted: bool,
    #[serde(rename = "_links", default)]
    pub links: Value,
}

/// Auto-confirm state for a target (hawkBit `GET /rest/v1/targets/{cid}/autoConfirm`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct AutoConfirmState {
    pub active: bool,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub activated_at: Option<i64>,
}
