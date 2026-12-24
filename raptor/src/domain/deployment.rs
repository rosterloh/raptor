//! The action/deployment state machine: assigning a distribution set
//! (`assign_ds`), applying device feedback (`apply_feedback`,
//! `apply_cancel_feedback`), and the confirmation-flow transitions. This is
//! the single place action status and target `update_status` are mutated, so
//! mgmt and DDI handlers stay consistent.

use crate::domain::health::{Contact, contact};
use crate::entity::{
    action, action_status, action_status_message, distribution_set, distribution_set_type, target,
    target_type, target_type_ds_type,
};
use crate::error::AppError;
use crate::events::Event;
use crate::state::AppState;
use crate::util::now_ms;
use raptor_api_types::{ActionEvent, TargetEvent};
use sea_orm::{
    ActiveModelTrait, ActiveValue::Set, ColumnTrait, DatabaseConnection, EntityTrait,
    PaginatorTrait, QueryFilter, QueryOrder,
};

pub struct AssignResult {
    pub action_id: Option<i64>,
    pub already_assigned: bool,
}

/// The four hawkBit assignment types (`MgmtActionType` JSON names).
pub const ACTION_TYPES: [&str; 4] = ["forced", "soft", "timeforced", "downloadonly"];

/// Normalises an assignment `type` from the wire. `None` means forced, matching
/// raptor's previous behaviour of treating anything but `soft` as forced.
pub fn parse_action_type(t: Option<&str>) -> Result<&'static str, AppError> {
    match t {
        None => Ok("forced"),
        Some(v) => ACTION_TYPES
            .iter()
            .find(|k| **k == v)
            .copied()
            .ok_or_else(|| {
                AppError::BadRequest(format!(
                    "unknown action type {v:?}; expected one of {}",
                    ACTION_TYPES.join(", ")
                ))
            }),
    }
}

/// Whether a `timeforced` action's deadline has passed — and therefore whether
/// it now behaves as forced. A missing `forced_time` counts as reached, which is
/// what hawkBit's default of 0 amounts to.
fn time_forced_hit(a: &action::Model, now: i64) -> bool {
    a.forced_time.is_none_or(|t| now >= t)
}

/// The DDI `deployment.download` / `deployment.update` handling types for an
/// action, mirroring hawkBit's `calculateDownloadType`/`calculateUpdateType`:
/// download is forced for `downloadonly` and for forced-or-time-forced actions,
/// attempt otherwise; update is skipped entirely for `downloadonly`.
pub fn ddi_modes(a: &action::Model, now: i64) -> (&'static str, &'static str) {
    let download = match a.action_type.as_str() {
        "forced" | "downloadonly" => "forced",
        "timeforced" if time_forced_hit(a, now) => "forced",
        _ => "attempt",
    };
    let update = if a.action_type == "downloadonly" {
        "skip"
    } else {
        download
    };
    (download, update)
}

/// The `forceType` reported to operators. `timeforced` keeps its own name until
/// its deadline passes, after which it reads as `forced` — the same collapse the
/// DDI modes do, so the Management API and the device agree.
pub fn effective_force_type(a: &action::Model, now: i64) -> &'static str {
    match a.action_type.as_str() {
        "soft" => "soft",
        "downloadonly" => "downloadonly",
        "timeforced" if !time_forced_hit(a, now) => "timeforced",
        _ => "forced",
    }
}

/// Inserts a server-written status entry and publishes an `Action` change
/// notice; callers must have written the action row's new state already.
/// `code` is the `[action_status_codes]` setting for this kind of status, if
/// any; see [`set_last_status_code`].
pub async fn add_action_status(
    st: &AppState,
    a: &action::Model,
    status: &str,
    code: Option<i32>,
    messages: &[String],
) -> Result<(), AppError> {
    insert_action_status(st, a, status, code, messages).await?;
    set_last_status_code(st, a, code).await?;
    publish_action(st, a).await;
    Ok(())
}

