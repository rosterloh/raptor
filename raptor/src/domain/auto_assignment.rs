//! Auto-assignment (hawkBit 1.2.0 `AutoAssignment`): a FIQL query and a
//! distribution set assigned to every matching target — including targets
//! that register or change attributes later — with an approval gate and a
//! start/pause/resume lifecycle. A target filter's `autoAssignDS` is an
//! auto-assignment linked back to the filter by `target_filter_id`.
//!
//! Assignment is deliberately non-disruptive: it never supersedes a target's
//! in-flight action and never re-assigns a DS the target already has, or has
//! ever had, an action for (so a cancelled auto-assignment stays cancelled).

use crate::api::mgmt::targets::condition;
use crate::domain::deployment::{active_action, assign_ds};
use crate::domain::rollout::ApprovalDecision;
use crate::entity::{action, auto_assignment, distribution_set, target, target_filter};
use crate::error::AppError;
use crate::metrics::{SWEEP_SKIP_AUTO_ASSIGN_FILTER, SWEEP_SKIP_AUTO_ASSIGN_TARGET};
use crate::state::AppState;
use crate::util::now_ms;
use raptor_api_types::AutoAssignmentCreate;
use sea_orm::sea_query::{Query, SimpleExpr};
use sea_orm::{
    ActiveModelTrait, ActiveValue::Set, ColumnTrait, Condition, ConnectionTrait, EntityTrait,
    ModelTrait, QueryFilter, QueryOrder,
};

pub const WAITING_FOR_APPROVAL: &str = "waiting_for_approval";
pub const APPROVAL_DENIED: &str = "approval_denied";
pub const READY: &str = "ready";
pub const PAUSED: &str = "paused";
pub const RUNNING: &str = "running";

/// hawkBit's `AutoAssignment.ALLOWED_ACTION_TYPES`.
const ACTION_TYPES: [&str; 3] = ["forced", "soft", "downloadonly"];

/// hawkBit's `Action.WEIGHT_MIN`/`WEIGHT_MAX`.
const WEIGHT_RANGE: std::ops::RangeInclusive<i32> = 0..=1000;

/// Targets with no action (any status) for `ds_id`, like hawkBit's
/// `hasNotDistributionSetInActions`.
fn never_had_ds(ds_id: i64) -> SimpleExpr {
    target::Column::Id.not_in_subquery(
        Query::select()
            .column(action::Column::TargetId)
            .from(action::Entity)
            .and_where(action::Column::DsId.eq(ds_id))
            .to_owned(),
    )
}

/// Targets without an active action, as one subquery rather than an
/// `active_action` lookup per target (#201).
fn no_active_action() -> SimpleExpr {
    target::Column::Id.not_in_subquery(
        Query::select()
            .column(action::Column::TargetId)
            .from(action::Entity)
            .and_where(action::Column::Active.eq(true))
            .to_owned(),
    )
}

/// `assigned_ds_id IS DISTINCT FROM ds_id`, spelled so SQLite and Postgres
/// both accept it.
fn not_on_ds(ds_id: i64) -> Condition {
    Condition::any()
        .add(target::Column::AssignedDsId.is_null())
        .add(target::Column::AssignedDsId.ne(ds_id))
}

/// Assigns the auto-assignment's DS to `target` unless it already has that DS
/// assigned or has an active action (auto-assignment must not disturb an
/// in-flight deployment).
///
/// A target that cannot take the DS (typically an incompatible target type) is
/// logged and skipped: every caller — the sweep, a device's own poll, creating
/// the auto-assignment — would otherwise fail on account of that one target (#148).
async fn maybe_assign(
    st: &AppState,
    target: &target::Model,
    aa: &auto_assignment::Model,
) -> Result<(), AppError> {
    if target.assigned_ds_id == Some(aa.ds_id) {
        return Ok(());
    }
    if active_action(&st.db, target.id).await?.is_some() {
        return Ok(());
    }
    // Auto-assignment carries no maintenance window: hawkBit's own
    // Management API has no such field on auto-assignment to be at parity
    // with (verified against MgmtTargetFilterQuery and its request body — see #116).
    let res = assign_ds(
        st,
        target,
        aa.ds_id,
        Some(&aa.action_type),
        None,
        None,
        None,
        aa.confirmation_required,
    )
    .await;
    match res {
        Err(e) if !e.is_infrastructure() => {
            tracing::warn!(
                error = ?e,
                target_id = target.id,
                ds_id = aa.ds_id,
                "auto-assignment skipped a target that cannot take the distribution set"
            );
            st.metrics.sweep_skipped(SWEEP_SKIP_AUTO_ASSIGN_TARGET);
        }
        r => {
            r?;
        }
    }
    Ok(())
}

