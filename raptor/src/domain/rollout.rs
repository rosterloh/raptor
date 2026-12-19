//! Rollout lifecycle: creating groups from a target-filter query, starting
//! the first group, and the success/error-threshold evaluation that advances
//! or pauses subsequent groups, plus the stop operation. `evaluate_rollouts`
//! is the entry point called by the background sweep in `main`.

use crate::entity::{
    action, distribution_set, rollout, rollout_group, rollout_target_group, target,
};
use crate::error::AppError;
use crate::events::Event;
use crate::metrics::{SWEEP_SKIP_ROLLOUT, SWEEP_SKIP_ROLLOUT_TARGET};
use crate::state::AppState;
use crate::util::now_ms;
pub(crate) use raptor_api_types::RolloutTargetsPerStatus as TargetsPerStatus;
use raptor_api_types::{RolloutCreate, RolloutEvent};
use sea_orm::{
    ActiveModelTrait, ActiveValue::Set, ColumnTrait, EntityTrait, ModelTrait, PaginatorTrait,
    QueryFilter, QueryOrder, QuerySelect, TransactionTrait,
};
use std::collections::{HashMap, HashSet};

fn parse_percent(expr: &str) -> Result<i64, AppError> {
    expr.parse::<i64>()
        .ok()
        .filter(|v| (0..=100).contains(v))
        .ok_or_else(|| AppError::BadRequest(format!("invalid threshold expression: {expr}")))
}

pub(crate) fn publish_rollout(st: &AppState, rollout_id: i64) {
    st.events
        .publish(Event::Rollout(RolloutEvent { rollout_id }));
}

pub async fn create_rollout(
    st: &AppState,
    req: &RolloutCreate,
) -> Result<rollout::Model, AppError> {
    let ds = distribution_set::Entity::find_by_id(req.distribution_set_id)
        .one(&st.db)
        .await?
        .ok_or(AppError::NotFound("distribution set"))?;
    if !ds.complete {
        return Err(AppError::BadRequest(
            "distribution set is incomplete".into(),
        ));
    }
    if req.amount_groups < 0 {
        return Err(AppError::BadRequest("amountGroups must be >= 0".into()));
    }
    // hawkBit's "pure dynamic" rollout: no static groups, only dynamic ones
    // from the template, so it can be staged before any device matches.
    let pure_dynamic = req.amount_groups == 0;
    if pure_dynamic && req.dynamic_group_template.is_none() {
        return Err(AppError::BadRequest(
            "When amount of groups is 0, the rollouts shall be dynamic and a dynamic group template must be provided".into(),
        ));
    }
    // Mirrors hawkBit's "Dynamic group template is only allowed for dynamic
    // rollouts": a template on a static rollout would otherwise be accepted
    // and silently ignored, which is the worst of the three outcomes.
    if req.dynamic_group_template.is_some() && !req.dynamic {
        return Err(AppError::BadRequest(
            "dynamicGroupTemplate is only allowed when dynamic is true".into(),
        ));
    }
    let template_count = req
        .dynamic_group_template
        .as_ref()
        .and_then(|t| t.target_count);
    if let Some(n) = template_count
        && n < 1
    {
        return Err(AppError::BadRequest(
            "dynamicGroupTemplate.targetCount must be >= 1".into(),
        ));
    }
    // There is no last static group to size the dynamic ones from. hawkBit
    // fails with a 500 here; a 400 is the deliberate difference.
    if pure_dynamic && template_count.is_none() {
        return Err(AppError::BadRequest(
            "dynamicGroupTemplate.targetCount is required when amountGroups is 0".into(),
        ));
    }
    // A dynamic rollout carries a trailing group from the start, so it is one
    // group larger than it asked for.
    let groups_created = req.amount_groups + i64::from(req.dynamic);
    crate::domain::quota::assert_quota(
        0,
        groups_created as u64,
        st.cfg.quota.max_rollout_groups_per_rollout,
        "group",
        &format!("rollout {}", req.name),
    )?;

    let cond = crate::api::mgmt::targets::condition(&req.target_filter_query)?;
    let targets = if pure_dynamic {
        Vec::new()
    } else {
        target::Entity::find()
            .filter(cond)
            .order_by_asc(target::Column::Id)
            .all(&st.db)
            .await?
    };
    if targets.is_empty() && !pure_dynamic {
        return Err(AppError::BadRequest(
            "target filter matches no targets".into(),
        ));
    }

    let action_type = crate::domain::deployment::parse_action_type(req.rollout_type.as_deref())?;
    let success_threshold = parse_percent(&req.success_condition.expression)?;
    let error_threshold = match &req.error_condition {
        Some(c) => parse_percent(&c.expression)?,
        None => 101, // never triggers
    };

    // Checked once on the largest group rather than per chunk: `chunks` makes
    // every group `per_group` except a possibly smaller last one. Computed here,
    // with the rest of the validation, so nothing is written before it passes.
    let per_group = targets
        .len()
        .div_ceil(req.amount_groups.max(1) as usize)
        .max(1);
    crate::domain::quota::assert_quota(
        0,
        per_group as u64,
        st.cfg.quota.max_targets_per_rollout_group,
        "target",
        &format!("each group of rollout {}", req.name),
    )?;

    // hawkBit gates a new rollout behind an operator decision when the tenant's
    // `rollout.approval.enabled` flag is set; otherwise it is startable at once.
    let initial_status = if st.cfg.rollout_approval_enabled {
        "waiting_for_approval"
    } else {
        "ready"
    };

    let txn = st.db.begin().await?;
    let now = now_ms();
    let r = rollout::ActiveModel {
        name: Set(req.name.clone()),
        description: Set(req.description.clone()),
        ds_id: Set(ds.id),
        target_filter: Set(req.target_filter_query.clone()),
        status: Set(initial_status.into()),
        action_type: Set(action_type.into()),
        forced_time: Set(req.forcetime),
        total_targets: Set(targets.len() as i64),
        group_count: Set(groups_created),
        success_threshold: Set(success_threshold),
        error_threshold: Set(error_threshold),
        created_at: Set(now),
        updated_at: Set(now),
        dynamic: Set(req.dynamic),
        // Capacity of every dynamic group this rollout will append: the
        // template's count, else the size of the last static group, which is
        // how hawkBit seeds the first one.
        dynamic_group_size: Set(req
            .dynamic
            .then(|| template_count.unwrap_or(per_group as i64).max(1))),
        ..Default::default()
    }
    .insert(&txn)
    .await?;

    let mut next_index = 0;
    for (idx, chunk) in targets.chunks(per_group).enumerate() {
        let g = rollout_group::ActiveModel {
            rollout_id: Set(r.id),
            name: Set(format!("group-{}", idx + 1)),
            order_index: Set(idx as i64),
            status: Set("ready".into()),
            total_targets: Set(chunk.len() as i64),
            success_threshold: Set(success_threshold),
            error_threshold: Set(error_threshold),
            created_at: Set(now),
            updated_at: Set(now),
            ..Default::default()
        }
        .insert(&txn)
        .await?;
        for t in chunk {
            rollout_target_group::ActiveModel {
                rollout_group_id: Set(g.id),
                target_id: Set(t.id),
                ..Default::default()
            }
            .insert(&txn)
            .await?;
        }
        next_index = idx as i64 + 1;
    }

    // The trailing group is created up front rather than when the static
    // groups run out, so `start_rollout` and the evaluator's "advance to the
    // next group" path need no notion of dynamics at all.
    if req.dynamic {
        let suffix = req
            .dynamic_group_template
            .as_ref()
            .and_then(|t| t.name_suffix.clone())
            .unwrap_or_default();
        dynamic_group(&txn, &r, next_index, &suffix).await?;
    }

    txn.commit().await?;
    publish_rollout(st, r.id);
    Ok(r)
}

