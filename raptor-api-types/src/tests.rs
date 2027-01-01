use crate::*;
use serde_json::json;

// Round-trip through serde and compare Values: proves both key names
// (Deserialize) and output shape (Serialize) match the server's JSON.
fn round_trip<T: serde::Serialize + serde::de::DeserializeOwned>(v: serde_json::Value) {
    let t: T = serde_json::from_value(v.clone()).unwrap();
    assert_eq!(serde_json::to_value(&t).unwrap(), v);
}

#[test]
fn target_shape() {
    round_trip::<TargetRest>(json!({
        "controllerId": "d1", "name": "device one", "description": null,
        "updateStatus": "in_sync", "securityToken": "abc123",
        "createdAt": 1, "lastModifiedAt": 2, "address": null, "ipAddress": null,
        "lastControllerRequestAt": 3,
        "pollStatus": {"lastRequestAt": 3, "nextExpectedRequestAt": 4, "overdue": false},
        "requestAttributes": false,
        "_links": {"self": {"href": "http://x/rest/v1/targets/d1"}}
    }));
}

#[test]
fn target_group_round_trips_on_every_body() {
    // hawkBit spells it `group` on both the representation and the
    // create/update body (MgmtTarget.group, MgmtTargetRequestBody.group,
    // example "Asia"). The column behind it is `group_name`, so this pins that
    // the rename never leaks onto the wire.
    round_trip::<TargetRest>(json!({
        "controllerId": "d1", "name": "device one", "description": null,
        "updateStatus": "in_sync", "securityToken": "abc123",
        "createdAt": 1, "lastModifiedAt": 2, "address": null, "ipAddress": null,
        "lastControllerRequestAt": null, "pollStatus": null,
        "group": "plant-a/line-3",
        "requestAttributes": false,
        "_links": {"self": {"href": "http://x/rest/v1/targets/d1"}}
    }));
    round_trip::<TargetCreate>(json!({"controllerId": "d1", "group": "Asia"}));
    round_trip::<TargetUpdate>(json!({"group": "Asia"}));

    // Unset stays absent rather than serialising as null, so a target with no
    // group is byte-identical to one from before the field existed.
    let t: TargetRest = serde_json::from_value(json!({
        "controllerId": "d1", "name": "d", "description": null,
        "updateStatus": "unknown", "securityToken": "t",
        "createdAt": 1, "lastModifiedAt": 1, "address": null, "ipAddress": null,
        "lastControllerRequestAt": null, "pollStatus": null,
        "requestAttributes": false, "_links": {}
    }))
    .unwrap();
    assert_eq!(t.group, None);
    let encoded = serde_json::to_value(&t).unwrap();
    assert!(
        encoded.get("group").is_none(),
        "unset group must be omitted, got {encoded}"
    );

    // Omitted on a PUT means "leave the group alone", not "clear it".
    let u: TargetUpdate = serde_json::from_value(json!({"name": "d1"})).unwrap();
    assert_eq!(u.group, None);
}

#[test]
fn target_update_carries_request_attributes() {
    round_trip::<TargetUpdate>(json!({"requestAttributes": true}));
    // omitted stays omitted, so a PUT that doesn't mention it leaves it alone
    let u: TargetUpdate = serde_json::from_value(json!({"name": "d1"})).unwrap();
    assert_eq!(u.request_attributes, None);
}

#[test]
fn software_module_shape() {
    round_trip::<SmRest>(json!({
        "id": 1, "name": "fw", "version": "1.0", "type": "os",
        "vendor": null, "description": null, "createdAt": 1, "lastModifiedAt": 2,
        "_links": {"self": {"href": "http://x/rest/v1/softwaremodules/1"}}
    }));
}

#[test]
fn distribution_set_shape() {
    round_trip::<DsRest>(json!({
        "id": 1, "name": "stable", "version": "1.0", "type": "os",
        "description": null, "requiredMigrationStep": false, "complete": true,
        "deleted": false, "valid": true, "createdAt": 1, "lastModifiedAt": 2,
        "modules": [{
            "id": 1, "name": "fw", "version": "1.0", "type": "os",
            "vendor": null, "description": null, "createdAt": 1, "lastModifiedAt": 2,
            "_links": {"self": {"href": "http://x/rest/v1/softwaremodules/1"}}
        }],
        "_links": {"self": {"href": "http://x/rest/v1/distributionsets/1"}}
    }));
}

