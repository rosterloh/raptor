//! Deployment action endpoints: distribution-set assignment on a target
//! (`/rest/v1/targets/{cid}/assignedDS`, `installedDS`), the per-target and
//! fleet-wide action listings, and action cancellation.

use super::MgmtBase;
use crate::api::paging::{ListParams, Paged, apply_sort, page};
use crate::domain::deployment::{action_rest, assign_ds};
use crate::entity::{
    action, action_status, action_status_message, distribution_set, distribution_set_type, target,
};
use crate::error::AppError;
use crate::state::AppState;
use crate::util::now_ms;
use axum::Json;
use axum::Router;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::routing::{get, post};
use raptor_api_types::DsAssignment;
use sea_orm::{
    ActiveModelTrait, ActiveValue::Set, ColumnTrait, EntityTrait, Order, QueryFilter, QueryOrder,
};
use serde::Deserialize;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route(
            "/rest/v1/targets/{cid}/assignedDS",
            post(assign).get(assigned_ds),
        )
        .route("/rest/v1/targets/{cid}/installedDS", get(installed_ds))
        .route("/rest/v1/targets/{cid}/actions", get(target_actions))
        .route(
            "/rest/v1/targets/{cid}/actions/{aid}",
            get(target_action).put(update_action).delete(cancel_action),
        )
        .route(
            "/rest/v1/targets/{cid}/actions/{aid}/status",
            get(action_status_history),
        )
        .route("/rest/v1/actions", get(all_actions))
}

fn fiql_map(f: &str) -> Option<action::Column> {
    match f {
        "id" => Some(action::Column::Id),
        "active" => Some(action::Column::Active),
        "detailstatus" | "detailStatus" => Some(action::Column::Status),
        "createdAt" => Some(action::Column::CreatedAt),
        "lastModifiedAt" => Some(action::Column::UpdatedAt),
        "lastStatusCode" | "laststatuscode" => Some(action::Column::LastStatusCode),
        "externalRef" | "externalref" => Some(action::Column::ExternalRef),
        _ => None,
    }
}

/// Compiles a FIQL query over actions, including the set an action deploys
/// (`distributionSet.id==3`, `distributionSet.type==os`).
fn condition(q: &str) -> Result<sea_orm::Condition, AppError> {
    let expr = crate::fiql::parse(q).map_err(AppError::BadRequest)?;
    let virtual_field = |field: &str, op: &crate::fiql::Op, values: &[String]| {
        let fk = sea_orm::sea_query::Expr::col((action::Entity, action::Column::DsId));
        super::distribution_sets::ds_ref_field("distributionset", fk, field, op, values)
    };
    crate::fiql::to_condition_ext(&expr, &fiql_map, &virtual_field)
}

#[derive(Deserialize)]
#[serde(untagged)]
pub enum OneOrMany {
    One(DsAssignment),
    Many(Vec<DsAssignment>),
}

pub async fn assign(
    State(st): State<AppState>,
    Path(cid): Path<String>,
    Json(body): Json<OneOrMany>,
) -> Result<Json<raptor_api_types::AssignResult>, AppError> {
    let t = super::targets::find_by_cid(&st.db, &cid).await?;
    let items = match body {
        OneOrMany::One(a) => vec![a],
        OneOrMany::Many(v) => v,
    };
    let mut result = raptor_api_types::AssignResult {
        assigned: 0,
        already_assigned: 0,
        total: 0,
        assigned_actions: Vec::new(),
    };
    for item in items {
        // refetch target each round: assign_ds mutates it
        let t = super::targets::find_by_cid(&st.db, &t.controller_id).await?;
        let r = assign_ds(
            &st,
            &t,
            item.id,
            item.assign_type.as_deref(),
            item.forcetime,
            item.maintenance_window.as_ref(),
            item.external_ref.as_deref(),
            true,
        )
        .await?;
        match r.action_id {
            Some(id) => {
                result.assigned += 1;
                result
                    .assigned_actions
                    .push(raptor_api_types::ActionRef { id });
            }
            None => result.already_assigned += 1,
        }
    }
    result.total = result.assigned + result.already_assigned;
    Ok(Json(result))
}

pub async fn ds_rest_for(
    st: &AppState,
    ds_id: Option<i64>,
    base: &str,
) -> Result<Option<raptor_api_types::DsRest>, AppError> {
    let Some(id) = ds_id else { return Ok(None) };
    let Some(ds) = distribution_set::Entity::find_by_id(id).one(&st.db).await? else {
        return Ok(None);
    };
    let ty = distribution_set_type::Entity::find_by_id(ds.type_id)
        .one(&st.db)
        .await?
        .map(|t| t.key)
        .unwrap_or_else(|| "?".into());
    let modules = super::distribution_sets::load_modules(st, ds.id, base).await?;
    Ok(Some(super::mappers::ds_rest(&ds, &ty, modules, base)))
}