/// Appends an empty dynamic group at `order_index`, ready to be scheduled when
/// its turn comes. Named `group-<n><suffix>` so the suffix chosen at creation
/// time carries to every later group without being stored.
async fn dynamic_group<C: sea_orm::ConnectionTrait>(
    db: &C,
    r: &rollout::Model,
    order_index: i64,
    name_suffix: &str,
) -> Result<rollout_group::Model, AppError> {
    let now = now_ms();
    Ok(rollout_group::ActiveModel {
        rollout_id: Set(r.id),
        name: Set(format!("group-{}{name_suffix}", order_index + 1)),
        order_index: Set(order_index),
        status: Set("ready".into()),
        total_targets: Set(0),
        success_threshold: Set(r.success_threshold),
        error_threshold: Set(r.error_threshold),
        created_at: Set(now),
        updated_at: Set(now),
        dynamic: Set(true),
        ..Default::default()
    }
    .insert(db)
    .await?)
}

async fn schedule_group(st: &AppState, group: &rollout_group::Model) -> Result<(), AppError> {
    let r = rollout::Entity::find_by_id(group.rollout_id)
        .one(&st.db)
        .await?
        .ok_or(AppError::NotFound("rollout"))?;
    let members = rollout_target_group::Entity::find()
        .filter(rollout_target_group::Column::RolloutGroupId.eq(group.id))
        .all(&st.db)
        .await?;
    // A member that cannot take the set is logged and skipped, as in the
    // dynamic fill. Failing here instead would leave the group unscheduled
    // after the one before it had already finished, so the rollout would sit
    // in `running` with no running group, never advancing (#148).
    for m in members {
        let t = target::Entity::find_by_id(m.target_id)
            .one(&st.db)
            .await?
            .ok_or(AppError::NotFound("target"))?;
        match schedule_target(st, &r, group, &t).await {
            Err(e) if !e.is_infrastructure() => {
                tracing::warn!(
                    error = ?e,
                    rollout_id = r.id,
                    target_id = t.id,
                    "could not deploy to rollout group member"
                );
                st.metrics.sweep_skipped(SWEEP_SKIP_ROLLOUT_TARGET);
            }
            res => res?,
        }
    }
    let mut gm: rollout_group::ActiveModel = group.clone().into();
    gm.status = Set("running".into());
    gm.updated_at = Set(now_ms());
    gm.update(&st.db).await?;
    tracing::info!(rollout_id = r.id, group = %group.name, "rollout group started");
    Ok(())
}