#[test]
fn artifact_shape() {
    round_trip::<ArtifactRest>(json!({
        "id": 1, "providedFilename": "fw.bin", "size": 11,
        "hashes": {"sha1": "a", "md5": "b", "sha256": "c"},
        "_links": {"self": {"href": "http://x"}, "download": {"href": "http://x/download"}}
    }));
}

#[test]
fn action_shape() {
    round_trip::<ActionRest>(json!({
        "id": 1, "type": "update", "status": "pending", "detailStatus": "running",
        "forceType": "timeforced", "forceTime": 1_700_000_000_000_i64,
        "createdAt": 1, "lastModifiedAt": 2,
        "target": "d1", "deploymentFetchCount": 3,
        "_links": {"self": {"href": "http://x/rest/v1/actions/1"}}
    }));
}

#[test]
fn action_target_field_omitted_when_none() {
    let a = ActionRest {
        id: 1,
        action_type: "update".into(),
        status: "pending".into(),
        detail_status: "running".into(),
        force_type: "forced".into(),
        force_time: None,
        created_at: 1,
        last_modified_at: 2,
        target: None,
        deployment_fetch_count: 0,
        maintenance_window: None,
        last_status_code: None,
        external_ref: None,
        links: serde_json::Value::Null,
    };
    let v = serde_json::to_value(&a).unwrap();
    assert!(v.get("target").is_none());
    // An assignment without a window must not grow the field at all.
    assert!(v.get("maintenanceWindow").is_none());
    assert!(v.get("lastStatusCode").is_none());
    assert!(v.get("externalRef").is_none());
}

#[test]
fn action_status_code_and_external_ref_shape() {
    round_trip::<ActionRest>(json!({
        "id": 1, "type": "update", "status": "finished", "detailStatus": "error",
        "forceType": "forced", "createdAt": 1, "lastModifiedAt": 2,
        "deploymentFetchCount": 0, "lastStatusCode": 1234, "externalRef": "job-42",
        "_links": {"self": {"href": "http://x/rest/v1/actions/1"}}
    }));
    round_trip::<ActionStatusRest>(json!({
        "id": 7, "type": "closed", "messages": [], "reportedAt": 1, "code": 1234
    }));
    round_trip::<DsAssignment>(json!({"id": 4, "externalRef": "job-42"}));
}

#[test]
fn action_with_maintenance_window_shape() {
    round_trip::<ActionRest>(json!({
        "id": 1, "type": "update", "status": "pending", "detailStatus": "running",
        "forceType": "forced",
        "createdAt": 1, "lastModifiedAt": 2, "deploymentFetchCount": 0,
        "maintenanceWindow": {
            "schedule": "0 0 2 * * ?", "duration": "02:00:00", "timezone": "+02:00",
            "nextStartAt": 1_700_000_000_000_i64
        },
        "_links": {"self": {"href": "http://x/rest/v1/actions/1"}}
    }));
}

#[test]
fn maintenance_window_request_shape() {
    round_trip::<MaintenanceWindowRequest>(json!({
        "schedule": "0 15 10 * * ? 2018", "duration": "02:00:00", "timezone": "+02:00"
    }));
}

#[test]
fn ds_assignment_carries_an_optional_maintenance_window() {
    round_trip::<DsAssignment>(json!({
        "id": 4, "type": "downloadonly", "forcetime": 1_700_000_000_000_i64,
        "maintenanceWindow": {
            "schedule": "0 0 2 * * ?", "duration": "02:00:00", "timezone": "+02:00"
        }
    }));
    // The bare form stays exactly as it was.
    round_trip::<DsAssignment>(json!({"id": 4}));
}

#[test]
fn action_status_shape() {
    round_trip::<ActionStatusRest>(json!({
        "id": 7, "type": "canceled",
        "messages": ["force canceled by operator"],
        "reportedAt": 1699999999000i64
    }));
}

#[test]
fn rollout_shape() {
    round_trip::<RolloutRest>(json!({
        "id": 1, "name": "r1", "description": null, "distributionSetId": 5,
        "targetFilterQuery": "name==*", "status": "running",
        "type": "downloadonly", "totalTargets": 10,
        "totalTargetsPerStatus": {
            "notstarted": 0, "scheduled": 5, "running": 3,
            "error": 1, "finished": 1, "cancelled": 0
        },
        "createdAt": 1, "lastModifiedAt": 2, "dynamic": false,
        "_links": {"self": {"href": "http://x/rest/v1/rollouts/1"}}
    }));
}