/// A configured server-written code also becomes the action's
/// `lastStatusCode`; none leaves it alone (hawkBit's
/// `ServerActionStatusCode.apply`). Writes only that column, so a stale `a`
/// can't undo the caller's other changes.
async fn set_last_status_code(
    st: &AppState,
    a: &action::Model,
    code: Option<i32>,
) -> Result<(), AppError> {
    if code.is_none() || a.last_status_code == code {
        return Ok(());
    }
    let mut am: action::ActiveModel = a.clone().into();
    am.last_status_code = Set(code);
    am.update(&st.db).await?;
    Ok(())
}

/// With `[action_status_codes] retrieved` set, records that the device fetched
/// `deploymentBase` or `cancelAction`. Unset, nothing is written: raptor never
/// recorded these before the setting existed. A device polling the same
/// action again adds nothing while the newest entry is already `retrieved`,
/// as in hawkBit. Only the first `retrieved` of an update action moves
/// `lastStatusCode`, so a later re-fetch keeps the code the device last
/// reported; a cancellation never moves it.
pub async fn record_retrieved(st: &AppState, a: &action::Model) -> Result<(), AppError> {
    let Some(code) = st.cfg.action_status_codes.retrieved else {
        return Ok(());
    };
    let newest = action_status::Entity::find()
        .filter(action_status::Column::ActionId.eq(a.id))
        .order_by_desc(action_status::Column::Id)
        .one(&st.db)
        .await?;
    if newest.is_some_and(|s| s.status == "retrieved") {
        return Ok(());
    }
    let canceling = a.status == "canceling";
    let first = action_status::Entity::find()
        .filter(action_status::Column::ActionId.eq(a.id))
        .filter(action_status::Column::Status.eq("retrieved"))
        .count(&st.db)
        .await?
        == 0;
    let msg = if canceling {
        "target retrieved cancel action"
    } else {
        "target retrieved update action"
    };
    insert_action_status(st, a, "retrieved", Some(code), &[msg.into()]).await?;
    if first && !canceling {
        set_last_status_code(st, a, Some(code)).await?;
    }
    publish_action(st, a).await;
    Ok(())
}

/// With `[action_status_codes] download` set, records a full artifact
/// download by the device the action belongs to. The code goes on the status
/// only, never `lastStatusCode` (hawkBit's `applyToStatusOnly`). Callers skip
/// Range requests, which write nothing.
pub async fn record_download(st: &AppState, action_id: i64, uri: &str) -> Result<(), AppError> {
    let Some(code) = st.cfg.action_status_codes.download else {
        return Ok(());
    };
    let Some(a) = action::Entity::find_by_id(action_id).one(&st.db).await? else {
        return Ok(());
    };
    insert_action_status(
        st,
        &a,
        "download",
        Some(code),
        &[format!("target downloads {uri}")],
    )
    .await?;
    publish_action(st, &a).await;
    Ok(())
}

async fn insert_action_status(
    st: &AppState,
    a: &action::Model,
    status: &str,
    code: Option<i32>,
    messages: &[String],
) -> Result<(), AppError> {
    let db = &st.db;
    let row = action_status::ActiveModel {
        action_id: Set(a.id),
        status: Set(status.to_string()),
        code: Set(code),
        created_at: Set(now_ms()),
        ..Default::default()
    }
    .insert(db)
    .await?;
    for m in messages {
        action_status_message::ActiveModel {
            action_status_id: Set(row.id),
            message: Set(m.clone()),
            ..Default::default()
        }
        .insert(db)
        .await?;
    }
    Ok(())
}