/// Deploys the rollout's distribution set to one target and stamps the
/// resulting action with the rollout and group it came from.
///
/// Shared by the initial scheduling of a group and by the dynamic fill, so a
/// target absorbed mid-flight is deployed to on exactly the same terms as one
/// that was a member from the start.
async fn schedule_target(
    st: &AppState,
    r: &rollout::Model,
    group: &rollout_group::Model,
    t: &target::Model,
) -> Result<(), AppError> {
    // Rollouts carry no maintenance window: hawkBit's own Management API
    // has no maintenanceWindow field on rollout creation to be at parity
    // with (verified against MgmtRolloutRestRequestBodyPost/Put and
    // AbstractMgmtRolloutConditionsEntity — see #116).
    let res = crate::domain::deployment::assign_ds(
        st,
        t,
        r.ds_id,
        Some(&r.action_type),
        r.forced_time,
        None,
        None,
        true,
    )
    .await?;
    if let Some(action_id) = res.action_id {
        let a = action::Entity::find_by_id(action_id)
            .one(&st.db)
            .await?
            .ok_or(AppError::NotFound("action"))?;
        let mut am: action::ActiveModel = a.into();
        am.rollout_id = Set(Some(r.id));
        am.rollout_group_id = Set(Some(group.id));
        let a = am.update(&st.db).await?;
        // assign_ds already announced this action, before it had a rollout id.
        st.events
            .publish(Event::Action(raptor_api_types::ActionEvent {
                controller_id: t.controller_id.clone(),
                action_id: a.id,
                rollout_id: a.rollout_id,
            }));
    }
    Ok(())
}

/// An operator's verdict on a rollout waiting for approval (hawkBit's
/// `Rollout.ApprovalDecision`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApprovalDecision {
    Approved,
    Denied,
}

/// Records an approve/deny decision on a rollout in `waiting_for_approval`.
///
/// Approval takes the rollout to `ready` — the same state a rollout is created
/// in when the approval gate is off — so everything downstream (`start`, the
/// evaluator, the target counters) needs no notion of approval at all. Denial
/// is terminal: `approval_denied` is not a startable status, and nothing
/// transitions out of it, so a denied rollout can only be deleted. That
/// matches hawkBit, which likewise offers no "undeny" and expects the operator
/// to create a fresh rollout.
///
/// `remark` is optional and only overwrites a previous note when given,
/// mirroring hawkBit's `approveOrDeny0`.
pub async fn decide_approval(
    st: &AppState,
    r: rollout::Model,
    decision: ApprovalDecision,
    decided_by: String,
    remark: Option<String>,
) -> Result<rollout::Model, AppError> {
    if r.status != "waiting_for_approval" {
        return Err(AppError::BadRequest(format!(
            "cannot approve or deny rollout in status {}",
            r.status
        )));
    }
    let status = match decision {
        ApprovalDecision::Approved => "ready",
        ApprovalDecision::Denied => "approval_denied",
    };
    let mut rm: rollout::ActiveModel = r.into();
    rm.status = Set(status.into());
    rm.approval_decided_by = Set(Some(decided_by));
    if let Some(remark) = remark {
        rm.approval_remark = Set(Some(remark));
    }
    rm.updated_at = Set(now_ms());
    let r = rm.update(&st.db).await?;
    publish_rollout(st, r.id);
    Ok(r)
}

pub async fn start_rollout(st: &AppState, r: rollout::Model) -> Result<rollout::Model, AppError> {
    if r.status != "ready" {
        return Err(AppError::BadRequest(format!(
            "cannot start rollout in status {}",
            r.status
        )));
    }
    let mut rm: rollout::ActiveModel = r.into();
    rm.status = Set("running".into());
    rm.updated_at = Set(now_ms());
    let r = rm.update(&st.db).await?;

    let first = rollout_group::Entity::find()
        .filter(rollout_group::Column::RolloutId.eq(r.id))
        .order_by_asc(rollout_group::Column::OrderIndex)
        .one(&st.db)
        .await?
        .ok_or(AppError::NotFound("rollout group"))?;
    schedule_group(st, &first).await?;
    publish_rollout(st, r.id);
    Ok(r)
}

pub async fn pause_rollout(st: &AppState, r: rollout::Model) -> Result<rollout::Model, AppError> {
    if r.status != "running" {
        return Err(AppError::BadRequest(format!(
            "cannot pause rollout in status {}",
            r.status
        )));
    }
    let mut rm: rollout::ActiveModel = r.into();
    rm.status = Set("paused".into());
    rm.updated_at = Set(now_ms());
    let r = rm.update(&st.db).await?;
    publish_rollout(st, r.id);
    Ok(r)
}

pub async fn resume_rollout(st: &AppState, r: rollout::Model) -> Result<rollout::Model, AppError> {
    if r.status != "paused" {
        return Err(AppError::BadRequest(format!(
            "cannot resume rollout in status {}",
            r.status
        )));
    }
    let mut rm: rollout::ActiveModel = r.into();
    rm.status = Set("running".into());
    rm.updated_at = Set(now_ms());
    let r = rm.update(&st.db).await?;
    publish_rollout(st, r.id);
    evaluate_rollout(st, &r).await?;
    Ok(r)
}