/// The approval fields ride on the same DTO, and `approveDecidedBy` keeps
/// hawkBit's spelling — the DTO field is `approveDecidedBy` even though the
/// remark beside it is `approvalRemark`.
#[test]
fn rollout_approval_shape() {
    round_trip::<RolloutRest>(json!({
        "id": 1, "name": "r1", "description": null, "distributionSetId": 5,
        "targetFilterQuery": "name==*", "status": "approval_denied",
        "type": "forced", "totalTargets": 10,
        "totalTargetsPerStatus": {
            "notstarted": 10, "scheduled": 0, "running": 0,
            "error": 0, "finished": 0, "cancelled": 0
        },
        "createdAt": 1, "lastModifiedAt": 2,
        "approveDecidedBy": "admin", "approvalRemark": "not this week",
        "dynamic": false,
        "_links": {"self": {"href": "http://x/rest/v1/rollouts/1"}}
    }));
}

/// An undecided rollout omits both fields rather than sending nulls, so a
/// client reading hawkBit's own responses sees the same absence.
#[test]
fn rollout_approval_fields_absent_until_decided() {
    let r: RolloutRest = serde_json::from_value(json!({
        "id": 1, "name": "r1", "description": null, "distributionSetId": 5,
        "targetFilterQuery": "name==*", "status": "waiting_for_approval",
        "type": "forced", "totalTargets": 10, "createdAt": 1, "lastModifiedAt": 2
    }))
    .unwrap();
    assert_eq!(r.approve_decided_by, None);
    assert_eq!(r.approval_remark, None);
    let v = serde_json::to_value(&r).unwrap();
    assert!(v.get("approveDecidedBy").is_none());
    assert!(v.get("approvalRemark").is_none());
}

#[test]
fn rollout_group_shape() {
    round_trip::<RolloutGroupRest>(json!({
        "id": 6, "name": "group-1", "status": "running", "dynamic": false,
        "totalTargets": 5,
        "totalTargetsPerStatus": {
            "notstarted": 0, "scheduled": 0, "running": 3,
            "error": 1, "finished": 1, "cancelled": 0
        },
        "successCondition": {"condition": "THRESHOLD", "expression": "50"},
        "errorCondition": {"condition": "THRESHOLD", "expression": "50"},
        "_links": {"self": {"href": "http://x/rest/v1/rollouts/1/deploygroups/6"}}
    }));
}

/// `dynamic` and its group template ride on the create body. hawkBit declares
/// `dynamic` as a primitive `boolean`, so it is always present on a response
/// even when false — unlike the template, which is request-only and omitted.
#[test]
fn rollout_dynamic_shape() {
    round_trip::<RolloutCreate>(json!({
        "name": "r1", "distributionSetId": 5, "targetFilterQuery": "name==*",
        "amountGroups": 2,
        "successCondition": {"condition": "THRESHOLD", "expression": "80"},
        "dynamic": true,
        "dynamicGroupTemplate": {"nameSuffix": "-dynamic", "targetCount": 20}
    }));
    round_trip::<RolloutGroupRest>(json!({
        "id": 7, "name": "group-3-dynamic", "status": "running", "dynamic": true,
        "totalTargets": 4,
        "totalTargetsPerStatus": {
            "notstarted": 0, "scheduled": 0, "running": 4,
            "error": 0, "finished": 0, "cancelled": 0
        },
        "successCondition": {"condition": "THRESHOLD", "expression": "50"},
        "errorCondition": {"condition": "THRESHOLD", "expression": "50"},
        "_links": {"self": {"href": "http://x/rest/v1/rollouts/1/deploygroups/7"}}
    }));
}

/// A create body that says nothing about dynamics is a static rollout. The
/// template is request-only and stays absent; `dynamic` itself is always on
/// the wire, like every other boolean in these DTOs.
#[test]
fn rollout_create_defaults_to_static() {
    let c: RolloutCreate = serde_json::from_value(json!({
        "name": "r1", "distributionSetId": 5, "targetFilterQuery": "name==*",
        "amountGroups": 2,
        "successCondition": {"condition": "THRESHOLD", "expression": "80"}
    }))
    .unwrap();
    assert!(!c.dynamic);
    assert_eq!(c.dynamic_group_template, None);
    let v = serde_json::to_value(&c).unwrap();
    assert!(v.get("dynamicGroupTemplate").is_none());
}