async fn publish_action(st: &AppState, a: &action::Model) {
    // The write is committed; a failed lookup must not turn it into an error.
    match target::Entity::find_by_id(a.target_id).one(&st.db).await {
        Ok(Some(t)) => st.events.publish(Event::Action(ActionEvent {
            controller_id: t.controller_id,
            action_id: a.id,
            rollout_id: a.rollout_id,
        })),
        Ok(None) => tracing::warn!(action_id = a.id, "no target for action event"),
        Err(e) => tracing::warn!(error = ?e, action_id = a.id, "action event lookup failed"),
    }
}

pub fn publish_target(st: &AppState, controller_id: &str) {
    st.events.publish(Event::Target(TargetEvent {
        controller_id: controller_id.into(),
    }));
}

pub async fn active_action(
    db: &DatabaseConnection,
    target_id: i64,
) -> Result<Option<action::Model>, AppError> {
    Ok(action::Entity::find()
        .filter(action::Column::TargetId.eq(target_id))
        .filter(action::Column::Active.eq(true))
        .one(db)
        .await?)
}

/// Spell out a target-type/distribution-set-type mismatch: which set type was
/// refused, by which target type, and what that target type does accept. The
/// caller only has two ids, and neither appears anywhere the operator typed,
/// so the bare "not compatible" this replaces left them guessing. Only runs on
/// the failure path, so the extra queries cost nothing in the normal case.
async fn incompatible_type_message(
    st: &AppState,
    target_type_id: i64,
    ds_type_id: i64,
) -> Result<String, AppError> {
    let tt = target_type::Entity::find_by_id(target_type_id)
        .one(&st.db)
        .await?;
    let dst = distribution_set_type::Entity::find_by_id(ds_type_id)
        .one(&st.db)
        .await?;
    let allowed = target_type_ds_type::Entity::find()
        .filter(target_type_ds_type::Column::TargetTypeId.eq(target_type_id))
        .all(&st.db)
        .await?;
    let allowed_keys = distribution_set_type::Entity::find()
        .filter(distribution_set_type::Column::Id.is_in(allowed.iter().map(|l| l.ds_type_id)))
        .all(&st.db)
        .await?
        .into_iter()
        .map(|t| t.key)
        .collect::<Vec<_>>();
    Ok(format!(
        "distribution set type '{}' is not compatible with target type '{}', which accepts: {}",
        dst.map(|t| t.key).unwrap_or_else(|| ds_type_id.to_string()),
        tt.map(|t| t.name)
            .unwrap_or_else(|| target_type_id.to_string()),
        if allowed_keys.is_empty() {
            "nothing".to_string()
        } else {
            allowed_keys.join(", ")
        },
    ))
}

/// hawkBit's `Action.EXTERNAL_REF_MAX_LENGTH`.
pub const EXTERNAL_REF_MAX_LEN: usize = 512;

