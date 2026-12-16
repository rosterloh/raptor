//! Entity-to-REST mapping functions shared across the management API handlers
//! (software modules, targets, distribution sets). The actual DTO/REST struct
//! definitions live in the `raptor-api-types` crate; this module only builds
//! them from SeaORM entity models.

use crate::auth::principal::Role;
use crate::entity::{auto_assignment, distribution_set, software_module, target, user};
pub use raptor_api_types::{AutoAssignmentRest, DsRest, PollStatus, SmRest, TargetRest, UserRest};
use serde_json::json;
use std::time::Duration;

pub fn sm_rest(m: &software_module::Model, type_key: &str, base: &str) -> SmRest {
    SmRest {
        id: m.id,
        name: m.name.clone(),
        version: m.version.clone(),
        module_type: type_key.to_string(),
        vendor: m.vendor.clone(),
        description: m.description.clone(),
        created_at: m.created_at,
        last_modified_at: m.updated_at,
        links: json!({"self": {"href": format!("{base}/rest/v1/softwaremodules/{}", m.id)}}),
    }
}

/// `role` decides whether `securityToken` is included (hawkBit's
/// `READ_TARGET_SECURITY_TOKEN`).
pub fn target_rest(
    t: &target::Model,
    poll_interval: Duration,
    base: &str,
    role: Role,
) -> TargetRest {
    let poll_status = t.last_poll_at.map(|last| {
        let next = last + poll_interval.as_millis() as i64;
        PollStatus {
            last_request_at: last,
            next_expected_request_at: next,
            overdue: crate::util::now_ms() > next,
        }
    });
    TargetRest {
        controller_id: t.controller_id.clone(),
        name: t.name.clone(),
        description: t.description.clone(),
        update_status: t.update_status.clone(),
        security_token: role
            .sees_security_tokens()
            .then(|| t.security_token.clone()),
        created_at: t.created_at,
        last_modified_at: t.updated_at,
        address: t.address.clone(),
        ip_address: t.address.clone(),
        last_controller_request_at: t.last_poll_at,
        poll_status,
        target_type: t.type_id,
        group: t.group_name.clone(),
        request_attributes: t.request_attributes,
        // Left empty here and filled by the caller. Resolving them needs extra
        // queries, and this mapper is used by endpoints that create or tag
        // targets and have no reason to pay for them — see
        // `targets::batch_refs`, which resolves a whole page at once.
        installed_ds: None,
        assigned_ds: None,
        tags: Vec::new(),
        version_mismatch: None,
        links: json!({"self": {"href": format!("{base}/rest/v1/targets/{}", t.controller_id)}}),
    }
}

pub fn ds_rest(
    ds: &distribution_set::Model,
    type_key: &str,
    modules: Vec<SmRest>,
    base: &str,
) -> DsRest {
    DsRest {
        id: ds.id,
        name: ds.name.clone(),
        version: ds.version.clone(),
        ds_type: type_key.to_string(),
        description: ds.description.clone(),
        required_migration_step: ds.required_migration_step,
        complete: ds.complete,
        deleted: false,
        valid: !ds.invalid,
        created_at: ds.created_at,
        last_modified_at: ds.updated_at,
        modules,
        links: json!({"self": {"href": format!("{base}/rest/v1/distributionsets/{}", ds.id)}}),
    }
}

pub fn user_rest(u: &user::Model, prefix: &str) -> UserRest {
    UserRest {
        id: u.id,
        username: u.username.clone(),
        role: u.role.clone(),
        source: u.source.clone(),
        enabled: u.enabled,
        created_at: u.created_at,
        last_modified_at: u.updated_at,
        links: json!({"self": {"href": format!("{prefix}/rest/v1/users/{}", u.id)}}),
    }
}

/// `ds` names the `distributionset` link (`name:version`, as hawkBit); it is
/// only `None` if the set vanished under a concurrent delete.
pub fn auto_assignment_rest(
    a: &auto_assignment::Model,
    ds: Option<&distribution_set::Model>,
    base: &str,
) -> AutoAssignmentRest {
    use crate::domain::auto_assignment::{PAUSED, READY, RUNNING, WAITING_FOR_APPROVAL};
    let me = format!("{base}/rest/v1/autoassignments/{}", a.id);
    let mut links = json!({"self": {"href": me}});
    let ops: &[&str] = match a.status.as_str() {
        WAITING_FOR_APPROVAL => &["approve", "deny"],
        READY => &["start"],
        RUNNING => &["pause"],
        PAUSED => &["resume"],
        _ => &[],
    };
    for op in ops {
        links[*op] = json!({"href": format!("{me}/{op}")});
    }
    let mut ds_link = json!({"href": format!("{base}/rest/v1/distributionsets/{}", a.ds_id)});
    if let Some(ds) = ds {
        ds_link["name"] = json!(format!("{}:{}", ds.name, ds.version));
    }
    links["distributionset"] = ds_link;
    AutoAssignmentRest {
        id: a.id,
        name: a.name.clone(),
        description: a.description.clone(),
        target_filter_query: a.query.clone(),
        distribution_set_id: a.ds_id,
        status: a.status.clone(),
        start_at: a.start_at,
        action_type: a.action_type.clone(),
        weight: a.weight,
        confirmation_required: a.confirmation_required,
        approval_decided_by: a.approval_decided_by.clone(),
        approval_remark: a.approval_remark.clone(),
        created_at: a.created_at,
        last_modified_at: a.updated_at,
        links,
    }
}

/// Out-of-range stored levels can't come from the API; they clamp rather than panic.
pub fn action_status_code_rest(
    c: &crate::entity::action_status_code::Model,
    base: &str,
) -> raptor_api_types::ActionStatusCodeRest {
    use raptor_api_types::ActionStatusCodeSeverity as S;
    raptor_api_types::ActionStatusCodeRest {
        id: c.id,
        code: c.code,
        name: c.name.clone(),
        description: c.description.clone(),
        severity: S::ALL[c.severity.clamp(0, S::ALL.len() as i32 - 1) as usize],
        created_at: c.created_at,
        last_modified_at: c.updated_at,
        links: json!({"self": {"href": format!("{base}/rest/v1/action-status-codes/{}", c.id)}}),
    }
}

pub fn sm_type_key_rest(
    k: &crate::entity::sm_type_key::Model,
    base: &str,
) -> raptor_api_types::SmTypeKeyRest {
    raptor_api_types::SmTypeKeyRest {
        id: k.id,
        algorithm: k.algorithm.clone(),
        key_hash: k.key_hash.clone(),
        pem: k.pem.clone(),
        created_at: k.created_at,
        links: json!({"self": {"href": format!(
            "{base}/rest/v1/softwaremoduletypes/{}/keys/{}",
            k.sm_type_id, k.id
        )}}),
    }
}