#[test]
fn rollout_forcetime_is_lowercase_on_request_and_response() {
    round_trip::<RolloutCreate>(json!({
        "name": "r1", "distributionSetId": 5, "targetFilterQuery": "name==*",
        "amountGroups": 2,
        "successCondition": {"condition": "THRESHOLD", "expression": "80"},
        "type": "timeforced", "forcetime": 1_700_000_000_000_i64,
        "dynamic": false
    }));
}

#[test]
fn rollout_targets_per_status_defaults_when_absent() {
    let r: RolloutRest = serde_json::from_value(json!({
        "id": 1, "name": "r1", "description": null, "distributionSetId": 5,
        "targetFilterQuery": "name==*", "status": "ready", "type": "forced",
        "totalTargets": 10, "createdAt": 1, "lastModifiedAt": 2
    }))
    .unwrap();
    assert_eq!(
        r.total_targets_per_status,
        RolloutTargetsPerStatus::default()
    );
}

#[test]
fn rollout_targets_per_status_sums() {
    let mut acc = RolloutTargetsPerStatus::default();
    acc += RolloutTargetsPerStatus {
        finished: 2,
        running: 1,
        ..Default::default()
    };
    acc += RolloutTargetsPerStatus {
        finished: 3,
        error: 1,
        ..Default::default()
    };
    assert_eq!(
        acc,
        RolloutTargetsPerStatus {
            finished: 5,
            running: 1,
            error: 1,
            ..Default::default()
        }
    );
}

#[test]
fn target_filter_shape() {
    round_trip::<TargetFilterRest>(json!({
        "id": 3, "name": "beta", "query": "controllerId==dev-*",
        "autoAssignDistributionSet": 7, "autoAssignActionType": "forced",
        "createdAt": 1, "lastModifiedAt": 2,
        "_links": {"self": {"href": "http://x/rest/v1/targetfilters/3"}}
    }));
}

#[test]
fn target_filter_no_auto_assign() {
    round_trip::<TargetFilterRest>(json!({
        "id": 3, "name": "beta", "query": "name==*",
        "autoAssignDistributionSet": null, "autoAssignActionType": null,
        "createdAt": 1, "lastModifiedAt": 2, "_links": null
    }));
}

#[test]
fn auto_assign_request_shape() {
    let a = AutoAssignRequest {
        id: 7,
        action_type: Some("soft".into()),
    };
    assert_eq!(
        serde_json::to_value(&a).unwrap(),
        json!({"id": 7, "type": "soft"})
    );
    // type omitted when None
    let a = AutoAssignRequest {
        id: 7,
        action_type: None,
    };
    assert_eq!(serde_json::to_value(&a).unwrap(), json!({"id": 7}));
}

#[test]
fn auto_confirm_state_shape() {
    round_trip::<AutoConfirmState>(json!({"active": true, "activatedAt": 5}));
    // activatedAt omitted when None
    let s = AutoConfirmState {
        active: false,
        activated_at: None,
    };
    assert_eq!(serde_json::to_value(&s).unwrap(), json!({"active": false}));
}

#[test]
fn sm_type_create_shape() {
    round_trip::<SmTypeCreate>(json!({
        "key": "container", "name": "Container",
        "description": "OCI images", "maxAssignments": 3
    }));
    // optional fields omitted when None
    let c = SmTypeCreate {
        key: "os".into(),
        name: "OS".into(),
        description: None,
        max_assignments: None,
    };
    assert_eq!(
        serde_json::to_value(&c).unwrap(),
        json!({"key": "os", "name": "OS"})
    );
}

#[test]
fn ds_type_create_shape() {
    round_trip::<DsTypeCreate>(json!({
        "key": "os_app", "name": "OS with apps", "description": "d",
        "mandatorymodules": [{"id": 1}], "optionalmodules": [{"id": 4}]
    }));
}

#[test]
fn sm_type_rest_shape() {
    round_trip::<SmTypeRest>(json!({
        "id": 1, "key": "os", "name": "OS", "description": null,
        "maxAssignments": 1, "deleted": false,
        "_links": {"self": {"href": "http://x/rest/v1/softwaremoduletypes/1"}}
    }));
}

