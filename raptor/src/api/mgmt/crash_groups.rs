//! Crash groups (`/rest/v1/crashgroups`) and a set's health
//! (`/rest/v1/distributionsets/{id}/health`), raptor extensions. Served whether
//! or not `[diagnostics]` is enabled, like the reports they summarise.

use super::MgmtBase;
use super::diagnostics::{crash_column, filtered};
use super::mappers::{crash_group_rest, crash_report_rest, ds_health_rest};
use super::targets::ds_refs;
use crate::api::paging::{ListParams, Paged, apply_sort, page};
use crate::domain::health;
use crate::entity::{crash_group, crash_group_target, crash_report, distribution_set, target};
use crate::error::AppError;
use crate::fiql::Op;
use crate::state::AppState;
use axum::Json;
use axum::Router;
use axum::extract::{Path, Query, State};
use axum::routing::get;
use raptor_api_types::{CrashGroupRest, CrashReportRest, DsHealthRest, DsRef};
use sea_orm::sea_query::{Expr, Query as SqlQuery, SimpleExpr};
use sea_orm::{ColumnTrait, EntityTrait, QueryFilter, QueryOrder, QuerySelect};
use std::collections::{BTreeMap, HashMap};

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/rest/v1/crashgroups", get(list))
        .route("/rest/v1/crashgroups/{id}", get(get_one))
        .route("/rest/v1/crashgroups/{id}/crashes", get(crashes))
        .route("/rest/v1/distributionsets/{id}/health", get(ds_health))
}

fn column(f: &str) -> Option<crash_group::Column> {
    use crash_group::Column as C;
    Some(match f {
        "id" => C::Id,
        "title" => C::Title,
        "program" => C::Program,
        "signal" => C::Signal,
        "count" => C::Count,
        "affectedTargets" => C::AffectedTargets,
        "firstSeen" => C::FirstSeen,
        "lastSeen" => C::LastSeen,
        _ => return None,
    })
}

/// `distributionSetId`: groups with a crash on a matching set. `!=` and `=out=`
/// mean "no crash on any of those", as for tags.
fn ds_field(field: &str, op: &Op, values: &[String]) -> Option<Result<SimpleExpr, AppError>> {
    use crash_group_target::Column as T;
    if field != "distributionSetId" {
        return None;
    }
    let (positive, op) = match op {
        Op::Ne => (false, Op::Eq),
        Op::Out => (false, Op::In),
        op => (true, *op),
    };
    Some(crate::fiql::cmp_expr(T::DsId, &op, values).map(|cond| {
        let groups = SqlQuery::select()
            .column(T::GroupId)
            .from(crash_group_target::Entity)
            .and_where(cond)
            // `0` is "no set installed", not an id.
            .and_where(T::DsId.ne(0))
            .to_owned();
        let id = Expr::col((crash_group::Entity, crash_group::Column::Id));
        super::tags::membership(id, groups, positive)
    }))
}

async fn list(
    State(st): State<AppState>,
    MgmtBase(base): MgmtBase,
    Query(p): Query<ListParams>,
) -> Result<Json<Paged<CrashGroupRest>>, AppError> {
    let mut sel = crash_group::Entity::find();
    if let Some(q) = p.q.as_deref().filter(|q| !q.trim().is_empty()) {
        let expr = crate::fiql::parse(q).map_err(AppError::BadRequest)?;
        sel = sel.filter(crate::fiql::to_condition_ext(&expr, &column, &ds_field)?);
    }
    sel = match &p.sort {
        Some(_) => apply_sort(sel, &p.sort, &column)?,
        None => sel.order_by_desc(crash_group::Column::LastSeen),
    };
    // Counts tie often; without this a group can show on two pages.
    sel = sel.order_by_desc(crash_group::Column::Id);
    let (rows, total) = page(&st.db, sel, &p).await?;
    let mut sets = affected_sets(&st, &rows).await?;
    Ok(Json(Paged::new(
        rows.iter()
            .map(|g| crash_group_rest(g, sets.remove(&g.id).unwrap_or_default(), &base))
            .collect(),
        total,
    )))
}

async fn get_one(
    State(st): State<AppState>,
    MgmtBase(base): MgmtBase,
    Path(id): Path<i64>,
) -> Result<Json<CrashGroupRest>, AppError> {
    let g = find(&st, id).await?;
    let sets = affected_sets(&st, std::slice::from_ref(&g))
        .await?
        .remove(&id)
        .unwrap_or_default();
    Ok(Json(crash_group_rest(&g, sets, &base)))
}

async fn crashes(
    State(st): State<AppState>,
    MgmtBase(base): MgmtBase,
    Path(id): Path<i64>,
    Query(p): Query<ListParams>,
) -> Result<Json<Paged<CrashReportRest>>, AppError> {
    find(&st, id).await?;
    let sel = crash_report::Entity::find().filter(crash_report::Column::GroupId.eq(id));
    let sel = filtered(sel, &p, &crash_column, crash_report::Column::Id)?;
    let (rows, total) = page(&st.db, sel, &p).await?;
    let cids: HashMap<i64, String> = target::Entity::find()
        .filter(target::Column::Id.is_in(rows.iter().map(|r| r.target_id)))
        .all(&st.db)
        .await?
        .into_iter()
        .map(|t| (t.id, t.controller_id))
        .collect();
    Ok(Json(Paged::new(
        rows.iter()
            // A report whose target was deleted since the page was read is gone too.
            .filter_map(|r| Some(crash_report_rest(r, cids.get(&r.target_id)?, &base)))
            .collect(),
        total,
    )))
}

async fn ds_health(
    State(st): State<AppState>,
    Path(id): Path<i64>,
) -> Result<Json<DsHealthRest>, AppError> {
    distribution_set::Entity::find_by_id(id)
        .one(&st.db)
        .await?
        .ok_or(AppError::NotFound("distribution set"))?;
    Ok(Json(ds_health_rest(&health::totals(&st, id, None).await?)))
}

async fn find(st: &AppState, id: i64) -> Result<crash_group::Model, AppError> {
    crash_group::Entity::find_by_id(id)
        .one(&st.db)
        .await?
        .ok_or(AppError::NotFound("crash group"))
}

/// The sets each group was seen on, leaving out deleted ones.
async fn affected_sets(
    st: &AppState,
    groups: &[crash_group::Model],
) -> Result<BTreeMap<i64, Vec<DsRef>>, AppError> {
    use crash_group_target::Column as T;
    let pairs: Vec<(i64, i64)> = crash_group_target::Entity::find()
        .select_only()
        .column(T::GroupId)
        .column(T::DsId)
        .distinct()
        .filter(T::GroupId.is_in(groups.iter().map(|g| g.id)))
        .order_by_asc(T::DsId)
        .into_tuple()
        .all(&st.db)
        .await?;
    let sets = ds_refs(&st.db, pairs.iter().map(|&(_, ds)| ds).collect()).await?;
    let mut out: BTreeMap<i64, Vec<DsRef>> = BTreeMap::new();
    for (group, ds) in pairs {
        if let Some(ds) = sets.get(&ds) {
            out.entry(group).or_default().push(ds.clone());
        }
    }
    Ok(out)
}
