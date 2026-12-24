//! Distribution set CRUD (`/rest/v1/distributionsets`), module assignment, and
//! invalidation. Metadata sub-resources live in `metadata`.

use super::MgmtBase;
use super::mappers::{DsRest, SmRest, ds_rest};
use super::software_modules::type_keys;
use crate::api::paging::{ListParams, Paged, apply_sort, page};
use crate::domain::distribution_set::CancelMode;
use crate::entity::{
    action, distribution_set, distribution_set_type, ds_module, ds_type_module, software_module,
};
use crate::error::AppError;
use crate::fiql::Op;
use crate::state::AppState;
use crate::util::now_ms;
use axum::Json;
use axum::Router;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::routing::{get, post};
use raptor_api_types::{DsCreate, DsInvalidate, DsUpdate, ModuleRef};
use sea_orm::sea_query::{Expr as SqlExpr, Query as SqlQuery, SelectStatement, SimpleExpr};
use sea_orm::{
    ActiveModelTrait, ActiveValue::Set, ColumnTrait, EntityTrait, ExprTrait, PaginatorTrait,
    QueryFilter, TransactionTrait,
};
use std::collections::HashSet;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/rest/v1/distributionsets", post(create).get(list))
        .route(
            "/rest/v1/distributionsets/{id}",
            get(get_one).put(update).delete(delete),
        )
        .route(
            "/rest/v1/distributionsets/{id}/assignedSM",
            post(assign_modules).get(assigned_modules),
        )
        .route(
            "/rest/v1/distributionsets/{id}/invalidate",
            post(invalidate),
        )
}

pub fn fiql_map(f: &str) -> Option<distribution_set::Column> {
    match f {
        "id" => Some(distribution_set::Column::Id),
        "name" => Some(distribution_set::Column::Name),
        "version" => Some(distribution_set::Column::Version),
        "description" => Some(distribution_set::Column::Description),
        "complete" => Some(distribution_set::Column::Complete),
        _ => None,
    }
}

/// Compiles a FIQL query over distribution sets, including the joined `tag`
/// (`tag==beta`, `tag.id==3`) and `type` (`type==os`, `type.id==1`) fields.
pub fn condition(q: &str) -> Result<sea_orm::Condition, AppError> {
    let expr = crate::fiql::parse(q).map_err(AppError::BadRequest)?;
    let virtual_field = |field: &str, op: &Op, values: &[String]| {
        super::tags::ds_tag_field(field, op, values).or_else(|| type_field(field, op, values))
    };
    crate::fiql::to_condition_ext(&expr, &fiql_map, &virtual_field)
}

/// `fk` points at no more than one row: `fk IN (<ids>)`, where `ids` builds
/// the subquery for the (un-negated) operator it is given. `!=` and `=out=`
/// become "not one of those rows, or none", matching hawkBit, whose left join
/// lets a null reference satisfy a negation.
fn to_one(
    fk: SqlExpr,
    op: Op,
    ids: impl FnOnce(Op) -> Result<SelectStatement, AppError>,
) -> Result<SimpleExpr, AppError> {
    let (positive, op) = match op {
        Op::Ne => (false, Op::Eq),
        Op::Out => (false, Op::In),
        op => (true, op),
    };
    let ids = ids(op)?;
    Ok(if positive {
        fk.in_subquery(ids)
    } else {
        fk.clone().is_null().or(fk.not_in_subquery(ids))
    })
}

/// The type column a distribution set's `type` field compares: `type.id`,
/// `type.name`, or the key for `type.key` and bare `type` (hawkBit's default).
/// hawkBit matches field names case-insensitively.
fn type_column(field: &str) -> Option<distribution_set_type::Column> {
    match field.to_ascii_lowercase().as_str() {
        "type" | "type.key" => Some(distribution_set_type::Column::Key),
        "type.id" => Some(distribution_set_type::Column::Id),
        "type.name" => Some(distribution_set_type::Column::Name),
        _ => None,
    }
}