#[test]
fn sm_type_key_shapes() {
    round_trip::<SmTypeKeyRest>(json!({
        "id": 3, "algorithm": "ecdsa-p256", "keyHash": "89a4",
        "pem": "-----BEGIN PUBLIC KEY-----\n...\n-----END PUBLIC KEY-----\n",
        "createdAt": 1,
        "_links": {"self": {"href": "http://x/rest/v1/softwaremoduletypes/1/keys/3"}}
    }));
    round_trip::<SmTypeKeyCreate>(json!({"pem": "p"}));
    round_trip::<SmTypeKeyCheck>(json!({"keyHash": "89a4"}));
    round_trip::<SmTypeKeyCheck>(json!({"keyHash": null}));
}

#[test]
fn ds_type_rest_shape() {
    round_trip::<DsTypeRest>(json!({
        "id": 1, "key": "os_app", "name": "OS with apps", "description": null,
        "deleted": false,
        "_links": {
            "self": {"href": "http://x/rest/v1/distributionsettypes/1"},
            "mandatorymodules": {"href": "http://x/rest/v1/distributionsettypes/1/mandatorymoduletypes"},
            "optionalmodules": {"href": "http://x/rest/v1/distributionsettypes/1/optionalmoduletypes"}
        }
    }));
}

#[test]
fn target_type_rest_shape() {
    round_trip::<TargetTypeRest>(json!({
        "id": 1, "name": "gateway", "description": null, "colour": "#ff0000",
        "deleted": false,
        "_links": {
            "self": {"href": "http://x/rest/v1/targettypes/1"},
            "compatibledistributionsettypes": {"href": "http://x/rest/v1/targettypes/1/compatibledistributionsettypes"}
        }
    }));
}

#[test]
fn target_type_create_shape() {
    round_trip::<TargetTypeCreate>(json!({
        "name": "gateway", "description": "edge", "colour": "#ff0000",
        "compatibledistributionsettypes": [{"id": 1}, {"id": 2}]
    }));
}

#[test]
fn target_type_field_omitted_when_none() {
    let t = TargetRest {
        controller_id: "d1".into(),
        name: "d1".into(),
        description: None,
        update_status: "unknown".into(),
        security_token: Some("x".into()),
        group: None,
        created_at: 1,
        last_modified_at: 2,
        address: None,
        ip_address: None,
        last_controller_request_at: None,
        poll_status: None,
        target_type: None,
        request_attributes: true,
        installed_ds: None,
        assigned_ds: None,
        tags: vec![],
        version_mismatch: None,
        links: serde_json::Value::Null,
    };
    let v = serde_json::to_value(&t).unwrap();
    assert!(v.get("targetType").is_none());
    // The enrichment fields are additive: a payload that does not carry them —
    // every endpoint other than the target list and single-target read — must
    // serialise exactly as it did before they existed.
    assert!(v.get("installedDs").is_none());
    assert!(v.get("assignedDs").is_none());
    assert!(v.get("tags").is_none());
    assert!(v.get("versionMismatch").is_none());
}

/// The enriched shape the target list and single-target read return.
#[test]
fn target_rest_carries_set_and_tag_refs() {
    round_trip::<TargetRest>(json!({
        "controllerId": "d1", "name": "gw-01", "description": null,
        "updateStatus": "pending", "securityToken": "x",
        "createdAt": 1, "lastModifiedAt": 2,
        "address": null, "ipAddress": null, "lastControllerRequestAt": 3,
        "pollStatus": null, "requestAttributes": false,
        "installedDs": {"id": 4, "name": "gw-linux-2026.05", "version": "3.2.1", "type": "os_app"},
        "assignedDs": {"id": 7, "name": "gw-linux-2026.07", "version": "3.4.0", "type": "os_app"},
        "tags": [{"id": 2, "name": "linux-gw", "colour": "#4f9cf9"}],
        "_links": {}
    }));
}

#[test]
fn target_rest_carries_version_mismatch() {
    round_trip::<TargetRest>(json!({
        "controllerId": "d1", "name": "gw-01", "description": null,
        "updateStatus": "in_sync",
        "createdAt": 1, "lastModifiedAt": 2,
        "address": null, "ipAddress": null, "lastControllerRequestAt": 3,
        "pollStatus": null, "requestAttributes": true,
        "installedDs": {"id": 7, "name": "gw-linux-2026.07", "version": "3.4.0", "type": "os_app"},
        "versionMismatch": {"reported": "3.2.1", "expected": "3.4.0"},
        "_links": {}
    }));
}