/// `action_type` is validated here rather than at each call site, so no caller
/// (mgmt assignment, rollout, filter auto-assign) can write an unknown type.
#[tracing::instrument(skip_all, fields(target_id = target.id, ds_id, action_type))]
#[allow(clippy::too_many_arguments)]
pub async fn assign_ds(
    st: &AppState,
    target: &target::Model,
    ds_id: i64,
    action_type: Option<&str>,
    forced_time: Option<i64>,
    maintenance: Option<&raptor_api_types::MaintenanceWindowRequest>,
    external_ref: Option<&str>,
    confirmation_required: bool,
) -> Result<AssignResult, AppError> {
    let action_type = parse_action_type(action_type)?;
    if external_ref.is_some_and(|r| r.chars().count() > EXTERNAL_REF_MAX_LEN) {
        return Err(AppError::BadRequest(format!(
            "externalRef is longer than {EXTERNAL_REF_MAX_LEN} characters"
        )));
    }
    // Validated before anything is written, so a malformed window is a 400 on
    // the assignment rather than a device that never installs.
    if let Some(w) = maintenance {
        crate::domain::maintenance::validate_assignable(w)?;
    }
    let ds = distribution_set::Entity::find_by_id(ds_id)
        .one(&st.db)
        .await?
        .ok_or(AppError::NotFound("distribution set"))?;
    if !ds.complete {
        return Err(AppError::BadRequest(
            "distribution set is incomplete".into(),
        ));
    }
    if ds.invalid {
        return Err(AppError::BadRequest(
            "distribution set has been invalidated".into(),
        ));
    }
    // A typed target only accepts distribution sets whose type is compatible.
    if let Some(tt_id) = target.type_id {
        let compatible = target_type_ds_type::Entity::find_by_id((tt_id, ds.type_id))
            .one(&st.db)
            .await?
            .is_some();
        if !compatible {
            return Err(AppError::BadRequest(
                incompatible_type_message(st, tt_id, ds.type_id).await?,
            ));
        }
    }
    if let Some(current) = active_action(&st.db, target.id).await? {
        if current.ds_id == ds.id {
            return Ok(AssignResult {
                action_id: None,
                already_assigned: true,
            });
        }
        // v1: hard-cancel the superseded action (hawkBit soft-cancels; devices tolerate both)
        let mut am: action::ActiveModel = current.clone().into();
        am.status = Set("canceled".into());
        am.active = Set(false);
        am.updated_at = Set(now_ms());
        am.update(&st.db).await?;
        st.events.clear_action(current.id);
        add_action_status(
            st,
            &current,
            "canceled",
            st.cfg.action_status_codes.canceled,
            &["superseded by new assignment".into()],
        )
        .await?;
        tracing::info!(
            controller_id = %target.controller_id,
            action_id = current.id,
            "action superseded by new assignment"
        );
    }
    // With the confirmation flow enabled, an assignment waits for confirmation
    // before becoming an active deployment — unless the target has auto-confirm
    // on or the assignment opted out (an auto-assignment's `confirmationRequired`).
    let codes = &st.cfg.action_status_codes;
    let (initial, initial_code) = if !st.cfg.ddi.confirmation_flow || !confirmation_required {
        ("running", codes.assigned)
    } else if target.auto_confirm {
        ("running", codes.auto_confirmation)
    } else {
        ("wait_for_confirmation", codes.wait_for_confirmation)
    };
    let now = now_ms();
    let a = action::ActiveModel {
        target_id: Set(target.id),
        ds_id: Set(ds.id),
        status: Set(initial.into()),
        active: Set(true),
        action_type: Set(action_type.into()),
        forced_time: Set(forced_time),
        maintenance_schedule: Set(maintenance.map(|w| w.schedule.clone())),
        maintenance_duration: Set(maintenance.map(|w| w.duration.clone())),
        maintenance_timezone: Set(maintenance.map(|w| w.timezone.clone())),
        external_ref: Set(external_ref.map(str::to_string)),
        last_status_code: Set(initial_code),
        created_at: Set(now),
        updated_at: Set(now),
        ..Default::default()
    }
    .insert(&st.db)
    .await?;
    add_action_status(st, &a, initial, initial_code, &[]).await?;
    st.metrics.action_created();
    tracing::info!(
        controller_id = %target.controller_id,
        action_id = a.id,
        ds_id = ds.id,
        action_type,
        status = initial,
        "action created"
    );

    let mut tm: target::ActiveModel = target.clone().into();
    tm.assigned_ds_id = Set(Some(ds.id));
    tm.update_status = Set("pending".into());
    tm.updated_at = Set(now);
    tm.update(&st.db).await?;
    publish_target(st, &target.controller_id);

    Ok(AssignResult {
        action_id: Some(a.id),
        already_assigned: false,
    })
}

/// Whether feedback with this `execution` terminates the action.
pub(crate) fn closes_action(execution: &str, action_type: &str) -> bool {
    matches!(execution, "closed" | "canceled")
        || (execution == "downloaded" && action_type == "downloadonly")
}