/// `distribution_set.type_id IN (SELECT id FROM distribution_set_type WHERE …)`.
fn type_expr(
    col: distribution_set_type::Column,
    op: Op,
    values: &[String],
) -> Result<SimpleExpr, AppError> {
    let fk = SqlExpr::col((distribution_set::Entity, distribution_set::Column::TypeId));
    to_one(fk, op, |op| {
        Ok(SqlQuery::select()
            .column(distribution_set_type::Column::Id)
            .from(distribution_set_type::Entity)
            .and_where(crate::fiql::cmp_expr(col, &op, values)?)
            .to_owned())
    })
}

fn type_field(field: &str, op: &Op, values: &[String]) -> Option<Result<SimpleExpr, AppError>> {
    Some(type_expr(type_column(field)?, *op, values))
}

/// The sub-attributes of a referenced distribution set.
#[derive(Clone, Copy)]
enum DsField {
    Own(distribution_set::Column),
    Type(distribution_set_type::Column),
}

/// `<prefix>.<sub>`: the distribution set another entity references through
/// `fk` (`assignedDS.`, `distributionSet.`, ...), queried by `id`, `name`,
/// `version` or the `type` fields. `prefix` is lowercase without the dot and
/// `field` matches case-insensitively. `None` when `field` is anything else, so
/// it reports as an unknown field.
pub fn ds_ref_field(
    prefix: &str,
    fk: SqlExpr,
    field: &str,
    op: &Op,
    values: &[String],
) -> Option<Result<SimpleExpr, AppError>> {
    let lower = field.to_ascii_lowercase();
    let sub = lower.strip_prefix(prefix)?.strip_prefix('.')?;
    let attr = match sub {
        "id" => DsField::Own(distribution_set::Column::Id),
        "name" => DsField::Own(distribution_set::Column::Name),
        "version" => DsField::Own(distribution_set::Column::Version),
        other => DsField::Type(type_column(other)?),
    };
    Some(to_one(fk, *op, |op| {
        let pred = match attr {
            DsField::Own(col) => crate::fiql::cmp_expr(col, &op, values)?,
            DsField::Type(col) => type_expr(col, op, values)?,
        };
        Ok(SqlQuery::select()
            .column(distribution_set::Column::Id)
            .from(distribution_set::Entity)
            .and_where(pred)
            .to_owned())
    }))
}

/// A distribution set is `complete` when every mandatory software-module type of
/// its distribution-set type is represented by at least one assigned module.
/// A type with no mandatory module types is trivially complete (hawkBit).
pub async fn compute_complete(
    db: &sea_orm::DatabaseConnection,
    ds_type_id: i64,
    ds_id: i64,
) -> Result<bool, AppError> {
    let mandatory: Vec<i64> = ds_type_module::Entity::find()
        .filter(ds_type_module::Column::DsTypeId.eq(ds_type_id))
        .filter(ds_type_module::Column::Mandatory.eq(true))
        .all(db)
        .await?
        .into_iter()
        .map(|r| r.module_type_id)
        .collect();
    if mandatory.is_empty() {
        return Ok(true);
    }
    let module_ids: Vec<i64> = ds_module::Entity::find()
        .filter(ds_module::Column::DsId.eq(ds_id))
        .all(db)
        .await?
        .into_iter()
        .map(|l| l.module_id)
        .collect();
    let present: HashSet<i64> = if module_ids.is_empty() {
        HashSet::new()
    } else {
        software_module::Entity::find()
            .filter(software_module::Column::Id.is_in(module_ids))
            .all(db)
            .await?
            .into_iter()
            .map(|m| m.type_id)
            .collect()
    };
    Ok(mandatory.iter().all(|m| present.contains(m)))
}

pub async fn load_modules(st: &AppState, ds_id: i64, base: &str) -> Result<Vec<SmRest>, AppError> {
    let links = ds_module::Entity::find()
        .filter(ds_module::Column::DsId.eq(ds_id))
        .all(&st.db)
        .await?;
    let ids: Vec<i64> = links.iter().map(|l| l.module_id).collect();
    if ids.is_empty() {
        return Ok(vec![]);
    }
    let keys = type_keys(&st.db).await?;
    let mods = software_module::Entity::find()
        .filter(software_module::Column::Id.is_in(ids))
        .all(&st.db)
        .await?;
    Ok(mods
        .iter()
        .map(|m| {
            super::mappers::sm_rest(
                m,
                keys.get(&m.type_id).map(String::as_str).unwrap_or("?"),
                base,
            )
        })
        .collect())
}

