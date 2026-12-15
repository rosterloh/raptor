//! Saved target filter CRUD (`/rest/v1/targetfilters`) and the
//! `autoAssignDS` sub-resource, which hawkBit 1.2.0 deprecated in favour of
//! `/rest/v1/autoassignments` and which now reads and writes the filter's
//! linked auto-assignment.

use super::MgmtBase;
use crate::api::mgmt::actions::ds_rest_for;
use crate::api::paging::{ListParams, Paged, apply_sort, page};
use crate::domain::auto_assignment as aa;
use crate::entity::{auto_assignment, distribution_set, target_filter};
use crate::error::AppError;
use crate::state::AppState;
use crate::util::now_ms;
use axum::Json;
use axum::Router;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use raptor_api_types::{
    AutoAssignRequest, TargetFilterCreate, TargetFilterRest, TargetFilterUpdate,
};
use sea_orm::{
    ActiveModelTrait, ActiveValue::Set, ColumnTrait, EntityTrait, ModelTrait, QueryFilter,
};

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/rest/v1/targetfilters", post(create).get(list))
        .route(
            "/rest/v1/targetfilters/{id}",
            get(get_one).put(update).delete(delete),
        )
        .route(
            "/rest/v1/targetfilters/{id}/autoAssignDS",
            get(get_auto_assign)
                .post(set_auto_assign)
                .delete(delete_auto_assign),
        )
}

fn fiql_map(f: &str) -> Option<target_filter::Column> {
    match f {
        "id" => Some(target_filter::Column::Id),
        "name" => Some(target_filter::Column::Name),
        _ => None,
    }
}

pub fn filter_rest(
    f: &target_filter::Model,
    linked: Option<&auto_assignment::Model>,
    base: &str,
) -> TargetFilterRest {
    TargetFilterRest {
        id: f.id,
        name: f.name.clone(),
        query: f.query.clone(),
        auto_assign_distribution_set: linked.map(|a| a.ds_id),
        auto_assign_action_type: linked.map(|a| a.action_type.clone()),
        created_at: f.created_at,
        last_modified_at: f.updated_at,
        links: serde_json::json!({
            "self": {"href": format!("{base}/rest/v1/targetfilters/{}", f.id)},
            "autoAssignDS": {
                "href": format!("{base}/rest/v1/targetfilters/{}/autoAssignDS", f.id)
            }
        }),
    }
}

async fn find(st: &AppState, id: i64) -> Result<target_filter::Model, AppError> {
    target_filter::Entity::find_by_id(id)
        .one(&st.db)
        .await?
        .ok_or(AppError::NotFound("target filter"))
}

/// Parses and compiles the FIQL query against the target field map so bad
/// queries are rejected at write time with a hawkBit-style 400.
fn validate_query(q: &str) -> Result<(), AppError> {
    crate::api::mgmt::targets::condition(q)?;
    Ok(())
}

pub async fn create(
    State(st): State<AppState>,
    MgmtBase(base): MgmtBase,
    Json(body): Json<TargetFilterCreate>,
) -> Result<(StatusCode, Json<TargetFilterRest>), AppError> {
    validate_query(&body.query)?;
    if target_filter::Entity::find()
        .filter(target_filter::Column::Name.eq(&body.name))
        .one(&st.db)
        .await?
        .is_some()
    {
        return Err(AppError::Conflict(format!(
            "target filter {} already exists",
            body.name
        )));
    }
    let now = now_ms();
    let f = target_filter::ActiveModel {
        name: Set(body.name),
        query: Set(body.query),
        created_at: Set(now),
        updated_at: Set(now),
        ..Default::default()
    }
    .insert(&st.db)
    .await?;
    Ok((StatusCode::CREATED, Json(filter_rest(&f, None, &base))))
}