/// Stops a rollout: soft-cancels the actions it issued and takes the rollout to
/// the terminal `stopped` status. This is the "abort this bad update now" lever
/// — unlike `pause_rollout`, which leaves already-issued actions running, and
/// unlike `delete_rollout`, which destroys the record an operator needs for the
/// post-mortem.
///
/// Stoppable from any status that is not already terminal or draining, matching
/// hawkBit's own `ROLLOUT_STATUS_STOPPABLE`. That includes the pre-start states:
/// a rollout that was never started has nothing to cancel, but stopping it is
/// how an operator retires it while keeping the record — the alternative is
/// deleting it, which throws that record away.
///
/// hawkBit models this as `STOPPING` -> `STOPPED`: the rollout sits in
/// `stopping` while the cancellations propagate to devices over DDI, and
/// reaches `stopped` once none of its actions is active any more.
/// `evaluate_rollouts` performs that second transition on each sweep.
///
/// Cancellation is soft: actions go to `canceling` and are served to the device
/// as `cancelAction`, so a device that has already downloaded can stop cleanly
/// and report the outcome back. `delete_rollout` hard-cancels instead, because
/// it is removing the very record that feedback would attach to.
pub async fn stop_rollout(st: &AppState, r: rollout::Model) -> Result<rollout::Model, AppError> {
    if !matches!(
        r.status.as_str(),
        "ready" | "waiting_for_approval" | "approval_denied" | "running" | "paused"
    ) {
        return Err(AppError::BadRequest(format!(
            "cannot stop rollout in status {}",
            r.status
        )));
    }

    // Actions already in `canceling` are left alone: re-issuing the cancel would
    // add a duplicate status entry without changing what the device is told.
    let actions = action::Entity::find()
        .filter(action::Column::RolloutId.eq(r.id))
        .filter(action::Column::Active.eq(true))
        .filter(action::Column::Status.ne("canceling"))
        .all(&st.db)
        .await?;
    for a in actions {
        let mut am: action::ActiveModel = a.clone().into();
        am.status = Set("canceling".into());
        am.updated_at = Set(now_ms());
        am.update(&st.db).await?;
        crate::domain::deployment::add_action_status(
            st,
            &a,
            "canceling",
            st.cfg.action_status_codes.canceling,
            &["rollout stopped".into()],
        )
        .await?;
    }

    // Groups that never ran, or were mid-flight, are stopped with the rollout.
    // Groups that already finished keep their outcome.
    for g in rollout_group::Entity::find()
        .filter(rollout_group::Column::RolloutId.eq(r.id))
        .filter(rollout_group::Column::Status.ne("finished"))
        .all(&st.db)
        .await?
    {
        let mut gm: rollout_group::ActiveModel = g.into();
        gm.status = Set("stopped".into());
        gm.updated_at = Set(now_ms());
        gm.update(&st.db).await?;
    }

    let mut rm: rollout::ActiveModel = r.into();
    rm.status = Set("stopping".into());
    rm.updated_at = Set(now_ms());
    let r = rm.update(&st.db).await?;

    publish_rollout(st, r.id);
    // A rollout with nothing in flight (never started, or every device already
    // done) settles now rather than waiting for the next evaluator sweep.
    settle_stopping(st, r).await
}

/// `stopping` -> `stopped`, once no action the rollout issued is still active.
/// Devices leave `canceling` by reporting cancel feedback over DDI (or by being
/// force-canceled), so this is driven by the evaluator rather than by a timer.
async fn settle_stopping(st: &AppState, r: rollout::Model) -> Result<rollout::Model, AppError> {
    let in_flight = action::Entity::find()
        .filter(action::Column::RolloutId.eq(r.id))
        .filter(action::Column::Active.eq(true))
        .count(&st.db)
        .await?;
    if in_flight > 0 {
        return Ok(r);
    }
    let mut rm: rollout::ActiveModel = r.into();
    rm.status = Set("stopped".into());
    rm.updated_at = Set(now_ms());
    let r = rm.update(&st.db).await?;
    tracing::info!(rollout_id = r.id, "rollout stopped");
    publish_rollout(st, r.id);
    Ok(r)
}

pub async fn delete_rollout(st: &AppState, r: rollout::Model) -> Result<(), AppError> {
    let groups = rollout_group::Entity::find()
        .filter(rollout_group::Column::RolloutId.eq(r.id))
        .all(&st.db)
        .await?;
    for g in &groups {
        let actions = action::Entity::find()
            .filter(action::Column::RolloutGroupId.eq(g.id))
            .filter(action::Column::Active.eq(true))
            .all(&st.db)
            .await?;
        for a in actions {
            let mut am: action::ActiveModel = a.clone().into();
            am.status = Set("canceled".into());
            am.active = Set(false);
            am.updated_at = Set(now_ms());
            am.update(&st.db).await?;
            crate::domain::deployment::add_action_status(
                st,
                &a,
                "canceled",
                st.cfg.action_status_codes.canceled,
                &["rollout deleted".into()],
            )
            .await?;
            st.events.clear_action(a.id);
        }
        rollout_target_group::Entity::delete_many()
            .filter(rollout_target_group::Column::RolloutGroupId.eq(g.id))
            .exec(&st.db)
            .await?;
    }
    rollout_group::Entity::delete_many()
        .filter(rollout_group::Column::RolloutId.eq(r.id))
        .exec(&st.db)
        .await?;
    let id = r.id;
    r.delete(&st.db).await?;
    publish_rollout(st, id);
    Ok(())
}