#[test]
fn tag_rest_shape() {
    round_trip::<TagRest>(json!({
        "id": 3, "name": "beta", "description": null, "colour": "#00ff00",
        "createdAt": 1, "lastModifiedAt": 2, "assignedCount": 5,
        "_links": {"self": {"href": "/rest/v1/targettags/3"}}
    }));
}

#[test]
fn tag_shapes() {
    round_trip::<TagCreate>(json!({
        "name": "beta", "description": "early access", "colour": "#00ff00"
    }));
    // optional fields omitted when None
    let c = TagCreate {
        name: "beta".into(),
        description: None,
        colour: None,
    };
    assert_eq!(serde_json::to_value(&c).unwrap(), json!({"name": "beta"}));
    round_trip::<TagUpdate>(json!({"colour": "#ff0000"}));
}

#[test]
fn metadata_shape() {
    // target / DS metadata: targetVisible omitted
    round_trip::<MetadataRest>(json!({"key": "region", "value": "eu"}));
    // software-module metadata: targetVisible present
    round_trip::<MetadataRest>(json!({
        "key": "region", "value": "eu", "targetVisible": true
    }));
}

#[test]
fn metadata_create_defaults_target_visible() {
    let c: MetadataCreate = serde_json::from_value(json!({"key": "k", "value": "v"})).unwrap();
    assert!(!c.target_visible);
}

#[test]
fn metadata_update_shape() {
    round_trip::<MetadataUpdate>(json!({"value": "v"}));
    round_trip::<MetadataUpdate>(json!({"value": "v", "targetVisible": false}));
}

#[test]
fn paged_envelope() {
    let p = PagedList::new(vec![1, 2, 3], 10);
    let v = serde_json::to_value(&p).unwrap();
    assert_eq!(v, json!({"content": [1, 2, 3], "total": 10, "size": 3}));
    let back: PagedList<i64> = serde_json::from_value(v).unwrap();
    assert_eq!(back.content, vec![1, 2, 3]);
}

#[test]
fn error_body_shape() {
    round_trip::<ErrorBody>(json!({
        "exceptionClass": "x.Y", "errorCode": "hawkbit.server.error.z", "message": "boom"
    }));
}

#[test]
fn assignment_request_shape() {
    let a = DsAssignment {
        id: 5,
        assign_type: Some("forced".into()),
        forcetime: None,
        maintenance_window: None,
        external_ref: None,
    };
    assert_eq!(
        serde_json::to_value(&a).unwrap(),
        json!({"id": 5, "type": "forced"})
    );
}

#[test]
fn timeforced_assignment_uses_lowercase_forcetime() {
    // hawkBit spells it `forcetime` on the request body and `forceTime` on the
    // action response; both are asserted so neither drifts to match the other.
    round_trip::<DsAssignment>(json!({
        "id": 5, "type": "timeforced", "forcetime": 1_700_000_000_000_i64
    }));
    round_trip::<ActionUpdate>(json!({"forceType": "forced"}));
}

#[test]
fn assign_result_shape() {
    round_trip::<AssignResult>(json!({
        "assigned": 1, "alreadyAssigned": 0, "total": 1, "assignedActions": [{"id": 7}]
    }));
}

#[test]
fn event_payloads_round_trip() {
    round_trip::<TargetEvent>(json!({"controllerId": "dev-1"}));
    round_trip::<ActionEvent>(json!({"controllerId": "dev-1", "actionId": 42, "rolloutId": 7}));
    // No `rolloutId` key when absent, rather than `null`.
    round_trip::<ActionEvent>(json!({"controllerId": "dev-1", "actionId": 42}));
    round_trip::<RolloutEvent>(json!({"rolloutId": 7}));
    round_trip::<DownloadEvent>(json!({
        "controllerId": "dev-1", "actionId": 42, "filename": "rootfs.img",
        "sent": 5242880, "total": 104857600
    }));
    round_trip::<ProgressEvent>(
        json!({"controllerId": "dev-1", "actionId": 42, "cnt": 2, "of": 5}),
    );
}