/// Loads the auto-assign DS, returning it only if it is complete (an
/// incomplete DS cannot be assigned, so we skip rather than error the sweep).
async fn assignable_ds(
    st: &AppState,
    ds_id: i64,
) -> Result<Option<distribution_set::Model>, AppError> {
    Ok(distribution_set::Entity::find_by_id(ds_id)
        .one(&st.db)
        .await?
        .filter(|ds| ds.complete))
}

/// Runs one auto-assignment against every currently matching target.
pub async fn run_auto_assign(st: &AppState, aa: &auto_assignment::Model) -> Result<(), AppError> {
    if assignable_ds(st, aa.ds_id).await?.is_none() {
        return Ok(());
    }
    let cond = condition(&aa.query)?;
    let targets = target::Entity::find()
        .filter(cond)
        .filter(never_had_ds(aa.ds_id))
        .filter(not_on_ds(aa.ds_id))
        .filter(no_active_action())
        .order_by_asc(target::Column::Id)
        .all(&st.db)
        .await?;
    // maybe_assign re-checks each target, so one that starts a deployment
    // mid-sweep is still left alone.
    for t in targets {
        maybe_assign(st, &t, aa).await?;
    }
    Ok(())
}

/// The auto-assignments the sweep acts on, in id order: `ready` and `running`,
/// like hawkBit's `activeAutoAssignment`.
async fn active(st: &AppState) -> Result<Vec<auto_assignment::Model>, AppError> {
    Ok(auto_assignment::Entity::find()
        .filter(auto_assignment::Column::Status.is_in([READY, RUNNING]))
        .order_by_asc(auto_assignment::Column::Id)
        .all(&st.db)
        .await?)
}

/// Starts a `ready` auto-assignment once its `startAt` has passed, as hawkBit's
/// handler does. `None` when it is not (yet) running.
async fn activate(
    st: &AppState,
    aa: auto_assignment::Model,
) -> Result<Option<auto_assignment::Model>, AppError> {
    match aa.status.as_str() {
        RUNNING => Ok(Some(aa)),
        READY if aa.start_at.is_none_or(|t| t <= now_ms()) => {
            Ok(Some(set_status(st, aa, RUNNING).await?))
        }
        _ => Ok(None),
    }
}

/// Periodic sweep over every active auto-assignment. Shared with the rollout
/// evaluator's background task.
pub async fn auto_assign_all(st: &AppState) -> Result<(), AppError> {
    for aa in active(st).await? {
        let id = aa.id;
        let Some(aa) = activate(st, aa).await? else {
            continue;
        };
        // One broken auto-assignment (say, a stored query that no longer
        // compiles) must not starve the ones behind it (#148).
        match run_auto_assign(st, &aa).await {
            Err(e) if !e.is_infrastructure() => {
                tracing::warn!(error = ?e, auto_assignment_id = id, "auto-assignment skipped");
                st.metrics.sweep_skipped(SWEEP_SKIP_AUTO_ASSIGN_FILTER);
            }
            r => r?,
        }
    }
    Ok(())
}