/// Scans all running rollouts and advances/pauses their current group based on
/// action outcomes. Called from the background evaluator and after resume.
pub async fn evaluate_rollouts(st: &AppState) -> Result<(), AppError> {
    // One rollout that cannot be processed must not starve the ones behind it
    // (#148), so each is skipped on its own error — unless the database itself
    // is failing, which would fail every one after it too.
    let running = rollout::Entity::find()
        .filter(rollout::Column::Status.eq("running"))
        .order_by_asc(rollout::Column::Id)
        .all(&st.db)
        .await?;
    for r in running {
        skip_on_data_error(st, r.id, evaluate_rollout(st, &r).await)?;
    }

    // Rollouts an operator stopped stay in `stopping` until the cancels they
    // issued have drained out of the devices.
    for r in rollout::Entity::find()
        .filter(rollout::Column::Status.eq("stopping"))
        .order_by_asc(rollout::Column::Id)
        .all(&st.db)
        .await?
    {
        let id = r.id;
        skip_on_data_error(st, id, settle_stopping(st, r).await.map(drop))?;
    }
    Ok(())
}

fn skip_on_data_error(
    st: &AppState,
    rollout_id: i64,
    res: Result<(), AppError>,
) -> Result<(), AppError> {
    match res {
        Err(e) if !e.is_infrastructure() => {
            tracing::warn!(error = ?e, rollout_id, "rollout evaluation skipped a rollout");
            st.metrics.sweep_skipped(SWEEP_SKIP_ROLLOUT);
            Ok(())
        }
        r => r,
    }
}

async fn evaluate_rollout(st: &AppState, r: &rollout::Model) -> Result<(), AppError> {
    if r.dynamic {
        fill_dynamic_group(st, r).await?;
    }

    let Some(group) = rollout_group::Entity::find()
        .filter(rollout_group::Column::RolloutId.eq(r.id))
        .filter(rollout_group::Column::Status.eq("running"))
        .one(&st.db)
        .await?
    else {
        return Ok(());
    };

    let actions = action::Entity::find()
        .filter(action::Column::RolloutGroupId.eq(group.id))
        .all(&st.db)
        .await?;
    // A dynamic group's thresholds are measured against its capacity, not
    // against however many targets happen to have landed in it: the group
    // fills while it runs, so a live denominator would let a single early
    // success cross a 50% threshold. hawkBit reaches the same result by
    // proxying `getTotalTargets` on the group (`JpaRolloutExecutor.evalProxy`).
    let total = if group.dynamic {
        r.dynamic_group_size.unwrap_or(1).max(1)
    } else {
        actions.len().max(1) as i64
    };
    let unconfirmed = unconfirmed_targets(st, &actions).await?;
    // A downloadonly action's terminal success is `downloaded`. A finished
    // action whose device reports another version counts as neither success
    // nor error: the device may not have rebooted yet, or may have fallen
    // back to its old slot, so the group waits.
    let success = actions
        .iter()
        .filter(|a| matches!(a.status.as_str(), "finished" | "downloaded"))
        .filter(|a| !(a.status == "finished" && unconfirmed.contains(&a.target_id)))
        .count() as i64;
    let error = actions
        .iter()
        .filter(|a| matches!(a.status.as_str(), "error" | "canceled"))
        .count() as i64;

    if error * 100 / total >= group.error_threshold {
        let mut gm: rollout_group::ActiveModel = group.clone().into();
        gm.status = Set("paused".into());
        gm.updated_at = Set(now_ms());
        gm.update(&st.db).await?;
        let mut rm: rollout::ActiveModel = r.clone().into();
        rm.status = Set("paused".into());
        rm.updated_at = Set(now_ms());
        rm.update(&st.db).await?;
        tracing::warn!(
            rollout_id = r.id,
            group = %group.name,
            errored = error,
            total,
            "rollout paused: group reached its error threshold"
        );
        publish_rollout(st, r.id);
        return Ok(());
    }

    // A static group with no actions to measure — every member skipped as
    // unable to take the set, or already carrying it — has met its success
    // condition, as in hawkBit's `ThresholdRolloutGroupSuccessCondition`.
    // Otherwise it would sit in `running` forever, holding up every group
    // behind it.
    let nothing_to_measure = !group.dynamic && actions.is_empty();
    if nothing_to_measure || success * 100 / total >= group.success_threshold {
        // The trailing group of a dynamic rollout never completes, however
        // many of its targets succeed — there may always be another target
        // about to match. Only an operator ends a dynamic rollout, by stopping
        // it. hawkBit encodes the same rule as
        // `!(rolloutGroup == lastGroup && rolloutGroup.isDynamic())`.
        if group.dynamic && is_last_group(st, &group).await? {
            return Ok(());
        }
        let order_index = group.order_index;
        tracing::info!(rollout_id = r.id, group = %group.name, "rollout group finished");
        let mut gm: rollout_group::ActiveModel = group.into();
        gm.status = Set("finished".into());
        gm.updated_at = Set(now_ms());
        gm.update(&st.db).await?;

        let next = rollout_group::Entity::find()
            .filter(rollout_group::Column::RolloutId.eq(r.id))
            .filter(rollout_group::Column::OrderIndex.gt(order_index))
            .order_by_asc(rollout_group::Column::OrderIndex)
            .one(&st.db)
            .await?;
        match next {
            Some(g) => schedule_group(st, &g).await?,
            None => {
                let mut rm: rollout::ActiveModel = r.clone().into();
                rm.status = Set("finished".into());
                rm.updated_at = Set(now_ms());
                rm.update(&st.db).await?;
                tracing::info!(rollout_id = r.id, "rollout finished");
            }
        }
        publish_rollout(st, r.id);
    }
    Ok(())
}