pub async fn assigned_ds(
    State(st): State<AppState>,
    MgmtBase(base): MgmtBase,
    Path(cid): Path<String>,
) -> Result<axum::response::Response, AppError> {
    let t = super::targets::find_by_cid(&st.db, &cid).await?;
    match ds_rest_for(&st, t.assigned_ds_id, &base).await? {
        Some(v) => Ok(axum::response::IntoResponse::into_response(Json(v))),
        None => Ok(axum::response::IntoResponse::into_response(
            StatusCode::NO_CONTENT,
        )),
    }
}

pub async fn installed_ds(
    State(st): State<AppState>,
    MgmtBase(base): MgmtBase,
    Path(cid): Path<String>,
) -> Result<axum::response::Response, AppError> {
    let t = super::targets::find_by_cid(&st.db, &cid).await?;
    match ds_rest_for(&st, t.installed_ds_id, &base).await? {
        Some(v) => Ok(axum::response::IntoResponse::into_response(Json(v))),
        None => Ok(axum::response::IntoResponse::into_response(
            StatusCode::NO_CONTENT,
        )),
    }
}

pub async fn target_actions(
    State(st): State<AppState>,
    MgmtBase(base): MgmtBase,
    Path(cid): Path<String>,
    Query(p): Query<ListParams>,
) -> Result<Json<Paged<raptor_api_types::ActionRest>>, AppError> {
    let t = super::targets::find_by_cid(&st.db, &cid).await?;
    let mut sel = action::Entity::find().filter(action::Column::TargetId.eq(t.id));
    if let Some(q) = &p.q {
        sel = sel.filter(condition(q)?);
    }
    sel = if p.sort.is_some() {
        apply_sort(sel, &p.sort, &fiql_map)?
    } else {
        sel.order_by(action::Column::Id, Order::Desc)
    };
    let (rows, total) = page(&st.db, sel, &p).await?;
    Ok(Json(Paged::new(
        rows.iter()
            .map(|a| action_rest(a, Some(&t.controller_id), &base))
            .collect(),
        total,
    )))
}

pub async fn target_action(
    State(st): State<AppState>,
    MgmtBase(base): MgmtBase,
    Path((cid, aid)): Path<(String, i64)>,
) -> Result<Json<raptor_api_types::ActionRest>, AppError> {
    let t = super::targets::find_by_cid(&st.db, &cid).await?;
    let a = action::Entity::find_by_id(aid)
        .one(&st.db)
        .await?
        .filter(|a| a.target_id == t.id)
        .ok_or(AppError::NotFound("action"))?;
    Ok(Json(action_rest(&a, Some(&t.controller_id), &base)))
}

fn status_sort_map(f: &str) -> Option<action_status::Column> {
    match f {
        "id" => Some(action_status::Column::Id),
        "reportedat" | "reportedAt" => Some(action_status::Column::CreatedAt),
        _ => None,
    }
}

/// `GET /rest/v1/targets/{cid}/actions/{aid}/status` — the ActionStatus history
/// rows for an action, with their messages. Defaults to chronological (id ASC).
pub async fn action_status_history(
    State(st): State<AppState>,
    Path((cid, aid)): Path<(String, i64)>,
    Query(p): Query<ListParams>,
) -> Result<Json<Paged<raptor_api_types::ActionStatusRest>>, AppError> {
    let t = super::targets::find_by_cid(&st.db, &cid).await?;
    // 404 unless the action exists and belongs to this target
    action::Entity::find_by_id(aid)
        .one(&st.db)
        .await?
        .filter(|a| a.target_id == t.id)
        .ok_or(AppError::NotFound("action"))?;

    let sel = action_status::Entity::find().filter(action_status::Column::ActionId.eq(aid));
    let sel = if p.sort.is_some() {
        apply_sort(sel, &p.sort, &status_sort_map)?
    } else {
        sel.order_by(action_status::Column::Id, Order::Asc)
    };
    let (rows, total) = page(&st.db, sel, &p).await?;

    // Gather messages for the page's status rows in one query, grouped by row.
    let ids: Vec<i64> = rows.iter().map(|r| r.id).collect();
    let mut by_status: std::collections::HashMap<i64, Vec<String>> =
        std::collections::HashMap::new();
    for m in action_status_message::Entity::find()
        .filter(action_status_message::Column::ActionStatusId.is_in(ids))
        .order_by(action_status_message::Column::Id, Order::Asc)
        .all(&st.db)
        .await?
    {
        by_status
            .entry(m.action_status_id)
            .or_default()
            .push(m.message);
    }

    let content = rows
        .into_iter()
        .map(|r| raptor_api_types::ActionStatusRest {
            id: r.id,
            status_type: r.status,
            code: r.code,
            messages: by_status.remove(&r.id).unwrap_or_default(),
            reported_at: r.created_at,
        })
        .collect();
    Ok(Json(Paged::new(content, total)))
}

