//! Auto-assignment CRUD and lifecycle (`/rest/v1/autoassignments`, hawkBit
//! 1.2.0 `MgmtAutoAssignmentResource`): approve/deny, start/pause/resume, and
//! the per-distribution-set listings.

use super::MgmtBase;
use super::mappers::auto_assignment_rest;
use super::target_filters::filter_rest;
use crate::api::paging::{ListParams, Paged, apply_sort, page};
use crate::auth::principal::Principal;
use crate::domain::auto_assignment as aa;
use crate::domain::rollout::ApprovalDecision;
use crate::entity::{auto_assignment, distribution_set, target_filter};
use crate::error::AppError;
use crate::state::AppState;
use axum::Json;
use axum::Router;
use axum::extract::{Extension, Path, Query, State};
use axum::http::StatusCode;
use axum::routing::{get, post};
use raptor_api_types::{
    AutoAssignmentCreate, AutoAssignmentRest, AutoAssignmentUpdate, TargetFilterRest,
};
use sea_orm::{ColumnTrait, EntityTrait, QueryFilter, Select};
use serde::Deserialize;
use std::collections::HashMap;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/rest/v1/autoassignments", post(create).get(list))
        .route(
            "/rest/v1/autoassignments/{id}",
            get(get_one).put(update).delete(delete),
        )
        .route("/rest/v1/autoassignments/{id}/approve", post(approve))
        .route("/rest/v1/autoassignments/{id}/deny", post(deny))
        .route("/rest/v1/autoassignments/{id}/start", post(start))
        .route("/rest/v1/autoassignments/{id}/pause", post(pause))
        .route("/rest/v1/autoassignments/{id}/resume", post(resume))
        .route("/rest/v1/distributionsets/{id}/autoAssignments", get(by_ds))
        .route(
            "/rest/v1/distributionsets/{id}/autoAssignTargetFilters",
            get(filters_by_ds),
        )
}

/// hawkBit's `AutoAssignmentFields`, minus the audit `*By` fields raptor does
/// not record and the `distributionSet` name/version joins.
fn fiql_map(f: &str) -> Option<auto_assignment::Column> {
    match f {
        "id" => Some(auto_assignment::Column::Id),
        "name" => Some(auto_assignment::Column::Name),
        "status" => Some(auto_assignment::Column::Status),
        "actionType" => Some(auto_assignment::Column::ActionType),
        "approvalDecidedBy" => Some(auto_assignment::Column::ApprovalDecidedBy),
        "distributionSet.id" => Some(auto_assignment::Column::DsId),
        "createdAt" => Some(auto_assignment::Column::CreatedAt),
        "lastModifiedAt" => Some(auto_assignment::Column::UpdatedAt),
        _ => None,
    }
}

fn filtered(
    mut sel: Select<auto_assignment::Entity>,
    p: &ListParams,
) -> Result<Select<auto_assignment::Entity>, AppError> {
    if let Some(q) = &p.q {
        let expr = crate::fiql::parse(q).map_err(AppError::BadRequest)?;
        sel = sel.filter(crate::fiql::to_condition(&expr, &fiql_map)?);
    }
    apply_sort(sel, &p.sort, &fiql_map)
}

/// Renders a page, loading the sets its `distributionset` links name in one query.
async fn render(
    st: &AppState,
    rows: &[auto_assignment::Model],
    base: &str,
) -> Result<Vec<AutoAssignmentRest>, AppError> {
    let sets: HashMap<i64, distribution_set::Model> = distribution_set::Entity::find()
        .filter(distribution_set::Column::Id.is_in(rows.iter().map(|a| a.ds_id)))
        .all(&st.db)
        .await?
        .into_iter()
        .map(|d| (d.id, d))
        .collect();
    Ok(rows
        .iter()
        .map(|a| auto_assignment_rest(a, sets.get(&a.ds_id), base))
        .collect())
}

async fn one(
    st: &AppState,
    a: &auto_assignment::Model,
    base: &str,
) -> Result<AutoAssignmentRest, AppError> {
    Ok(render(st, std::slice::from_ref(a), base).await?.remove(0))
}

pub async fn create(
    State(st): State<AppState>,
    MgmtBase(base): MgmtBase,
    Json(body): Json<AutoAssignmentCreate>,
) -> Result<(StatusCode, Json<AutoAssignmentRest>), AppError> {
    let a = aa::create(&st, &body).await?;
    Ok((StatusCode::CREATED, Json(one(&st, &a, &base).await?)))
}

pub async fn list(
    State(st): State<AppState>,
    MgmtBase(base): MgmtBase,
    Query(p): Query<ListParams>,
) -> Result<Json<Paged<AutoAssignmentRest>>, AppError> {
    let sel = filtered(auto_assignment::Entity::find(), &p)?;
    let (rows, total) = page(&st.db, sel, &p).await?;
    Ok(Json(Paged::new(render(&st, &rows, &base).await?, total)))
}