/// Targets of `actions`' finished installs whose reported running version
/// disagrees with the set the action installed (`[ddi] version_attribute`).
async fn unconfirmed_targets(
    st: &AppState,
    actions: &[action::Model],
) -> Result<HashSet<i64>, AppError> {
    if st.cfg.ddi.version_attribute.is_none() {
        return Ok(HashSet::new());
    }
    let finished: HashMap<i64, i64> = actions
        .iter()
        .filter(|a| a.status == "finished")
        .map(|a| (a.target_id, a.ds_id))
        .collect();
    if finished.is_empty() {
        return Ok(HashSet::new());
    }
    // Only targets still carrying this rollout's set: a later install's
    // mismatch is not this group's business.
    let targets: Vec<target::Model> = target::Entity::find()
        .filter(target::Column::Id.is_in(finished.keys().copied()))
        .all(&st.db)
        .await?
        .into_iter()
        .filter(|t| t.installed_ds_id == finished.get(&t.id).copied())
        .collect();
    Ok(crate::domain::version_check::mismatches(st, &targets)
        .await?
        .into_keys()
        .collect())
}

/// Whether `group` is the last group of its rollout by order.
async fn is_last_group(st: &AppState, group: &rollout_group::Model) -> Result<bool, AppError> {
    Ok(rollout_group::Entity::find()
        .filter(rollout_group::Column::RolloutId.eq(group.rollout_id))
        .filter(rollout_group::Column::OrderIndex.gt(group.order_index))
        .one(&st.db)
        .await?
        .is_none())
}