/// Evaluates every active auto-assignment against a single target (usually
/// one that just registered or changed attributes), so the DS lands without
/// waiting for the periodic sweep.
pub async fn auto_assign_for_target(st: &AppState, target: &target::Model) -> Result<(), AppError> {
    for aa in active(st).await? {
        let Some(aa) = activate(st, aa).await? else {
            continue;
        };
        // The stored query was validated at create time; if it somehow no
        // longer compiles (e.g. a field map changed), skip rather than fail the poll.
        let Ok(cond) = condition(&aa.query) else {
            continue;
        };
        let matched = target::Entity::find()
            .filter(cond)
            .filter(never_had_ds(aa.ds_id))
            .filter(target::Column::Id.eq(target.id))
            .one(&st.db)
            .await?
            .is_some();
        if matched && assignable_ds(st, aa.ds_id).await?.is_some() {
            maybe_assign(st, target, &aa).await?;
        }
    }
    Ok(())
}

async fn set_status(
    st: &AppState,
    aa: auto_assignment::Model,
    status: &str,
) -> Result<auto_assignment::Model, AppError> {
    let mut am: auto_assignment::ActiveModel = aa.into();
    am.status = Set(status.into());
    am.updated_at = Set(now_ms());
    Ok(am.update(&st.db).await?)
}

/// `409` from the wrong status, as hawkBit's `AutoAssignmentIllegalStateException`.
fn require(aa: &auto_assignment::Model, from: &str, op: &str) -> Result<(), AppError> {
    if aa.status == from {
        Ok(())
    } else {
        Err(AppError::Conflict(format!(
            "cannot {op} auto-assignment in status {}",
            aa.status
        )))
    }
}

/// `start` (`ready` → `running`), `pause` (`running` → `paused`) or `resume`
/// (`paused` → `running`). The sweep does the assigning.
pub async fn transition(
    st: &AppState,
    aa: auto_assignment::Model,
    op: &str,
) -> Result<auto_assignment::Model, AppError> {
    let (from, to) = match op {
        "start" => (READY, RUNNING),
        "pause" => (RUNNING, PAUSED),
        "resume" => (PAUSED, RUNNING),
        _ => return Err(AppError::BadRequest(format!("unknown operation {op}"))),
    };
    require(&aa, from, op)?;
    set_status(st, aa, to).await
}

/// Approve (→ `ready`) or deny (→ `approval_denied`, terminal) an
/// auto-assignment waiting for approval, as hawkBit's `approveOrDeny0`.
pub async fn decide_approval(
    st: &AppState,
    aa: auto_assignment::Model,
    decision: ApprovalDecision,
    decided_by: String,
    remark: Option<String>,
) -> Result<auto_assignment::Model, AppError> {
    let op = match decision {
        ApprovalDecision::Approved => "approve",
        ApprovalDecision::Denied => "deny",
    };
    require(&aa, WAITING_FOR_APPROVAL, op)?;
    let status = match decision {
        ApprovalDecision::Approved => READY,
        ApprovalDecision::Denied => APPROVAL_DENIED,
    };
    let mut am: auto_assignment::ActiveModel = aa.into();
    am.status = Set(status.into());
    am.approval_decided_by = Set(Some(decided_by));
    am.approval_remark = Set(remark);
    am.updated_at = Set(now_ms());
    Ok(am.update(&st.db).await?)
}

pub async fn find(st: &AppState, id: i64) -> Result<auto_assignment::Model, AppError> {
    auto_assignment::Entity::find_by_id(id)
        .one(&st.db)
        .await?
        .ok_or(AppError::NotFound("auto assignment"))
}

/// `409` when another auto-assignment (not `except`) already has `name`.
async fn ensure_name_free(st: &AppState, name: &str, except: Option<i64>) -> Result<(), AppError> {
    let clash = auto_assignment::Entity::find()
        .filter(auto_assignment::Column::Name.eq(name))
        .one(&st.db)
        .await?
        .is_some_and(|o| Some(o.id) != except);
    if clash {
        return Err(AppError::Conflict(format!(
            "auto assignment {name} already exists"
        )));
    }
    Ok(())
}