pub async fn get_one(
    State(st): State<AppState>,
    MgmtBase(base): MgmtBase,
    Path(id): Path<i64>,
) -> Result<Json<AutoAssignmentRest>, AppError> {
    let a = aa::find(&st, id).await?;
    Ok(Json(one(&st, &a, &base).await?))
}

pub async fn update(
    State(st): State<AppState>,
    MgmtBase(base): MgmtBase,
    Path(id): Path<i64>,
    Json(u): Json<AutoAssignmentUpdate>,
) -> Result<Json<AutoAssignmentRest>, AppError> {
    let a = aa::find(&st, id).await?;
    let a = aa::update(&st, a, u.name, u.description).await?;
    Ok(Json(one(&st, &a, &base).await?))
}

pub async fn delete(
    State(st): State<AppState>,
    Path(id): Path<i64>,
) -> Result<StatusCode, AppError> {
    let a = aa::find(&st, id).await?;
    aa::delete(&st, a).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// hawkBit takes the note as a query parameter, as for rollouts.
#[derive(Debug, Deserialize)]
pub struct ApprovalParams {
    pub remark: Option<String>,
}

async fn decide(
    st: &AppState,
    id: i64,
    decision: ApprovalDecision,
    who: Principal,
    remark: Option<String>,
) -> Result<StatusCode, AppError> {
    let a = aa::find(st, id).await?;
    aa::decide_approval(st, a, decision, who.username, remark).await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn approve(
    State(st): State<AppState>,
    Path(id): Path<i64>,
    Extension(who): Extension<Principal>,
    Query(p): Query<ApprovalParams>,
) -> Result<StatusCode, AppError> {
    decide(&st, id, ApprovalDecision::Approved, who, p.remark).await
}

pub async fn deny(
    State(st): State<AppState>,
    Path(id): Path<i64>,
    Extension(who): Extension<Principal>,
    Query(p): Query<ApprovalParams>,
) -> Result<StatusCode, AppError> {
    decide(&st, id, ApprovalDecision::Denied, who, p.remark).await
}

async fn lifecycle(st: &AppState, id: i64, op: &str) -> Result<StatusCode, AppError> {
    let a = aa::find(st, id).await?;
    aa::transition(st, a, op).await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn start(
    State(st): State<AppState>,
    Path(id): Path<i64>,
) -> Result<StatusCode, AppError> {
    lifecycle(&st, id, "start").await
}

pub async fn pause(
    State(st): State<AppState>,
    Path(id): Path<i64>,
) -> Result<StatusCode, AppError> {
    lifecycle(&st, id, "pause").await
}

pub async fn resume(
    State(st): State<AppState>,
    Path(id): Path<i64>,
) -> Result<StatusCode, AppError> {
    lifecycle(&st, id, "resume").await
}

async fn ds_exists(st: &AppState, id: i64) -> Result<(), AppError> {
    distribution_set::Entity::find_by_id(id)
        .one(&st.db)
        .await?
        .ok_or(AppError::NotFound("distribution set"))?;
    Ok(())
}

/// `GET /rest/v1/distributionsets/{id}/autoAssignments`.
pub async fn by_ds(
    State(st): State<AppState>,
    MgmtBase(base): MgmtBase,
    Path(id): Path<i64>,
    Query(p): Query<ListParams>,
) -> Result<Json<Paged<AutoAssignmentRest>>, AppError> {
    ds_exists(&st, id).await?;
    let sel = auto_assignment::Entity::find().filter(auto_assignment::Column::DsId.eq(id));
    let (rows, total) = page(&st.db, filtered(sel, &p)?, &p).await?;
    Ok(Json(Paged::new(render(&st, &rows, &base).await?, total)))
}

/// `GET /rest/v1/distributionsets/{id}/autoAssignTargetFilters`: the target
/// filters whose auto-assignment uses this set. `q` and `sort` apply to the
/// auto-assignments, as in hawkBit.
pub async fn filters_by_ds(
    State(st): State<AppState>,
    MgmtBase(base): MgmtBase,
    Path(id): Path<i64>,
    Query(p): Query<ListParams>,
) -> Result<Json<Paged<TargetFilterRest>>, AppError> {
    ds_exists(&st, id).await?;
    let sel = auto_assignment::Entity::find()
        .filter(auto_assignment::Column::DsId.eq(id))
        .filter(auto_assignment::Column::TargetFilterId.is_not_null());
    let (rows, total) = page(&st.db, filtered(sel, &p)?, &p).await?;
    let filters: HashMap<i64, target_filter::Model> = target_filter::Entity::find()
        .filter(target_filter::Column::Id.is_in(rows.iter().filter_map(|a| a.target_filter_id)))
        .all(&st.db)
        .await?
        .into_iter()
        .map(|f| (f.id, f))
        .collect();
    let content = rows
        .iter()
        .filter_map(|a| {
            let f = filters.get(&a.target_filter_id?)?;
            Some(filter_rest(f, Some(a), &base))
        })
        .collect();
    Ok(Json(Paged::new(content, total)))
}