/// Quota check for a status entry a *device* is reporting: the number of
/// entries already on the action, and the number of messages in this one.
///
/// Only the DDI feedback paths go through this. raptor's own status entries —
/// "rollout stopped", "superseded by a newer assignment" — are written by
/// `add_action_status` directly and are deliberately not capped: a chatty
/// device must not be able to stop the server from recording why it cancelled
/// that device's action. hawkBit draws the same line, describing the quota as
/// what "the controller can report".
///
/// `closes_action` exempts the entry from the *count* quota. Without it a
/// device that spent its quota on progress reports could never file the
/// terminal one, stranding the action active forever — so hawkBit checks the
/// count "only for intermediate statuses" (`JpaActionManagement
/// #assertActionStatusQuota`, whose `isIntermediateStatus` excludes FINISHED
/// and ERROR; its cancel path likewise exempts CANCELED and CANCEL_REJECTED).
/// The *message* quota stays ungated, exactly as upstream leaves it.
async fn assert_feedback_quota(
    st: &AppState,
    action_id: i64,
    messages: &[String],
    closes_action: bool,
) -> Result<(), AppError> {
    let q = &st.cfg.quota;
    if !closes_action {
        let existing = action_status::Entity::find()
            .filter(action_status::Column::ActionId.eq(action_id))
            .count(&st.db)
            .await?;
        crate::domain::quota::assert_quota(
            existing,
            1,
            q.max_status_entries_per_action,
            "action status",
            &format!("action {action_id}"),
        )?;
    }
    crate::domain::quota::assert_quota(
        0,
        messages.len() as u64,
        q.max_messages_per_action_status,
        "message",
        &format!("the status entry reported for action {action_id}"),
    )
}

#[tracing::instrument(skip_all, fields(action_id = a.id, execution, finished))]
pub async fn apply_feedback(
    st: &AppState,
    t: &target::Model,
    a: &action::Model,
    execution: &str,
    finished: &str,
    code: Option<i32>,
    details: &[String],
) -> Result<(), AppError> {
    // The same set the match below closes the action on.
    let closes_action = closes_action(execution, &a.action_type);
    assert_feedback_quota(st, a.id, details, closes_action).await?;
    insert_action_status(st, a, execution, code, details).await?;
    // Any feedback — even the "history only" kinds below — proves the device
    // is still communicating, so it clears the repeated-fetch-with-no-feedback
    // diagnostic counter incremented by DDI's deploymentBase handler. Every
    // report also replaces the last status code, with `None` if it had none,
    // as hawkBit does.
    if a.deployment_fetch_count != 0 || a.last_status_code != code {
        let mut am: action::ActiveModel = a.clone().into();
        am.deployment_fetch_count = Set(0);
        am.last_status_code = Set(code);
        am.update(&st.db).await?;
    }
    match (execution, finished) {
        ("closed", "failure") => {
            set_action(st, a, "error", false).await?;
            set_target_status(st, t, None, "error").await?;
            st.metrics.action_failed();
            tracing::warn!(
                controller_id = %t.controller_id,
                action_id = a.id,
                details = details.join("; "),
                "device reported update failed"
            );
        }
        ("closed", _) => {
            set_action(st, a, "finished", false).await?;
            set_target_status(st, t, Some(a.ds_id), "in_sync").await?;
            crate::domain::version_check::request_after_success(st, t).await?;
            st.metrics.action_finished();
            tracing::info!(controller_id = %t.controller_id, action_id = a.id, "update finished");
        }
        ("canceled", _) => {
            set_action(st, a, "canceled", false).await?;
            revert_to_installed(&st.db, t).await?;
            publish_target(st, &t.controller_id);
            st.metrics.action_canceled();
            tracing::info!(controller_id = %t.controller_id, action_id = a.id, "action canceled by device");
        }
        // A downloadonly action is complete once the bytes are down: nothing is
        // installed, so the action closes as `downloaded` and `installed_ds_id`
        // is deliberately left alone (hawkBit only realigns the *assigned* DS,
        // which assign_ds already did). The target still reads as in_sync
        // because there is no pending work left for it.
        ("downloaded", _) if a.action_type == "downloadonly" => {
            set_action(st, a, "downloaded", false).await?;
            set_target_status(st, t, None, "in_sync").await?;
            st.metrics.action_finished();
            tracing::info!(controller_id = %t.controller_id, action_id = a.id, "download-only action finished");
        }
        _ => {} // proceeding/download/downloaded/resumed/scheduled/rejected: history only
    }
    // Only after the action row is final, so a notified reader sees it.
    publish_action(st, a).await;
    Ok(())
}