pub async fn list(
    State(st): State<AppState>,
    MgmtBase(base): MgmtBase,
    Query(p): Query<ListParams>,
) -> Result<Json<Paged<TargetFilterRest>>, AppError> {
    let mut sel = target_filter::Entity::find();
    if let Some(q) = &p.q {
        let expr = crate::fiql::parse(q).map_err(AppError::BadRequest)?;
        sel = sel.filter(crate::fiql::to_condition(&expr, &fiql_map)?);
    }
    sel = apply_sort(sel, &p.sort, &fiql_map)?;
    let (rows, total) = page(&st.db, sel, &p).await?;
    let linked = aa::linked_many(&st, rows.iter().map(|f| f.id).collect()).await?;
    Ok(Json(Paged::new(
        rows.iter()
            .map(|f| filter_rest(f, linked.get(&f.id), &base))
            .collect(),
        total,
    )))
}

pub async fn get_one(
    State(st): State<AppState>,
    MgmtBase(base): MgmtBase,
    Path(id): Path<i64>,
) -> Result<Json<TargetFilterRest>, AppError> {
    let f = find(&st, id).await?;
    let linked = aa::linked(&st, f.id).await?;
    Ok(Json(filter_rest(&f, linked.as_ref(), &base)))
}

pub async fn update(
    State(st): State<AppState>,
    MgmtBase(base): MgmtBase,
    Path(id): Path<i64>,
    Json(u): Json<TargetFilterUpdate>,
) -> Result<Json<TargetFilterRest>, AppError> {
    let old = find(&st, id).await?;
    if let Some(query) = &u.query {
        validate_query(query)?;
    }
    if let Some(name) = &u.name {
        aa::check_filter_rename(&st, id, name).await?;
    }
    let mut am: target_filter::ActiveModel = old.clone().into();
    if let Some(name) = u.name {
        am.name = Set(name);
    }
    if let Some(query) = u.query {
        am.query = Set(query);
    }
    am.updated_at = Set(now_ms());
    let f = am.update(&st.db).await?;
    aa::follow_filter_update(&st, &old, &f).await?;
    let linked = aa::linked(&st, f.id).await?;
    Ok(Json(filter_rest(&f, linked.as_ref(), &base)))
}

pub async fn delete(
    State(st): State<AppState>,
    Path(id): Path<i64>,
) -> Result<StatusCode, AppError> {
    let f = find(&st, id).await?;
    aa::delete_for_filter(&st, f.id).await?;
    f.delete(&st.db).await?;
    Ok(StatusCode::OK)
}

pub async fn get_auto_assign(
    State(st): State<AppState>,
    MgmtBase(base): MgmtBase,
    Path(id): Path<i64>,
) -> Result<Response, AppError> {
    let f = find(&st, id).await?;
    let ds_id = aa::linked(&st, f.id).await?.map(|a| a.ds_id);
    match ds_rest_for(&st, ds_id, &base).await? {
        Some(v) => Ok(Json(v).into_response()),
        None => Ok(StatusCode::NO_CONTENT.into_response()),
    }
}

pub async fn set_auto_assign(
    State(st): State<AppState>,
    MgmtBase(base): MgmtBase,
    Path(id): Path<i64>,
    Json(body): Json<AutoAssignRequest>,
) -> Result<Json<TargetFilterRest>, AppError> {
    let f = find(&st, id).await?;
    let ds = distribution_set::Entity::find_by_id(body.id)
        .one(&st.db)
        .await?
        .ok_or(AppError::NotFound("distribution set"))?;
    if !ds.complete {
        return Err(AppError::BadRequest(
            "distribution set is incomplete".into(),
        ));
    }
    let action_type = match body.action_type.as_deref() {
        None | Some("forced") => "forced",
        Some("soft") => "soft",
        Some(other) => {
            return Err(AppError::BadRequest(format!(
                "unsupported action type: {other}"
            )));
        }
    };
    // Assigns to every currently matching target immediately, unless the
    // approval gate holds it back.
    let linked = aa::replace_for_filter(&st, &f, ds.id, action_type).await?;
    Ok(Json(filter_rest(&f, Some(&linked), &base)))
}

pub async fn delete_auto_assign(
    State(st): State<AppState>,
    MgmtBase(base): MgmtBase,
    Path(id): Path<i64>,
) -> Result<Json<TargetFilterRest>, AppError> {
    let f = find(&st, id).await?;
    aa::delete_for_filter(&st, f.id).await?;
    Ok(Json(filter_rest(&f, None, &base)))
}