#[test]
fn target_without_token_omits_the_key() {
    round_trip::<TargetRest>(json!({
        "controllerId": "d1", "name": "d1", "description": null,
        "updateStatus": "in_sync",
        "createdAt": 1, "lastModifiedAt": 2, "address": null, "ipAddress": null,
        "lastControllerRequestAt": null, "pollStatus": null,
        "requestAttributes": false,
        "_links": {}
    }));
}

#[test]
fn user_shapes() {
    round_trip::<UserRest>(json!({
        "id": 1, "username": "alice", "role": "read_only", "source": "local",
        "enabled": true, "createdAt": 1, "lastModifiedAt": 2,
        "_links": {"self": {"href": "http://x/rest/v1/users/1"}}
    }));
    round_trip::<UserCreate>(json!({"username": "alice", "password": "pw", "role": "admin"}));
    round_trip::<UserUpdate>(json!({"enabled": false}));
    round_trip::<UserInfo>(json!({
        "tenant": "DEFAULT", "username": "alice",
        "permissions": ["READ_TARGET"], "role": "read_only"
    }));
}

/// hawkBit's `MgmtAutoAssignmentResponseBody` example, minus the audit fields
/// raptor does not track. Here the decider is `approvalDecidedBy`, unlike
/// rollouts' `approveDecidedBy`.
#[test]
fn auto_assignment_shape() {
    round_trip::<AutoAssignmentRest>(json!({
        "id": 3, "name": "filterName", "description": "all pending targets",
        "targetFilterQuery": "name==*", "distributionSetId": 6,
        "status": "approval_denied", "startAt": 1682408570791_i64,
        "actionType": "forced", "weight": 400, "confirmationRequired": true,
        "approvalDecidedBy": "admin", "approvalRemark": "not this week",
        "createdAt": 1, "lastModifiedAt": 2,
        "_links": {"self": {"href": "http://x/rest/v1/autoassignments/3"}}
    }));
}

#[test]
fn auto_assignment_optional_fields_absent() {
    round_trip::<AutoAssignmentRest>(json!({
        "id": 3, "name": "a", "targetFilterQuery": "name==*",
        "distributionSetId": 6, "status": "ready", "actionType": "soft",
        "confirmationRequired": false, "createdAt": 1, "lastModifiedAt": 2,
        "_links": {}
    }));
}

#[test]
fn auto_assignment_request_shapes() {
    round_trip::<AutoAssignmentCreate>(json!({
        "name": "a", "description": "d", "targetFilterQuery": "name==*",
        "distributionSetId": 6, "startAt": 5, "actionType": "downloadonly",
        "weight": 400, "confirmationRequired": false
    }));
    round_trip::<AutoAssignmentCreate>(json!({
        "name": "a", "targetFilterQuery": "name==*", "distributionSetId": 6
    }));
    round_trip::<AutoAssignmentUpdate>(json!({"name": "b", "description": "d"}));
    round_trip::<AutoAssignmentUpdate>(json!({}));
}

#[test]
fn action_status_code_shapes() {
    round_trip::<ActionStatusCodeRest>(json!({
        "id": 1, "code": 1234, "name": "DOWNLOAD_HASH_MISMATCH",
        "description": "Hash mismatch during download", "severity": "ERROR",
        "createdAt": 1, "lastModifiedAt": 2,
        "_links": {"self": {"href": "http://x/rest/v1/action-status-codes/1"}}
    }));
    // hawkBit omits a null description.
    round_trip::<ActionStatusCodeRest>(json!({
        "id": 1, "code": 7, "name": "N", "severity": "TRACE",
        "createdAt": 1, "lastModifiedAt": 1, "_links": {}
    }));
    round_trip::<ActionStatusCodeCreate>(json!({
        "code": 1234, "name": "DOWNLOAD_HASH_MISMATCH",
        "description": "Hash mismatch during download", "severity": "ERROR"
    }));
    round_trip::<ActionStatusCodeCreate>(json!({"code": 1, "name": "N"}));
    round_trip::<ActionStatusCodeUpdate>(json!({"severity": "WARN"}));
    round_trip::<UndocumentedActionStatusCode>(json!({"code": 100}));
    let levels: Vec<_> = ActionStatusCodeSeverity::ALL
        .iter()
        .map(|s| serde_json::to_value(s).unwrap())
        .collect();
    assert_eq!(
        levels,
        json!(["TRACE", "DEBUG", "INFO", "WARN", "ERROR"])
            .as_array()
            .unwrap()
            .clone()
    );
    assert!(serde_json::from_value::<ActionStatusCodeSeverity>(json!("FATAL")).is_err());
}

