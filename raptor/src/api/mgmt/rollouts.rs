//! Rollout CRUD and lifecycle (`/rest/v1/rollouts`): approve/deny,
//! start/pause/resume, plus the read-only deployment-group and per-group
//! target listings.

use super::MgmtBase;
use crate::api::paging::{ListParams, Paged, apply_sort, page};
use crate::auth::principal::Principal;
use crate::domain::rollout::{ApprovalDecision, rollout_group_rest, rollout_rest};
use crate::entity::{rollout, rollout_group, rollout_target_group};
use crate::error::AppError;
use crate::state::AppState;
use axum::Json;
use axum::Router;
use axum::extract::{Extension, Path, Query, State};
use axum::http::StatusCode;
use axum::routing::{get, post};
use raptor_api_types::{RolloutCreate, RolloutGroupRest, RolloutRest};
use sea_orm::{ColumnTrait, EntityTrait, QueryFilter, QueryOrder};
use serde::Deserialize;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/rest/v1/rollouts", post(create).get(list))
        .route("/rest/v1/rollouts/{id}", get(get_one).delete(delete))
        .route("/rest/v1/rollouts/{id}/approve", post(approve))
        .route("/rest/v1/rollouts/{id}/deny", post(deny))
        .route("/rest/v1/rollouts/{id}/start", post(start))
        .route("/rest/v1/rollouts/{id}/pause", post(pause))
        .route("/rest/v1/rollouts/{id}/resume", post(resume))
        .route("/rest/v1/rollouts/{id}/stop", post(stop))
        .route("/rest/v1/rollouts/{id}/deploygroups", get(groups))
        .route("/rest/v1/rollouts/{id}/deploygroups/{gid}", get(group_one))
        .route(
            "/rest/v1/rollouts/{id}/deploygroups/{gid}/targets",
            get(group_targets),
        )
}

fn fiql_map(f: &str) -> Option<rollout::Column> {
    match f {
        "id" => Some(rollout::Column::Id),
        "name" => Some(rollout::Column::Name),
        "status" => Some(rollout::Column::Status),
        _ => None,
    }
}

/// Compiles a FIQL query over rollouts, including the set a rollout deploys
/// (`distributionSet.id==3`, `distributionSet.type==os`).
fn condition(q: &str) -> Result<sea_orm::Condition, AppError> {
    let expr = crate::fiql::parse(q).map_err(AppError::BadRequest)?;
    let virtual_field = |field: &str, op: &crate::fiql::Op, values: &[String]| {
        let fk = sea_orm::sea_query::Expr::col((rollout::Entity, rollout::Column::DsId));
        super::distribution_sets::ds_ref_field("distributionset", fk, field, op, values)
    };
    crate::fiql::to_condition_ext(&expr, &fiql_map, &virtual_field)
}

async fn find_rollout(st: &AppState, id: i64) -> Result<rollout::Model, AppError> {
    rollout::Entity::find_by_id(id)
        .one(&st.db)
        .await?
        .ok_or(AppError::NotFound("rollout"))
}

/// Renders one rollout with its target counts (a fresh count query — lifecycle
/// endpoints return the rollout right after mutating it).
async fn one_rest(st: &AppState, r: &rollout::Model, base: &str) -> Result<RolloutRest, AppError> {
    let counts = crate::domain::rollout::counts_for_rollouts(st, std::slice::from_ref(r)).await?;
    Ok(rollout_rest(
        r,
        counts.get(&r.id).copied().unwrap_or_default(),
        base,
    ))
}

pub async fn create(
    State(st): State<AppState>,
    MgmtBase(base): MgmtBase,
    Json(body): Json<RolloutCreate>,
) -> Result<(StatusCode, Json<RolloutRest>), AppError> {
    let r = crate::domain::rollout::create_rollout(&st, &body).await?;
    Ok((StatusCode::CREATED, Json(one_rest(&st, &r, &base).await?)))
}

pub async fn list(
    State(st): State<AppState>,
    MgmtBase(base): MgmtBase,
    Query(p): Query<ListParams>,
) -> Result<Json<Paged<RolloutRest>>, AppError> {
    let mut sel = rollout::Entity::find();
    if let Some(q) = &p.q {
        sel = sel.filter(condition(q)?);
    }
    sel = apply_sort(sel, &p.sort, &fiql_map)?;
    let (rows, total) = page(&st.db, sel, &p).await?;
    let counts = crate::domain::rollout::counts_for_rollouts(&st, &rows).await?;
    Ok(Json(Paged::new(
        rows.iter()
            .map(|r| rollout_rest(r, counts.get(&r.id).copied().unwrap_or_default(), &base))
            .collect(),
        total,
    )))
}

pub async fn get_one(
    State(st): State<AppState>,
    MgmtBase(base): MgmtBase,
    Path(id): Path<i64>,
) -> Result<Json<RolloutRest>, AppError> {
    let r = find_rollout(&st, id).await?;
    Ok(Json(one_rest(&st, &r, &base).await?))
}

pub async fn delete(
    State(st): State<AppState>,
    Path(id): Path<i64>,
) -> Result<StatusCode, AppError> {
    let r = find_rollout(&st, id).await?;
    crate::domain::rollout::delete_rollout(&st, r).await?;
    Ok(StatusCode::OK)
}

/// Query params for [`approve`] and [`deny`]. hawkBit takes the note as a
/// query parameter rather than a body, and both endpoints answer 204 with no
/// content (`MgmtRolloutResource#approve`), so the decided rollout has to be
/// re-fetched via `GET /rest/v1/rollouts/{id}` — mirrored here rather than
/// "improved" into returning the rollout.
#[derive(Debug, Deserialize)]
pub struct ApprovalParams {
    pub remark: Option<String>,
}