pub async fn ds_with_modules(
    st: &AppState,
    ds: &distribution_set::Model,
    base: &str,
) -> Result<DsRest, AppError> {
    let ty = distribution_set_type::Entity::find_by_id(ds.type_id)
        .one(&st.db)
        .await?
        .map(|t| t.key)
        .unwrap_or_else(|| "?".into());
    let modules = load_modules(st, ds.id, base).await?;
    Ok(ds_rest(ds, &ty, modules, base))
}

pub async fn create(
    State(st): State<AppState>,
    MgmtBase(base): MgmtBase,
    Json(body): Json<Vec<DsCreate>>,
) -> Result<(StatusCode, Json<Vec<DsRest>>), AppError> {
    // Phase 1: Validate all items first (no writes)
    let mut seen = HashSet::new();
    for c in &body {
        let key = (c.name.as_str(), c.version.as_str());
        if !seen.insert(key) {
            return Err(AppError::Conflict(format!(
                "duplicate distribution set {}:{} in request",
                c.name, c.version
            )));
        }

        // Check type key exists
        let _ty = distribution_set_type::Entity::find()
            .filter(distribution_set_type::Column::Key.eq(&c.ds_type))
            .one(&st.db)
            .await?
            .ok_or_else(|| {
                AppError::BadRequest(format!("unknown distribution set type: {}", c.ds_type))
            })?;

        // Check (name, version) uniqueness in DB
        match distribution_set::Entity::find()
            .filter(distribution_set::Column::Name.eq(&c.name))
            .filter(distribution_set::Column::Version.eq(&c.version))
            .one(&st.db)
            .await
        {
            Ok(Some(_)) => {
                return Err(AppError::Conflict(format!(
                    "distribution set {}:{} already exists",
                    c.name, c.version
                )));
            }
            Ok(None) => {}
            Err(e) => return Err(AppError::from(e)),
        }

        // A new set starts empty, so the request is the whole count.
        crate::domain::quota::assert_quota(
            0,
            c.modules.len() as u64,
            st.cfg.quota.max_software_modules_per_distribution_set,
            "software module",
            &format!("distribution set {}", c.name),
        )?;

        // Check all referenced modules exist
        for m in &c.modules {
            software_module::Entity::find_by_id(m.id)
                .one(&st.db)
                .await?
                .ok_or(AppError::NotFound("software module"))?;
        }
    }

    // Phase 2: Insert all items
    let mut out = Vec::with_capacity(body.len());
    for c in body {
        let ty = distribution_set_type::Entity::find()
            .filter(distribution_set_type::Column::Key.eq(&c.ds_type))
            .one(&st.db)
            .await?
            .ok_or_else(|| {
                AppError::BadRequest(format!("unknown distribution set type: {}", c.ds_type))
            })?;
        let now = now_ms();
        let ds = distribution_set::ActiveModel {
            type_id: Set(ty.id),
            name: Set(c.name),
            version: Set(c.version),
            description: Set(c.description),
            required_migration_step: Set(c.required_migration_step),
            complete: Set(false),
            created_at: Set(now),
            updated_at: Set(now),
            ..Default::default()
        }
        .insert(&st.db)
        .await?;
        for m in &c.modules {
            ds_module::ActiveModel {
                ds_id: Set(ds.id),
                module_id: Set(m.id),
            }
            .insert(&st.db)
            .await?;
        }
        // Completeness derives from the type's mandatory module types.
        let complete = compute_complete(&st.db, ty.id, ds.id).await?;
        let mut am: distribution_set::ActiveModel = ds.into();
        am.complete = Set(complete);
        let ds = am.update(&st.db).await?;
        out.push(ds_with_modules(&st, &ds, &base).await?);
    }
    Ok((StatusCode::CREATED, Json(out)))
}

pub async fn list(
    State(st): State<AppState>,
    MgmtBase(base): MgmtBase,
    Query(p): Query<ListParams>,
) -> Result<Json<Paged<DsRest>>, AppError> {
    let mut sel = distribution_set::Entity::find();
    if let Some(q) = &p.q {
        sel = sel.filter(condition(q)?);
    }
    sel = apply_sort(sel, &p.sort, &fiql_map)?;
    let (rows, total) = page(&st.db, sel, &p).await?;
    let mut content = Vec::with_capacity(rows.len());
    for ds in &rows {
        content.push(ds_with_modules(&st, ds, &base).await?);
    }
    Ok(Json(Paged::new(content, total)))
}