/// Absorbs targets that have started matching the rollout's filter since it was
/// created into its trailing dynamic group, and rolls over to a fresh group
/// once that one is full.
///
/// Runs once per evaluator sweep, which is the throttle — hawkBit needs an
/// explicit `dynamicRolloutsMinInvolvePeriodMS` because its executor can run
/// far more often than raptor's `rollout_eval_interval_secs` (default 5s).
///
/// Failures to assign an individual target are logged and skipped rather than
/// propagated: one target whose type is incompatible with the distribution set
/// would otherwise abort the sweep for every rollout behind it.
async fn fill_dynamic_group(st: &AppState, r: &rollout::Model) -> Result<(), AppError> {
    let capacity = r.dynamic_group_size.unwrap_or(1).max(1);
    let Some(group) = rollout_group::Entity::find()
        .filter(rollout_group::Column::RolloutId.eq(r.id))
        .order_by_desc(rollout_group::Column::OrderIndex)
        .one(&st.db)
        .await?
    else {
        return Ok(());
    };
    if !group.dynamic {
        return Ok(());
    }

    let members = rollout_target_group::Entity::find()
        .filter(rollout_target_group::Column::RolloutGroupId.eq(group.id))
        .count(&st.db)
        .await? as i64;

    // Full, or already wound up: start a fresh group behind it. The filled one
    // is then an ordinary non-last group and finishes on its own thresholds.
    if members >= capacity || matches!(group.status.as_str(), "finished" | "stopped") {
        let next_index = group.order_index + 1;
        if crate::domain::quota::assert_quota(
            next_index as u64,
            1,
            st.cfg.quota.max_rollout_groups_per_rollout,
            "group",
            &format!("rollout {}", r.name),
        )
        .is_err()
        {
            // hawkBit logs and gives up on growing further too. The rollout
            // keeps running; what it has already scheduled is unaffected.
            tracing::warn!(
                rollout_id = r.id,
                "rollout group quota reached, no further dynamic groups"
            );
            return Ok(());
        }
        let suffix = group
            .name
            .strip_prefix(&format!("group-{}", group.order_index + 1))
            .unwrap_or_default()
            .to_string();
        let new_group = dynamic_group(&st.db, r, next_index, &suffix).await?;
        let mut rm: rollout::ActiveModel = r.clone().into();
        rm.group_count = Set(next_index + 1);
        rm.updated_at = Set(now_ms());
        rm.update(&st.db).await?;
        publish_rollout(st, r.id);
        // Nothing has finished the filled group yet, so the new one waits its
        // turn exactly as a static group would.
        tracing::info!(
            rollout_id = r.id,
            group = %new_group.name,
            "created dynamic rollout group"
        );
        return Ok(());
    }

    // An invalidated or incomplete distribution set can no longer be assigned,
    // so stop drawing targets in rather than failing once per target per sweep.
    let ds = distribution_set::Entity::find_by_id(r.ds_id)
        .one(&st.db)
        .await?;
    if !ds.is_some_and(|d| d.complete && !d.invalid) {
        return Ok(());
    }

    let cond = crate::api::mgmt::targets::condition(&r.target_filter)?;
    // Targets the rollout already carries, in any of its groups — one that was
    // deployed to by an earlier group must not be picked up again. Expressed as
    // a subquery rather than by reading the ids out and sending them back as an
    // `IN (…)` list, which on a large fleet would mean a six-figure parameter
    // list every evaluator sweep.
    let this_rollouts_groups = sea_orm::sea_query::Query::select()
        .column(rollout_group::Column::Id)
        .from(rollout_group::Entity)
        .and_where(rollout_group::Column::RolloutId.eq(r.id))
        .to_owned();
    let members_of_this_rollout = sea_orm::sea_query::Query::select()
        .column(rollout_target_group::Column::TargetId)
        .from(rollout_target_group::Entity)
        .and_where(rollout_target_group::Column::RolloutGroupId.in_subquery(this_rollouts_groups))
        .to_owned();
    let newcomers = target::Entity::find()
        .filter(cond)
        .filter(target::Column::Id.not_in_subquery(members_of_this_rollout))
        .order_by_asc(target::Column::Id)
        .limit((capacity - members) as u64)
        .all(&st.db)
        .await?;
    if newcomers.is_empty() {
        return Ok(());
    }

    let running = group.status == "running";
    let mut absorbed = 0i64;
    for t in &newcomers {
        // Membership first: it is what makes the target part of the rollout,
        // and what stops the next sweep from picking it up again.
        rollout_target_group::ActiveModel {
            rollout_group_id: Set(group.id),
            target_id: Set(t.id),
            ..Default::default()
        }
        .insert(&st.db)
        .await?;
        absorbed += 1;
        if running {
            match schedule_target(st, r, &group, t).await {
                Err(e) if !e.is_infrastructure() => {
                    tracing::warn!(
                        error = ?e,
                        rollout_id = r.id,
                        target_id = t.id,
                        "could not deploy to target absorbed by dynamic rollout"
                    );
                    st.metrics.sweep_skipped(SWEEP_SKIP_ROLLOUT_TARGET);
                }
                res => res?,
            }
        }
    }

    let mut gm: rollout_group::ActiveModel = group.clone().into();
    gm.total_targets = Set(group.total_targets + absorbed);
    gm.updated_at = Set(now_ms());
    gm.update(&st.db).await?;
    let mut rm: rollout::ActiveModel = r.clone().into();
    rm.total_targets = Set(r.total_targets + absorbed);
    rm.updated_at = Set(now_ms());
    rm.update(&st.db).await?;
    publish_rollout(st, r.id);
    Ok(())
}

/// Bucket an action status into the hawkBit `totalTargetsPerStatus` field it
/// contributes to. A downloadonly action closed as `downloaded` counts as
/// finished; everything still in flight (`running`, `canceling`,
/// `wait_for_confirmation`) counts as running.
pub(crate) fn bucket(counts: &mut TargetsPerStatus, action_status: &str, n: i64) {
    match action_status {
        "finished" | "downloaded" => counts.finished += n,
        "error" => counts.error += n,
        "canceled" => counts.cancelled += n,
        _ => counts.running += n,
    }
}

/// Whether a rollout has left its pre-start states — which is what decides
/// whether a target with no action yet counts as `scheduled` (waiting for its
/// group's turn) or `notstarted`.
///
/// `waiting_for_approval` and `approval_denied` sit alongside `ready` here: an
/// unapproved rollout has issued nothing, and a denied one never will.
fn is_started(status: &str) -> bool {
    !matches!(status, "ready" | "waiting_for_approval" | "approval_denied")
}