/// hawkBit `POST /rest/v1/rollouts/{id}/approve`: releases a rollout waiting
/// for approval into `ready`, from where it can be started.
pub async fn approve(
    State(st): State<AppState>,
    Path(id): Path<i64>,
    Extension(who): Extension<Principal>,
    Query(p): Query<ApprovalParams>,
) -> Result<StatusCode, AppError> {
    let r = find_rollout(&st, id).await?;
    crate::domain::rollout::decide_approval(
        &st,
        r,
        ApprovalDecision::Approved,
        who.username,
        p.remark,
    )
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// hawkBit `POST /rest/v1/rollouts/{id}/deny`: rejects a rollout waiting for
/// approval. Terminal — the rollout can no longer be started.
pub async fn deny(
    State(st): State<AppState>,
    Path(id): Path<i64>,
    Extension(who): Extension<Principal>,
    Query(p): Query<ApprovalParams>,
) -> Result<StatusCode, AppError> {
    let r = find_rollout(&st, id).await?;
    crate::domain::rollout::decide_approval(
        &st,
        r,
        ApprovalDecision::Denied,
        who.username,
        p.remark,
    )
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn start(
    State(st): State<AppState>,
    MgmtBase(base): MgmtBase,
    Path(id): Path<i64>,
) -> Result<Json<RolloutRest>, AppError> {
    let r = find_rollout(&st, id).await?;
    let r = crate::domain::rollout::start_rollout(&st, r).await?;
    Ok(Json(one_rest(&st, &r, &base).await?))
}

pub async fn pause(
    State(st): State<AppState>,
    MgmtBase(base): MgmtBase,
    Path(id): Path<i64>,
) -> Result<Json<RolloutRest>, AppError> {
    let r = find_rollout(&st, id).await?;
    let r = crate::domain::rollout::pause_rollout(&st, r).await?;
    Ok(Json(one_rest(&st, &r, &base).await?))
}

pub async fn resume(
    State(st): State<AppState>,
    MgmtBase(base): MgmtBase,
    Path(id): Path<i64>,
) -> Result<Json<RolloutRest>, AppError> {
    let r = find_rollout(&st, id).await?;
    let r = crate::domain::rollout::resume_rollout(&st, r).await?;
    Ok(Json(one_rest(&st, &r, &base).await?))
}

/// Terminates a running or paused rollout and soft-cancels the actions it
/// issued (hawkBit `POST /rest/v1/rollouts/{id}/stop`). The response carries the
/// rollout in `stopping`, or already in `stopped` when nothing was in flight.
pub async fn stop(
    State(st): State<AppState>,
    MgmtBase(base): MgmtBase,
    Path(id): Path<i64>,
) -> Result<Json<RolloutRest>, AppError> {
    let r = find_rollout(&st, id).await?;
    let r = crate::domain::rollout::stop_rollout(&st, r).await?;
    Ok(Json(one_rest(&st, &r, &base).await?))
}

pub async fn groups(
    State(st): State<AppState>,
    MgmtBase(base): MgmtBase,
    Path(id): Path<i64>,
    Query(p): Query<ListParams>,
) -> Result<Json<Paged<RolloutGroupRest>>, AppError> {
    let r = find_rollout(&st, id).await?;
    let sel = rollout_group::Entity::find()
        .filter(rollout_group::Column::RolloutId.eq(r.id))
        .order_by_asc(rollout_group::Column::OrderIndex);
    let (rows, total) = page(&st.db, sel, &p).await?;
    let counts = crate::domain::rollout::counts_for_groups(&st, &r, &rows).await?;
    Ok(Json(Paged::new(
        rows.iter()
            .map(|g| {
                rollout_group_rest(
                    g,
                    r.id,
                    counts.get(&g.id).copied().unwrap_or_default(),
                    &base,
                )
            })
            .collect(),
        total,
    )))
}

pub async fn group_one(
    State(st): State<AppState>,
    MgmtBase(base): MgmtBase,
    Path((id, gid)): Path<(i64, i64)>,
) -> Result<Json<RolloutGroupRest>, AppError> {
    let r = find_rollout(&st, id).await?;
    let g = rollout_group::Entity::find_by_id(gid)
        .one(&st.db)
        .await?
        .filter(|g| g.rollout_id == r.id)
        .ok_or(AppError::NotFound("rollout group"))?;
    let counts = crate::domain::rollout::counts_for_groups(&st, &r, std::slice::from_ref(&g))
        .await?
        .get(&g.id)
        .copied()
        .unwrap_or_default();
    Ok(Json(rollout_group_rest(&g, r.id, counts, &base)))
}

pub async fn group_targets(
    State(st): State<AppState>,
    Path((id, gid)): Path<(i64, i64)>,
    Query(p): Query<ListParams>,
) -> Result<Json<Paged<String>>, AppError> {
    let r = find_rollout(&st, id).await?;
    let g = rollout_group::Entity::find_by_id(gid)
        .one(&st.db)
        .await?
        .filter(|g| g.rollout_id == r.id)
        .ok_or(AppError::NotFound("rollout group"))?;
    let sel = rollout_target_group::Entity::find()
        .filter(rollout_target_group::Column::RolloutGroupId.eq(g.id));
    let (rows, total) = page(&st.db, sel, &p).await?;
    let target_ids: Vec<i64> = rows.iter().map(|m| m.target_id).collect();
    let cids: Vec<String> = crate::entity::target::Entity::find()
        .filter(crate::entity::target::Column::Id.is_in(target_ids))
        .all(&st.db)
        .await?
        .into_iter()
        .map(|t| t.controller_id)
        .collect();
    Ok(Json(Paged::new(cids, total)))
}