/// Validates a create request and builds the row, writing nothing. `replacing`
/// is an auto-assignment about to be deleted, whose name may be reused.
async fn prepare(
    st: &AppState,
    req: &AutoAssignmentCreate,
    target_filter_id: Option<i64>,
    replacing: Option<i64>,
) -> Result<auto_assignment::ActiveModel, AppError> {
    condition(&req.target_filter_query)?;
    let action_type = match req.action_type.as_deref() {
        None => "forced",
        Some(t) => ACTION_TYPES.into_iter().find(|k| *k == t).ok_or_else(|| {
            AppError::BadRequest(format!(
                "unsupported auto-assignment action type {t:?}; expected one of {}",
                ACTION_TYPES.join(", ")
            ))
        })?,
    };
    if let Some(w) = req.weight
        && !WEIGHT_RANGE.contains(&w)
    {
        return Err(AppError::BadRequest(format!(
            "weight {w} is outside {}..={}",
            WEIGHT_RANGE.start(),
            WEIGHT_RANGE.end()
        )));
    }
    let ds = distribution_set::Entity::find_by_id(req.distribution_set_id)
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
    ensure_name_free(st, &req.name, replacing).await?;
    let status = if st.cfg.auto_assignment_approval_enabled {
        WAITING_FOR_APPROVAL
    } else {
        READY
    };
    let now = now_ms();
    Ok(auto_assignment::ActiveModel {
        name: Set(req.name.clone()),
        description: Set(req.description.clone()),
        query: Set(req.target_filter_query.clone()),
        ds_id: Set(ds.id),
        action_type: Set(action_type.into()),
        weight: Set(req.weight),
        confirmation_required: Set(req
            .confirmation_required
            .unwrap_or(st.cfg.ddi.confirmation_flow)),
        start_at: Set(req.start_at),
        status: Set(status.into()),
        target_filter_id: Set(target_filter_id),
        created_at: Set(now),
        updated_at: Set(now),
        ..Default::default()
    })
}

/// Inserts a prepared auto-assignment and, if it is `ready` and due, starts it
/// and assigns it to the targets matching now (raptor's `autoAssignDS`
/// behaviour; hawkBit leaves this to its next scheduler run).
async fn insert_and_run(
    st: &AppState,
    am: auto_assignment::ActiveModel,
) -> Result<auto_assignment::Model, AppError> {
    let aa = am.insert(&st.db).await?;
    match activate(st, aa.clone()).await? {
        Some(running) => {
            run_auto_assign(st, &running).await?;
            Ok(running)
        }
        None => Ok(aa),
    }
}

/// `POST /rest/v1/autoassignments`.
pub async fn create(
    st: &AppState,
    req: &AutoAssignmentCreate,
) -> Result<auto_assignment::Model, AppError> {
    let am = prepare(st, req, None, None).await?;
    insert_and_run(st, am).await
}

/// `PUT /rest/v1/autoassignments/{id}`: name and description only.
pub async fn update(
    st: &AppState,
    aa: auto_assignment::Model,
    name: Option<String>,
    description: Option<String>,
) -> Result<auto_assignment::Model, AppError> {
    if let Some(n) = &name {
        ensure_name_free(st, n, Some(aa.id)).await?;
    }
    let mut am: auto_assignment::ActiveModel = aa.into();
    if let Some(n) = name {
        am.name = Set(n);
    }
    if let Some(d) = description {
        am.description = Set(Some(d));
    }
    am.updated_at = Set(now_ms());
    Ok(am.update(&st.db).await?)
}

pub async fn delete(st: &AppState, aa: auto_assignment::Model) -> Result<(), AppError> {
    aa.delete(&st.db).await?;
    Ok(())
}

/// Deletes every auto-assignment of `ds_id` (hawkBit's
/// `cancelAutoAssignmentForDistributionSet`), on invalidation or delete.
pub async fn delete_for_ds<C: ConnectionTrait>(db: &C, ds_id: i64) -> Result<(), AppError> {
    auto_assignment::Entity::delete_many()
        .filter(auto_assignment::Column::DsId.eq(ds_id))
        .exec(db)
        .await?;
    Ok(())
}

