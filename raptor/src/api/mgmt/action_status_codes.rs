//! Action status code catalogue (`/rest/v1/action-status-codes`, hawkBit
//! 1.2.1): names and severities for device-reported codes, and the list of
//! reported codes with no entry. Linked to `action_status.code` by value only,
//! so feedback with an unknown code is still accepted.

use super::MgmtBase;
use super::mappers::action_status_code_rest;
use crate::api::paging::{ListParams, Paged, apply_sort, page};
use crate::entity::{action_status, action_status_code};
use crate::error::AppError;
use crate::state::AppState;
use crate::util::now_ms;
use axum::Json;
use axum::Router;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::routing::get;
use raptor_api_types::{
    ActionStatusCodeCreate, ActionStatusCodeRest, ActionStatusCodeSeverity, ActionStatusCodeUpdate,
    UndocumentedActionStatusCode,
};
use sea_orm::sea_query::Query as SqlQuery;
use sea_orm::{
    ActiveModelTrait, ActiveValue::Set, ColumnTrait, EntityTrait, ModelTrait, PaginatorTrait,
    QueryFilter, QueryOrder, QuerySelect,
};

/// hawkBit's `NamedEntity` column sizes.
const NAME_MAX: usize = 128;
const DESCRIPTION_MAX: usize = 512;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/rest/v1/action-status-codes", get(list).post(create))
        .route(
            "/rest/v1/action-status-codes/undocumented",
            get(undocumented),
        )
        .route(
            "/rest/v1/action-status-codes/{id}",
            get(get_one).put(update).delete(delete),
        )
}

fn column(f: &str) -> Option<action_status_code::Column> {
    match f {
        "code" => Some(action_status_code::Column::Code),
        "name" => Some(action_status_code::Column::Name),
        "severity" => Some(action_status_code::Column::Severity),
        _ => None,
    }
}

/// `severity` is stored as its level, so `severity==warn` compares numbers.
fn severity_level(v: &str) -> Result<String, AppError> {
    ActionStatusCodeSeverity::ALL
        .iter()
        .position(|s| s.as_str().eq_ignore_ascii_case(v))
        .map(|i| i.to_string())
        .ok_or_else(|| AppError::BadRequest(format!("unknown severity: {v}")))
}

fn level(s: ActionStatusCodeSeverity) -> i32 {
    s as i32
}

fn check_text(name: Option<&str>, description: Option<&str>) -> Result<(), AppError> {
    if let Some(n) = name {
        if n.trim().is_empty() {
            return Err(AppError::BadRequest("name must not be blank".into()));
        }
        if n.chars().count() > NAME_MAX {
            return Err(AppError::BadRequest(format!(
                "name is longer than {NAME_MAX} characters"
            )));
        }
    }
    if description.is_some_and(|d| d.chars().count() > DESCRIPTION_MAX) {
        return Err(AppError::BadRequest(format!(
            "description is longer than {DESCRIPTION_MAX} characters"
        )));
    }
    Ok(())
}

async fn find(st: &AppState, id: i64) -> Result<action_status_code::Model, AppError> {
    action_status_code::Entity::find_by_id(id)
        .one(&st.db)
        .await?
        .ok_or(AppError::NotFound("action status code"))
}

pub async fn list(
    State(st): State<AppState>,
    MgmtBase(base): MgmtBase,
    Query(p): Query<ListParams>,
) -> Result<Json<Paged<ActionStatusCodeRest>>, AppError> {
    let mut sel = action_status_code::Entity::find();
    if let Some(q) = p.q.as_deref().filter(|q| !q.trim().is_empty()) {
        let expr = crate::fiql::parse(q).map_err(AppError::BadRequest)?;
        let severity = |field: &str, op: &crate::fiql::Op, values: &[String]| {
            (field == "severity").then(|| {
                let levels = values
                    .iter()
                    .map(|v| severity_level(v))
                    .collect::<Result<Vec<_>, _>>()?;
                crate::fiql::cmp_expr(action_status_code::Column::Severity, op, &levels)
            })
        };
        sel = sel.filter(crate::fiql::to_condition_ext(&expr, &column, &severity)?);
    }
    sel = match &p.sort {
        Some(_) => apply_sort(sel, &p.sort, &column)?,
        None => sel.order_by_asc(action_status_code::Column::Code),
    };
    let (rows, total) = page(&st.db, sel, &p).await?;
    Ok(Json(Paged::new(
        rows.iter()
            .map(|c| action_status_code_rest(c, &base))
            .collect(),
        total,
    )))
}