pub async fn apply_cancel_feedback(
    st: &AppState,
    t: &target::Model,
    a: &action::Model,
    execution: &str,
    code: Option<i32>,
    details: &[String],
) -> Result<(), AppError> {
    // `closed` settles the cancellation, `rejected` puts the action back to
    // running: both resolve it, so neither is an intermediate report.
    let resolves = matches!(execution, "closed" | "rejected");
    assert_feedback_quota(st, a.id, details, resolves).await?;
    insert_action_status(st, a, &format!("cancel_{execution}"), code, details).await?;
    if a.last_status_code != code {
        let mut am: action::ActiveModel = a.clone().into();
        am.last_status_code = Set(code);
        am.update(&st.db).await?;
    }
    match execution {
        "closed" => {
            set_action(st, a, "canceled", false).await?;
            revert_to_installed(&st.db, t).await?;
            publish_target(st, &t.controller_id);
            st.metrics.action_canceled();
            tracing::info!(controller_id = %t.controller_id, action_id = a.id, "device confirmed cancellation");
        }
        "rejected" => {
            set_action(st, a, "running", true).await?;
            tracing::info!(
                controller_id = %t.controller_id,
                action_id = a.id,
                details = details.join("; "),
                "device rejected cancellation"
            );
        }
        _ => {}
    }
    publish_action(st, a).await;
    Ok(())
}

/// Confirms a waiting action, transitioning it to `running` so the next poll
/// yields a deploymentBase link.
pub async fn confirm_action(
    st: &AppState,
    a: &action::Model,
    code: Option<i32>,
    details: &[String],
) -> Result<(), AppError> {
    if a.status != "wait_for_confirmation" {
        return Err(AppError::BadRequest(
            "action is not waiting for confirmation".into(),
        ));
    }
    insert_action_status(st, a, "confirmed", code, details).await?;
    set_last_status_code(st, a, code).await?;
    set_action(st, a, "running", true).await?;
    tracing::info!(action_id = a.id, "action confirmed");
    publish_action(st, a).await;
    Ok(())
}

/// Records a denial; the action stays in `wait_for_confirmation` (device may
/// confirm later, or an operator can cancel it). Denying a `running` action
/// revokes its earlier confirmation and puts it back to waiting (hawkBit 1.2).
pub async fn deny_action(
    st: &AppState,
    a: &action::Model,
    details: &[String],
) -> Result<(), AppError> {
    match a.status.as_str() {
        "wait_for_confirmation" => {
            add_action_status(st, a, "denied", None, details).await?;
            tracing::info!(
                action_id = a.id,
                details = details.join("; "),
                "action denied by device"
            );
        }
        "running" => {
            let mut msgs = vec!["confirmation revoked by device".to_string()];
            msgs.extend_from_slice(details);
            insert_action_status(st, a, "denied", None, &msgs).await?;
            set_action(st, a, "wait_for_confirmation", true).await?;
            tracing::info!(
                action_id = a.id,
                details = details.join("; "),
                "device revoked confirmation"
            );
            publish_action(st, a).await;
        }
        _ => {
            return Err(AppError::BadRequest(
                "action is not waiting for confirmation or running".into(),
            ));
        }
    }
    Ok(())
}