pub async fn get_one(
    State(st): State<AppState>,
    MgmtBase(base): MgmtBase,
    Path(id): Path<i64>,
) -> Result<Json<DsRest>, AppError> {
    let ds = distribution_set::Entity::find_by_id(id)
        .one(&st.db)
        .await?
        .ok_or(AppError::NotFound("distribution set"))?;
    Ok(Json(ds_with_modules(&st, &ds, &base).await?))
}

pub async fn update(
    State(st): State<AppState>,
    MgmtBase(base): MgmtBase,
    Path(id): Path<i64>,
    Json(body): Json<DsUpdate>,
) -> Result<Json<DsRest>, AppError> {
    let ds = distribution_set::Entity::find_by_id(id)
        .one(&st.db)
        .await?
        .ok_or(AppError::NotFound("distribution set"))?;

    let new_name = body.name.clone().unwrap_or_else(|| ds.name.clone());
    let new_version = body.version.clone().unwrap_or_else(|| ds.version.clone());
    // Keep (name, version) unique if either changed.
    if new_name != ds.name || new_version != ds.version {
        let clash = distribution_set::Entity::find()
            .filter(distribution_set::Column::Name.eq(&new_name))
            .filter(distribution_set::Column::Version.eq(&new_version))
            .one(&st.db)
            .await?
            .is_some_and(|other| other.id != ds.id);
        if clash {
            return Err(AppError::Conflict(format!(
                "distribution set {new_name}:{new_version} already exists"
            )));
        }
    }

    let mut am: distribution_set::ActiveModel = ds.into();
    if body.name.is_some() {
        am.name = Set(new_name);
    }
    if body.version.is_some() {
        am.version = Set(new_version);
    }
    if let Some(d) = body.description {
        am.description = Set(Some(d));
    }
    if let Some(r) = body.required_migration_step {
        am.required_migration_step = Set(r);
    }
    am.updated_at = Set(now_ms());
    let ds = am.update(&st.db).await?;
    Ok(Json(ds_with_modules(&st, &ds, &base).await?))
}

/// `POST /rest/v1/distributionsets/{id}/invalidate` — see
/// [`crate::domain::distribution_set::invalidate`] for what invalidation does.
pub async fn invalidate(
    State(st): State<AppState>,
    Path(id): Path<i64>,
    Json(body): Json<DsInvalidate>,
) -> Result<StatusCode, AppError> {
    let mode = CancelMode::parse(body.action_cancelation_type.as_deref())?;
    crate::domain::distribution_set::invalidate(&st, id, mode, body.cancel_rollouts).await?;
    Ok(StatusCode::OK)
}

pub async fn delete(
    State(st): State<AppState>,
    Path(id): Path<i64>,
) -> Result<StatusCode, AppError> {
    let ds = distribution_set::Entity::find_by_id(id)
        .one(&st.db)
        .await?
        .ok_or(AppError::NotFound("distribution set"))?;
    let refs = action::Entity::find()
        .filter(action::Column::DsId.eq(ds.id))
        .count(&st.db)
        .await?;
    if refs > 0 {
        return Err(AppError::Conflict(
            "distribution set is referenced by actions".into(),
        ));
    }
    // Cleanup may have removed the actions that guarded this, so targets can
    // still point here (#181).
    let txn = st.db.begin().await?;
    let (touched, _) = crate::domain::distribution_set::delete_rows(&txn, ds.id).await?;
    txn.commit().await?;
    for cid in &touched {
        crate::domain::deployment::publish_target(&st, cid);
    }
    Ok(StatusCode::OK)
}