pub async fn get_one(
    State(st): State<AppState>,
    MgmtBase(base): MgmtBase,
    Path(id): Path<i64>,
) -> Result<Json<ActionStatusCodeRest>, AppError> {
    Ok(Json(action_status_code_rest(&find(&st, id).await?, &base)))
}

pub async fn create(
    State(st): State<AppState>,
    MgmtBase(base): MgmtBase,
    Json(body): Json<ActionStatusCodeCreate>,
) -> Result<(StatusCode, Json<ActionStatusCodeRest>), AppError> {
    check_text(Some(&body.name), body.description.as_deref())?;
    if action_status_code::Entity::find()
        .filter(action_status_code::Column::Code.eq(body.code))
        .one(&st.db)
        .await?
        .is_some()
    {
        return Err(AppError::Conflict(format!(
            "action status code {} already exists",
            body.code
        )));
    }
    let now = now_ms();
    let c = action_status_code::ActiveModel {
        code: Set(body.code),
        name: Set(body.name),
        description: Set(body.description),
        severity: Set(level(body.severity.unwrap_or_default())),
        created_at: Set(now),
        updated_at: Set(now),
        ..Default::default()
    }
    .insert(&st.db)
    .await?;
    Ok((
        StatusCode::CREATED,
        Json(action_status_code_rest(&c, &base)),
    ))
}

pub async fn update(
    State(st): State<AppState>,
    MgmtBase(base): MgmtBase,
    Path(id): Path<i64>,
    Json(u): Json<ActionStatusCodeUpdate>,
) -> Result<Json<ActionStatusCodeRest>, AppError> {
    check_text(u.name.as_deref(), u.description.as_deref())?;
    let c = find(&st, id).await?;
    let mut am: action_status_code::ActiveModel = c.into();
    if let Some(n) = u.name {
        am.name = Set(n);
    }
    if let Some(d) = u.description {
        am.description = Set(Some(d));
    }
    if let Some(s) = u.severity {
        am.severity = Set(level(s));
    }
    am.updated_at = Set(now_ms());
    let c = am.update(&st.db).await?;
    Ok(Json(action_status_code_rest(&c, &base)))
}

/// Action history is untouched: a code still on a status is undocumented again.
pub async fn delete(
    State(st): State<AppState>,
    Path(id): Path<i64>,
) -> Result<StatusCode, AppError> {
    find(&st, id).await?.delete(&st.db).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Distinct codes on action statuses with no catalogue entry, ascending.
/// Paged like hawkBit; `q` and `sort` are not supported there either.
pub async fn undocumented(
    State(st): State<AppState>,
    Query(p): Query<ListParams>,
) -> Result<Json<Paged<UndocumentedActionStatusCode>>, AppError> {
    let documented = SqlQuery::select()
        .column(action_status_code::Column::Code)
        .from(action_status_code::Entity)
        .to_owned();
    let sel = action_status::Entity::find()
        .select_only()
        .column(action_status::Column::Code)
        .distinct()
        .filter(action_status::Column::Code.is_not_null())
        .filter(action_status::Column::Code.not_in_subquery(documented));
    let total = sel.clone().count(&st.db).await?;
    let codes: Vec<i32> = sel
        .order_by_asc(action_status::Column::Code)
        .offset(p.offset)
        .limit(p.limit)
        .into_tuple()
        .all(&st.db)
        .await?;
    Ok(Json(Paged::new(
        codes
            .into_iter()
            .map(|code| UndocumentedActionStatusCode { code })
            .collect(),
        total,
    )))
}