/// Confirms every waiting action for a target — used when auto-confirm is
/// activated so already-pending assignments proceed immediately.
pub async fn confirm_waiting_actions(st: &AppState, target_id: i64) -> Result<(), AppError> {
    let waiting = action::Entity::find()
        .filter(action::Column::TargetId.eq(target_id))
        .filter(action::Column::Status.eq("wait_for_confirmation"))
        .all(&st.db)
        .await?;
    for a in &waiting {
        confirm_action(
            st,
            a,
            st.cfg.action_status_codes.auto_confirmation,
            &["auto-confirmed".into()],
        )
        .await?;
    }
    Ok(())
}

async fn set_action(
    st: &AppState,
    a: &action::Model,
    status: &str,
    active: bool,
) -> Result<(), AppError> {
    let mut am: action::ActiveModel = a.clone().into();
    am.status = Set(status.into());
    am.active = Set(active);
    am.updated_at = Set(now_ms());
    am.update(&st.db).await?;
    if !active {
        st.events.clear_action(a.id);
    }
    Ok(())
}

/// Settles a target whose action was cancelled: the assignment falls back to
/// what is installed, as hawkBit does, so no stale set is left `assigned`.
pub async fn revert_to_installed<C: sea_orm::ConnectionTrait>(
    conn: &C,
    t: &target::Model,
) -> Result<(), AppError> {
    let mut tm: target::ActiveModel = t.clone().into();
    tm.assigned_ds_id = Set(t.installed_ds_id);
    tm.update_status = Set(if t.installed_ds_id.is_some() {
        "in_sync".into()
    } else {
        "registered".into()
    });
    tm.updated_at = Set(now_ms());
    tm.update(conn).await?;
    Ok(())
}

async fn set_target_status(
    st: &AppState,
    t: &target::Model,
    installed: Option<i64>,
    status: &str,
) -> Result<(), AppError> {
    let mut tm: target::ActiveModel = t.clone().into();
    if let Some(ds) = installed {
        tm.installed_ds_id = Set(Some(ds));
    }
    tm.update_status = Set(status.into());
    tm.updated_at = Set(now_ms());
    tm.update(&st.db).await?;
    if installed.is_some() {
        // Ends the old set's uptime here rather than at the next poll.
        contact(st, t.id, installed, Contact::Alive(None)).await;
    }
    publish_target(st, &t.controller_id);
    Ok(())
}

pub fn action_rest(
    a: &action::Model,
    target_cid: Option<&str>,
    base: &str,
) -> raptor_api_types::ActionRest {
    let is_cancel = matches!(a.status.as_str(), "canceling" | "canceled");
    let maintenance_window = crate::domain::maintenance::window_for(a).map(|w| {
        raptor_api_types::MaintenanceWindowRest {
            schedule: a.maintenance_schedule.clone().unwrap_or_default(),
            duration: a.maintenance_duration.clone().unwrap_or_default(),
            timezone: a.maintenance_timezone.clone().unwrap_or_default(),
            next_start_at: w.next_start_at(now_ms()),
        }
    });
    raptor_api_types::ActionRest {
        id: a.id,
        action_type: if is_cancel { "cancel" } else { "update" }.to_string(),
        status: if a.active { "pending" } else { "finished" }.to_string(),
        detail_status: a.status.clone(),
        force_type: effective_force_type(a, now_ms()).to_string(),
        force_time: a.forced_time,
        created_at: a.created_at,
        last_modified_at: a.updated_at,
        target: target_cid.map(str::to_string),
        deployment_fetch_count: a.deployment_fetch_count,
        maintenance_window,
        last_status_code: a.last_status_code,
        external_ref: a.external_ref.clone(),
        links: serde_json::json!({
            "self": {"href": format!("{base}/rest/v1/actions/{}", a.id)},
            "distributionset": {"href": format!("{base}/rest/v1/distributionsets/{}", a.ds_id)}
        }),
    }
}