pub async fn assign_modules(
    State(st): State<AppState>,
    Path(id): Path<i64>,
    Json(mods): Json<Vec<ModuleRef>>,
) -> Result<StatusCode, AppError> {
    let ds = distribution_set::Entity::find_by_id(id)
        .one(&st.db)
        .await?
        .ok_or(AppError::NotFound("distribution set"))?;
    // Counted against what the set already holds. Modules already assigned are
    // skipped below rather than duplicated, so this can reject a request that
    // would in fact have been a partial no-op — the same conservative reading
    // hawkBit's `assertAssignmentQuota` takes of a requested count.
    let existing = ds_module::Entity::find()
        .filter(ds_module::Column::DsId.eq(ds.id))
        .count(&st.db)
        .await?;
    crate::domain::quota::assert_quota(
        existing,
        mods.len() as u64,
        st.cfg.quota.max_software_modules_per_distribution_set,
        "software module",
        &format!("distribution set {id}"),
    )?;
    for m in &mods {
        software_module::Entity::find_by_id(m.id)
            .one(&st.db)
            .await?
            .ok_or(AppError::NotFound("software module"))?;
        let exists = ds_module::Entity::find()
            .filter(ds_module::Column::DsId.eq(ds.id))
            .filter(ds_module::Column::ModuleId.eq(m.id))
            .one(&st.db)
            .await?;
        if exists.is_none() {
            ds_module::ActiveModel {
                ds_id: Set(ds.id),
                module_id: Set(m.id),
            }
            .insert(&st.db)
            .await?;
        }
    }
    let complete = compute_complete(&st.db, ds.type_id, ds.id).await?;
    let mut am: distribution_set::ActiveModel = ds.into();
    am.complete = Set(complete);
    am.updated_at = Set(now_ms());
    am.update(&st.db).await?;
    Ok(StatusCode::OK)
}

pub async fn assigned_modules(
    State(st): State<AppState>,
    MgmtBase(base): MgmtBase,
    Path(id): Path<i64>,
    Query(_p): Query<ListParams>,
) -> Result<Json<Paged<SmRest>>, AppError> {
    distribution_set::Entity::find_by_id(id)
        .one(&st.db)
        .await?
        .ok_or(AppError::NotFound("distribution set"))?;
    let mods = load_modules(&st, id, &base).await?;
    let total = mods.len() as u64;
    Ok(Json(Paged::new(mods, total)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entity::target;
    use sea_orm::{QueryTrait, sea_query::SimpleExpr};

    fn target_sql(q: &str) -> String {
        target::Entity::find()
            .filter(crate::api::mgmt::targets::condition(q).unwrap())
            .build(sea_orm::DatabaseBackend::Sqlite)
            .to_string()
    }

    #[test]
    fn nested_type_defaults_to_the_key() {
        let s = target_sql("assignedDS.type==os");
        assert_eq!(s, target_sql("assignedDS.type.key==os"));
        assert!(
            s.contains("\"target\".\"assigned_ds_id\" IN (SELECT"),
            "{s}"
        );
        assert!(
            s.contains("LOWER(\"distribution_set_type\".\"key\") = 'os'"),
            "{s}"
        );
    }

    #[test]
    fn id_sub_attribute_is_numeric() {
        let s = target_sql("installedDS.id==7");
        assert!(s.contains("\"distribution_set\".\"id\" = 7"), "{s}");
        assert!(matches!(
            crate::api::mgmt::targets::condition("installedDS.id==x"),
            Err(AppError::BadRequest(_))
        ));
    }

    #[test]
    fn negation_also_matches_no_reference() {
        let s = target_sql("assignedDS.name!=a");
        assert!(
            s.contains("\"target\".\"assigned_ds_id\" IS NULL OR \"target\".\"assigned_ds_id\" NOT IN (SELECT"),
            "{s}"
        );
        // The inner comparison stays positive.
        assert!(
            s.contains("LOWER(\"distribution_set\".\"name\") = 'a'"),
            "{s}"
        );
    }

    #[test]
    fn unknown_sub_attributes_are_not_claimed() {
        let fk = || SqlExpr::col((target::Entity, target::Column::AssignedDsId));
        let none = |field: &str| -> Option<Result<SimpleExpr, AppError>> {
            ds_ref_field("assignedds", fk(), field, &Op::Eq, &["1".into()])
        };
        for field in [
            "assignedDS",
            "assignedDS.",
            "assignedDS.bogus",
            "assignedDS.type.x",
        ] {
            assert!(none(field).is_none(), "{field}");
        }
        assert!(none("ASSIGNEDDS.TYPE.NAME").is_some());
    }
}
