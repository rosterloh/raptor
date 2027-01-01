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

pub fn crash_report_rest(
    r: &crate::entity::crash_report::Model,
    cid: &str,
    base: &str,
) -> raptor_api_types::CrashReportRest {
    let me = format!("{base}/rest/v1/targets/{cid}/crashes/{}", r.id);
    let mut links = json!({"attachment": {"href": format!("{me}/attachment")}});
    if r.stacktrace_sha256.is_some() {
        links["stacktrace"] = json!({"href": format!("{me}/stacktrace")});
    }
    if r.log_sha256.is_some() {
        links["log"] = json!({"href": format!("{me}/log")});
    }
    if let Some(ds) = r.ds_id {
        links["distributionset"] = json!({"href": format!("{base}/rest/v1/distributionsets/{ds}")});
    }
    raptor_api_types::CrashReportRest {
        id: r.id,
        program: r.program.clone(),
        signal: r.signal,
        boot_id: r.boot_id.clone(),
        uptime_ms: r.uptime_ms,
        time: r.occurred_at,
        software_version: r.software_version.clone(),
        distribution_set_id: r.ds_id,
        build_ids: serde_json::from_str(&r.build_ids).unwrap_or_default(),
        attachment_type: r.attachment_type.clone(),
        attachment_size: r.attachment_size,
        attachment_sha256: r.attachment_sha256.clone(),
        stacktrace_size: r.stacktrace_sha256.as_ref().map(|_| r.stacktrace_size),
        stacktrace_sha256: r.stacktrace_sha256.clone(),
        log_size: r.log_sha256.as_ref().map(|_| r.log_size),
        log_sha256: r.log_sha256.clone(),
        controller_id: Some(cid.to_string()),
        crash_group_id: r.group_id,
        created_at: r.created_at,
        links,
    }
}

pub fn crash_group_rest(
    g: &crate::entity::crash_group::Model,
    distribution_sets: Vec<raptor_api_types::DsRef>,
    base: &str,
) -> raptor_api_types::CrashGroupRest {
    let me = format!("{base}/rest/v1/crashgroups/{}", g.id);
    raptor_api_types::CrashGroupRest {
        id: g.id,
        title: g.title.clone(),
        program: g.program.clone(),
        signal: g.signal,
        count: g.count,
        affected_targets: g.affected_targets,
        first_seen: g.first_seen,
        last_seen: g.last_seen,
        distribution_sets,
        links: json!({
            "self": {"href": me},
            "crashes": {"href": format!("{me}/crashes")}
        }),
    }
}

pub fn ds_health_rest(t: &crate::domain::health::Totals) -> raptor_api_types::DsHealthRest {
    let hours = |ms: i64| ms as f64 / 3_600_000.0;
    let free = t.uptime_ms - t.crashed_ms;
    raptor_api_types::DsHealthRest {
        crash_count: t.crashes,
        abnormal_reboots: t.abnormal_reboots,
        affected_targets: t.affected_targets,
        operational_hours: hours(t.uptime_ms),
        measured_hours: hours(t.measured_ms),
        estimated_hours: hours(t.uptime_ms - t.measured_ms),
        crash_free_hours: hours(free),
        crash_free_percent: (t.uptime_ms > 0).then_some(100.0 * free as f64 / t.uptime_ms as f64),
        since: t.since,
    }
}

pub fn target_health_rest(
    t: &crate::domain::health::Totals,
    last_reboot: Option<&crate::entity::reboot_report::Model>,
    last_crash_at: Option<i64>,
) -> raptor_api_types::TargetHealthRest {
    let h = ds_health_rest(t);
    raptor_api_types::TargetHealthRest {
        crash_count: h.crash_count,
        abnormal_reboots: h.abnormal_reboots,
        operational_hours: h.operational_hours,
        measured_hours: h.measured_hours,
        estimated_hours: h.estimated_hours,
        crash_free_hours: h.crash_free_hours,
        crash_free_percent: h.crash_free_percent,
        since: h.since,
        last_reboot: last_reboot.map(reboot_report_rest),
        last_crash_at,
    }
}

pub fn heartbeat_rest(r: &crate::entity::heartbeat::Model) -> raptor_api_types::HeartbeatRest {
    raptor_api_types::HeartbeatRest {
        id: r.id,
        boot_id: r.boot_id.clone(),
        time: r.occurred_at,
        duration_ms: r.duration_ms,
        uptime_ms: r.uptime_ms,
        software_version: r.software_version.clone(),
        distribution_set_id: r.ds_id,
        crashes: r.crashes,
        metrics: serde_json::from_str(&r.metrics).unwrap_or_default(),
        created_at: r.created_at,
    }
}

pub fn reboot_report_rest(
    r: &crate::entity::reboot_report::Model,
) -> raptor_api_types::RebootReportRest {
    raptor_api_types::RebootReportRest {
        id: r.id,
        reason: r.reason.clone(),
        abnormal: crate::domain::health::ABNORMAL_REBOOTS.contains(&r.reason.as_str()),
        boot_id: r.boot_id.clone(),
        time: r.occurred_at,
        software_version: r.software_version.clone(),
        created_at: r.created_at,
    }
}