/// `PUT /rest/v1/targets/{cid}/actions/{aid}` — escalate a running action's
/// force type, e.g. pushing a soft update through now with
/// `{"forceType": "forced"}`. Only the force type is mutable; hawkBit's request
/// body carries nothing else.
pub async fn update_action(
    State(st): State<AppState>,
    MgmtBase(base): MgmtBase,
    Path((cid, aid)): Path<(String, i64)>,
    Json(u): Json<raptor_api_types::ActionUpdate>,
) -> Result<Json<raptor_api_types::ActionRest>, AppError> {
    let t = super::targets::find_by_cid(&st.db, &cid).await?;
    let a = action::Entity::find_by_id(aid)
        .one(&st.db)
        .await?
        .filter(|a| a.target_id == t.id)
        .ok_or(AppError::NotFound("action"))?;
    if !a.active {
        return Err(AppError::Gone);
    }
    let mut am: action::ActiveModel = a.clone().into();
    if let Some(ft) = &u.force_type {
        let parsed = crate::domain::deployment::parse_action_type(Some(ft))?;
        am.action_type = Set(parsed.into());
        // A now-forced action has no deadline left to wait for; leaving a stale
        // forced_time behind would make it read as timeforced again.
        if parsed != "timeforced" {
            am.forced_time = Set(None);
        }
        am.updated_at = Set(now_ms());
        let a = am.update(&st.db).await?;
        crate::domain::deployment::add_action_status(
            &st,
            &a,
            "forced",
            None,
            &[format!("force type set to {parsed} by operator")],
        )
        .await?;
        return Ok(Json(action_rest(&a, Some(&t.controller_id), &base)));
    }
    Ok(Json(action_rest(&a, Some(&t.controller_id), &base)))
}

#[derive(Deserialize)]
pub struct CancelParams {
    #[serde(default)]
    pub force: bool,
}

pub async fn cancel_action(
    State(st): State<AppState>,
    Path((cid, aid)): Path<(String, i64)>,
    Query(cp): Query<CancelParams>,
) -> Result<StatusCode, AppError> {
    let t = super::targets::find_by_cid(&st.db, &cid).await?;
    let a = action::Entity::find_by_id(aid)
        .one(&st.db)
        .await?
        .filter(|a| a.target_id == t.id)
        .ok_or(AppError::NotFound("action"))?;
    if !a.active {
        return Err(AppError::Gone);
    }
    let mut am: action::ActiveModel = a.clone().into();
    if cp.force {
        am.status = Set("canceled".into());
        am.active = Set(false);
        am.updated_at = Set(now_ms());
        am.update(&st.db).await?;
        crate::domain::deployment::add_action_status(
            &st,
            &a,
            "canceled",
            st.cfg.action_status_codes.canceled,
            &["force canceled by operator".into()],
        )
        .await?;
        crate::domain::deployment::revert_to_installed(&st.db, &t).await?;
        st.events.clear_action(a.id);
        crate::domain::deployment::publish_target(&st, &t.controller_id);
    } else {
        am.status = Set("canceling".into());
        am.updated_at = Set(now_ms());
        am.update(&st.db).await?;
        crate::domain::deployment::add_action_status(
            &st,
            &a,
            "canceling",
            st.cfg.action_status_codes.canceling,
            &["cancel requested by operator".into()],
        )
        .await?;
    }
    Ok(StatusCode::NO_CONTENT)
}

pub async fn all_actions(
    State(st): State<AppState>,
    MgmtBase(base): MgmtBase,
    Query(p): Query<ListParams>,
) -> Result<Json<Paged<raptor_api_types::ActionRest>>, AppError> {
    let mut sel = action::Entity::find();
    if let Some(q) = &p.q {
        sel = sel.filter(condition(q)?);
    }
    sel = if p.sort.is_some() {
        apply_sort(sel, &p.sort, &fiql_map)?
    } else {
        sel.order_by(action::Column::Id, Order::Desc)
    };
    let (rows, total) = page(&st.db, sel, &p).await?;
    let target_ids: Vec<i64> = rows.iter().map(|a| a.target_id).collect();
    let cids: std::collections::HashMap<i64, String> = target::Entity::find()
        .filter(target::Column::Id.is_in(target_ids))
        .all(&st.db)
        .await?
        .into_iter()
        .map(|t| (t.id, t.controller_id))
        .collect();
    Ok(Json(Paged::new(
        rows.iter()
            .map(|a| action_rest(a, cids.get(&a.target_id).map(String::as_str), &base))
            .collect(),
        total,
    )))
}