#[test]
fn diagnostics_shapes() {
    round_trip::<DiagnosticReportCreated>(json!({"id": 4}));
    round_trip::<CrashReportRest>(json!({
        "id": 4, "program": "/usr/bin/app", "signal": 11, "bootId": "b1",
        "uptimeMs": 1234, "time": 5, "softwareVersion": "1.4.0",
        "distributionSetId": 7, "buildIds": ["abcd"],
        "attachmentType": "coredump", "attachmentSize": 10,
        "attachmentSha256": "00", "stacktraceSize": 8, "stacktraceSha256": "22", "logSize": 3, "logSha256": "11",
        "controllerId": "d", "crashGroupId": 2, "createdAt": 6,
        "_links": {"attachment": {"href": "http://x/rest/v1/targets/d/crashes/4/attachment"}}
    }));
    // What the device or the target doesn't have is left out.
    round_trip::<CrashReportRest>(json!({
        "id": 4, "program": "app", "bootId": "b1", "time": 5, "buildIds": [],
        "attachmentType": "stacktrace", "attachmentSize": 10,
        "attachmentSha256": "00", "createdAt": 6, "_links": {}
    }));
    round_trip::<RebootReportRest>(json!({
        "id": 1, "reason": "hardware_watchdog", "abnormal": true, "bootId": "b1", "time": 5, "createdAt": 6
    }));
    round_trip::<RebootReportRest>(json!({
        "id": 1, "reason": "power_on", "abnormal": false, "bootId": "b1", "time": 5,
        "softwareVersion": "1.4.0", "createdAt": 6
    }));
    round_trip::<HeartbeatRest>(json!({
        "id": 1, "bootId": "b1", "time": 5, "durationMs": 3600000, "uptimeMs": 86400000,
        "softwareVersion": "1.4.0", "distributionSetId": 7, "crashes": 1,
        "metrics": {"memory_used_pct": 41.5}, "createdAt": 6
    }));
    round_trip::<HeartbeatRest>(json!({
        "id": 1, "bootId": "b1", "time": 5, "durationMs": 0, "crashes": 0, "metrics": {},
        "createdAt": 6
    }));
    round_trip::<CrashGroupRest>(json!({
        "id": 2, "title": "app: SIGSEGV in app+0x40", "program": "app", "signal": 11,
        "count": 9, "affectedTargets": 3, "firstSeen": 5, "lastSeen": 6,
        "distributionSets": [{"id": 7, "name": "fw", "version": "1.0", "type": "os"}],
        "_links": {"self": {"href": "http://x/rest/v1/crashgroups/2"}}
    }));
    round_trip::<CrashGroupRest>(json!({
        "id": 2, "title": "app: crash", "program": "app", "count": 1, "affectedTargets": 1,
        "firstSeen": 5, "lastSeen": 5, "distributionSets": [], "_links": {}
    }));
    round_trip::<DsHealthRest>(json!({
        "crashCount": 2, "abnormalReboots": 1, "affectedTargets": 2, "operationalHours": 10.5,
        "measuredHours": 8.0, "estimatedHours": 2.5,
        "crashFreeHours": 9.25, "crashFreePercent": 88.1, "since": 5
    }));
    // No uptime yet: no percentage, rather than 100.
    round_trip::<DsHealthRest>(json!({
        "crashCount": 0, "abnormalReboots": 0, "affectedTargets": 0, "operationalHours": 0.0,
        "measuredHours": 0.0, "estimatedHours": 0.0,
        "crashFreeHours": 0.0
    }));
    round_trip::<TargetHealthRest>(json!({
        "crashCount": 2, "abnormalReboots": 1, "operationalHours": 10.5,
        "measuredHours": 8.0, "estimatedHours": 2.5,
        "crashFreeHours": 9.25, "crashFreePercent": 88.1, "since": 5,
        "lastReboot": {
            "id": 1, "reason": "power_on", "abnormal": false, "bootId": "b1", "time": 5, "createdAt": 6
        },
        "lastCrashAt": 7
    }));
    round_trip::<TargetHealthRest>(json!({
        "crashCount": 0, "abnormalReboots": 0, "operationalHours": 0.0,
        "measuredHours": 0.0, "estimatedHours": 0.0, "crashFreeHours": 0.0
    }));
}