/// The auto-assignment a target filter's `autoAssignDS` points at.
pub async fn linked(
    st: &AppState,
    filter_id: i64,
) -> Result<Option<auto_assignment::Model>, AppError> {
    Ok(auto_assignment::Entity::find()
        .filter(auto_assignment::Column::TargetFilterId.eq(filter_id))
        .one(&st.db)
        .await?)
}

/// [`linked`] for a page of filters, keyed by filter id.
pub async fn linked_many(
    st: &AppState,
    filter_ids: Vec<i64>,
) -> Result<std::collections::HashMap<i64, auto_assignment::Model>, AppError> {
    Ok(auto_assignment::Entity::find()
        .filter(auto_assignment::Column::TargetFilterId.is_in(filter_ids))
        .all(&st.db)
        .await?
        .into_iter()
        .filter_map(|a| a.target_filter_id.map(|f| (f, a)))
        .collect())
}

/// `POST targetfilters/{id}/autoAssignDS`: replaces the filter's
/// auto-assignment with one named after it, using its query (hawkBit's
/// `createLinkedAutoAssignment`).
pub async fn replace_for_filter(
    st: &AppState,
    filter: &target_filter::Model,
    ds_id: i64,
    action_type: &str,
) -> Result<auto_assignment::Model, AppError> {
    let old = linked(st, filter.id).await?;
    let req = AutoAssignmentCreate {
        name: filter.name.clone(),
        description: None,
        target_filter_query: filter.query.clone(),
        distribution_set_id: ds_id,
        start_at: None,
        action_type: Some(action_type.into()),
        weight: None,
        confirmation_required: None,
    };
    let am = prepare(st, &req, Some(filter.id), old.as_ref().map(|o| o.id)).await?;
    if let Some(o) = old {
        o.delete(&st.db).await?;
    }
    insert_and_run(st, am).await
}

/// Refuses a filter rename that its linked auto-assignment could not follow.
/// Called before the filter is written.
pub async fn check_filter_rename(
    st: &AppState,
    filter_id: i64,
    new_name: &str,
) -> Result<(), AppError> {
    match linked(st, filter_id).await? {
        Some(aa) if aa.name != new_name => ensure_name_free(st, new_name, Some(aa.id)).await,
        _ => Ok(()),
    }
}

/// Carries a filter update over to its auto-assignment, after the filter is
/// written, as hawkBit's `updateAutoAssignment`: a changed query deletes and
/// re-creates it (fresh id, initial status, approval again if enabled); a
/// rename alone renames it in place; anything else leaves it untouched.
pub async fn follow_filter_update(
    st: &AppState,
    old: &target_filter::Model,
    new: &target_filter::Model,
) -> Result<(), AppError> {
    let Some(aa) = linked(st, new.id).await? else {
        return Ok(());
    };
    if new.query != old.query {
        let req = AutoAssignmentCreate {
            name: if new.name != old.name {
                new.name.clone()
            } else {
                aa.name.clone()
            },
            description: aa.description.clone(),
            target_filter_query: new.query.clone(),
            distribution_set_id: aa.ds_id,
            start_at: aa.start_at,
            action_type: Some(aa.action_type.clone()),
            weight: aa.weight,
            confirmation_required: Some(aa.confirmation_required),
        };
        let am = prepare(st, &req, Some(new.id), Some(aa.id)).await?;
        aa.delete(&st.db).await?;
        insert_and_run(st, am).await?;
    } else if new.name != old.name && aa.name != new.name {
        update(st, aa, Some(new.name.clone()), None).await?;
    }
    Ok(())
}

/// Deletes a filter's auto-assignment along with it.
pub async fn delete_for_filter(st: &AppState, filter_id: i64) -> Result<(), AppError> {
    auto_assignment::Entity::delete_many()
        .filter(auto_assignment::Column::TargetFilterId.eq(filter_id))
        .exec(&st.db)
        .await?;
    Ok(())
}