/// Per-group target counts by deployment outcome, keyed by rollout group id.
/// Groups with no members are absent from the map (callers default to zeroes).
///
/// Targets without an action yet have not been deployed to: they are `notstarted`
/// while the rollout itself has not been started, and `scheduled` once it is
/// running and they are only waiting for their group's turn.
async fn counts_by_group(
    st: &AppState,
    groups: &[rollout_group::Model],
    started: &HashMap<i64, bool>,
) -> Result<HashMap<i64, TargetsPerStatus>, AppError> {
    let ids: Vec<i64> = groups.iter().map(|g| g.id).collect();
    if ids.is_empty() {
        return Ok(HashMap::new());
    }

    let members: Vec<(i64, i64)> = rollout_target_group::Entity::find()
        .select_only()
        .column(rollout_target_group::Column::RolloutGroupId)
        .column_as(rollout_target_group::Column::Id.count(), "count")
        .filter(rollout_target_group::Column::RolloutGroupId.is_in(ids.clone()))
        .group_by(rollout_target_group::Column::RolloutGroupId)
        .into_tuple()
        .all(&st.db)
        .await?;
    let by_group: HashMap<i64, i64> = members.into_iter().collect();

    let actions: Vec<(Option<i64>, String, i64)> = action::Entity::find()
        .select_only()
        .column(action::Column::RolloutGroupId)
        .column(action::Column::Status)
        .column_as(action::Column::Id.count(), "count")
        .filter(action::Column::RolloutGroupId.is_in(ids))
        .group_by(action::Column::RolloutGroupId)
        .group_by(action::Column::Status)
        .into_tuple()
        .all(&st.db)
        .await?;

    let mut out: HashMap<i64, TargetsPerStatus> = HashMap::new();
    for (gid, status, n) in actions {
        let Some(gid) = gid else { continue };
        bucket(out.entry(gid).or_default(), &status, n);
    }
    for g in groups {
        let Some(members) = by_group.get(&g.id).copied() else {
            continue;
        };
        let c = out.entry(g.id).or_default();
        // Outcomes whose actions automatic cleanup has since deleted. Folded
        // back in before anything is derived from the live counts, so a purged
        // group reports what happened rather than drifting back towards
        // "not started" as its history is reclaimed (#134).
        c.finished += g.purged_finished;
        c.error += g.purged_error;
        c.cancelled += g.purged_cancelled;
        c.running += g.purged_running;
        // Members the group has no action for yet. Clamped at zero because a
        // target whose rollout action was superseded by a later assignment
        // leaves the canceled one behind, counted against the same group.
        let pending = (members - (c.finished + c.error + c.cancelled + c.running)).max(0);
        if started.get(&g.rollout_id).copied().unwrap_or(false) {
            c.scheduled += pending;
        } else {
            c.notstarted += pending;
        }
    }
    Ok(out)
}

/// Rollout-level target counts (the sum over its groups), keyed by rollout id.
pub async fn counts_for_rollouts(
    st: &AppState,
    rollouts: &[rollout::Model],
) -> Result<HashMap<i64, TargetsPerStatus>, AppError> {
    let ids: Vec<i64> = rollouts.iter().map(|r| r.id).collect();
    if ids.is_empty() {
        return Ok(HashMap::new());
    }
    let started = rollouts
        .iter()
        .map(|r| (r.id, is_started(&r.status)))
        .collect();
    let groups = rollout_group::Entity::find()
        .filter(rollout_group::Column::RolloutId.is_in(ids))
        .all(&st.db)
        .await?;
    let per_group = counts_by_group(st, &groups, &started).await?;

    let mut out: HashMap<i64, TargetsPerStatus> = rollouts
        .iter()
        .map(|r| (r.id, TargetsPerStatus::default()))
        .collect();
    for g in &groups {
        if let (Some(acc), Some(c)) = (out.get_mut(&g.rollout_id), per_group.get(&g.id)) {
            *acc += *c;
        }
    }
    Ok(out)
}

/// Target counts for the groups of one rollout, keyed by rollout group id.
pub async fn counts_for_groups(
    st: &AppState,
    r: &rollout::Model,
    groups: &[rollout_group::Model],
) -> Result<HashMap<i64, TargetsPerStatus>, AppError> {
    let started = HashMap::from([(r.id, is_started(&r.status))]);
    counts_by_group(st, groups, &started).await
}

pub fn rollout_rest(
    r: &rollout::Model,
    counts: TargetsPerStatus,
    base: &str,
) -> raptor_api_types::RolloutRest {
    raptor_api_types::RolloutRest {
        id: r.id,
        name: r.name.clone(),
        description: r.description.clone(),
        distribution_set_id: r.ds_id,
        target_filter_query: r.target_filter.clone(),
        status: r.status.clone(),
        rollout_type: r.action_type.clone(),
        forcetime: r.forced_time,
        total_targets: r.total_targets,
        total_targets_per_status: counts,
        created_at: r.created_at,
        last_modified_at: r.updated_at,
        approve_decided_by: r.approval_decided_by.clone(),
        approval_remark: r.approval_remark.clone(),
        dynamic: r.dynamic,
        links: serde_json::json!({"self": {"href": format!("{base}/rest/v1/rollouts/{}", r.id)}}),
    }
}

pub fn rollout_group_rest(
    g: &rollout_group::Model,
    rollout_id: i64,
    counts: TargetsPerStatus,
    base: &str,
) -> raptor_api_types::RolloutGroupRest {
    raptor_api_types::RolloutGroupRest {
        id: g.id,
        name: g.name.clone(),
        status: g.status.clone(),
        dynamic: g.dynamic,
        total_targets: g.total_targets,
        total_targets_per_status: counts,
        success_condition: raptor_api_types::RolloutCondition {
            condition: "THRESHOLD".into(),
            expression: g.success_threshold.to_string(),
        },
        error_condition: raptor_api_types::RolloutCondition {
            condition: "THRESHOLD".into(),
            expression: g.error_threshold.to_string(),
        },
        links: serde_json::json!({
            "self": {"href": format!("{base}/rest/v1/rollouts/{rollout_id}/deploygroups/{}", g.id)}
        }),
    }
}
