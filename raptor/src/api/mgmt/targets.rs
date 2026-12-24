//! Target CRUD (`/rest/v1/targets`), attributes, type assignment, and
//! auto-confirm toggles. Action/deployment sub-resources live in `actions`,
//! metadata sub-resources in `metadata`.

use super::MgmtBase;
use super::mappers::{TargetRest, target_rest};
use crate::api::paging::{ListParams, Paged, apply_sort, page};
use crate::auth::principal::Principal;
use crate::domain::version_check::{self, VersionMismatch};
use crate::entity::{
    action, distribution_set, distribution_set_type, rollout_target_group, target,
    target_attribute, target_metadata, target_tag, target_tag_assignment, target_type,
};
use crate::error::AppError;
use crate::state::AppState;
use crate::util::{now_ms, random_token};
use axum::Json;
use axum::Router;
use axum::extract::{Extension, Path, Query, State};
use axum::http::StatusCode;
use axum::routing::{get, post};
use raptor_api_types::{DsRef, TagRef, TargetCreate, TargetUpdate};
use sea_orm::{
    ActiveModelTrait, ActiveValue::Set, ColumnTrait, DatabaseConnection, EntityTrait, ModelTrait,
    QueryFilter, TransactionTrait,
};
use std::collections::{BTreeMap, HashMap, HashSet};

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/rest/v1/targets", post(create).get(list))
        .route(
            "/rest/v1/targets/{cid}",
            get(get_one).put(update).delete(delete),
        )
        .route("/rest/v1/targets/{cid}/attributes", get(attributes))
        .route(
            "/rest/v1/targets/{cid}/targettype",
            post(assign_type).delete(unassign_type),
        )
        .route(
            "/rest/v1/targets/{cid}/autoConfirm",
            get(auto_confirm_status),
        )
        .route(
            "/rest/v1/targets/{cid}/autoConfirm/activate",
            post(activate_auto_confirm),
        )
        .route(
            "/rest/v1/targets/{cid}/autoConfirm/deactivate",
            post(deactivate_auto_confirm),
        )
}

pub fn fiql_map(f: &str) -> Option<target::Column> {
    match f {
        "id" | "controllerId" => Some(target::Column::ControllerId),
        "name" => Some(target::Column::Name),
        "description" => Some(target::Column::Description),
        "updateStatus" => Some(target::Column::UpdateStatus),
        // hawkBit's RSQL name is `group` (their polling-override docs filter
        // with `group == 'eu'`); the column behind it is `group_name`.
        // Wildcards go through the shared `*` -> LIKE path, so
        // `q=group==plant-a/*` does hierarchical prefix matching with no
        // special-casing here.
        "group" => Some(target::Column::GroupName),
        "lastControllerRequestAt" => Some(target::Column::LastPollAt),
        "address" => Some(target::Column::Address),
        // hawkBit 1.1's RSQL field is `AUTOCONFIRM` (matched
        // case-insensitively server-side; spelled camelCase here to match
        // this map's convention). hawkBit models it as a `@OneToMany`
        // relation and needs a LEFT JOIN + NULL check to fake a boolean
        // (eclipse-hawkbit/hawkbit#3145); raptor already stores it as a
        // plain column, so it's a direct comparison like `active` on
        // actions — no join needed.
        "autoConfirm" => Some(target::Column::AutoConfirm),
        _ => None,
    }
}

/// Compiles `attribute.<key>==<value>` into
/// `target.id IN (SELECT target_id FROM target_attribute
///                WHERE key = '<key>' AND value <op> <value>)`.
/// An unknown key simply matches no rows, since attributes are free-form and
/// vary by device class.
fn target_attribute_field(
    field: &str,
    op: crate::fiql::Op,
    values: &[String],
) -> Option<Result<sea_orm::sea_query::SimpleExpr, AppError>> {
    let key = field.strip_prefix("attribute.")?;
    Some(super::tags::tag_op(op).and_then(|(positive, value_op)| {
        let owners = sea_orm::sea_query::Query::select()
            .column(target_attribute::Column::TargetId)
            .from(target_attribute::Entity)
            .and_where(target_attribute::Column::Key.eq(key))
            .and_where(crate::fiql::cmp_expr(
                target_attribute::Column::Value,
                &value_op,
                values,
            )?)
            .to_owned();
        Ok(super::tags::membership(
            sea_orm::sea_query::Expr::col((target::Entity, target::Column::Id)),
            owners,
            positive,
        ))
    }))
}

/// `assignedDS.<sub>` / `installedDS.<sub>`: the set a target references, by
/// `id`, `name`, `version` or type (see [`super::distribution_sets::ds_ref_field`]).
fn target_ds_field(
    field: &str,
    op: &crate::fiql::Op,
    values: &[String],
) -> Option<Result<sea_orm::sea_query::SimpleExpr, AppError>> {
    use super::distribution_sets::ds_ref_field;
    let fk = |col| sea_orm::sea_query::Expr::col((target::Entity, col));
    ds_ref_field(
        "assignedds",
        fk(target::Column::AssignedDsId),
        field,
        op,
        values,
    )
    .or_else(|| {
        ds_ref_field(
            "installedds",
            fk(target::Column::InstalledDsId),
            field,
            op,
            values,
        )
    })
}

/// Compiles a FIQL query over targets. Shared by the target list, saved target
/// filters and rollouts so `tag==beta`, `assignedDS.id==3` and
/// `attribute.<key>==<value>` mean the same thing everywhere.
pub fn condition(q: &str) -> Result<sea_orm::Condition, AppError> {
    let expr = crate::fiql::parse(q).map_err(AppError::BadRequest)?;
    let virtual_field = |field: &str, op: &crate::fiql::Op, values: &[String]| {
        super::tags::target_tag_field(field, op, values)
            .or_else(|| target_ds_field(field, op, values))
            .or_else(|| target_attribute_field(field, *op, values))
    };
    crate::fiql::to_condition_ext(&expr, &fiql_map, &virtual_field)
}

pub async fn find_by_cid(db: &DatabaseConnection, cid: &str) -> Result<target::Model, AppError> {
    target::Entity::find()
        .filter(target::Column::ControllerId.eq(cid))
        .one(db)
        .await?
        .ok_or(AppError::NotFound("target"))
}

pub async fn create(
    State(st): State<AppState>,
    MgmtBase(base): MgmtBase,
    Extension(who): Extension<Principal>,
    Json(body): Json<Vec<TargetCreate>>,
) -> Result<(StatusCode, Json<Vec<TargetRest>>), AppError> {
    // Phase 1: Validate all items first
    let mut seen = HashSet::new();
    for c in &body {
        if !seen.insert(&c.controller_id) {
            return Err(AppError::Conflict(format!(
                "duplicate controllerId {} in request",
                c.controller_id
            )));
        }
        match find_by_cid(&st.db, &c.controller_id).await {
            Ok(_) => {
                return Err(AppError::Conflict(format!(
                    "target {} already exists",
                    c.controller_id
                )));
            }
            Err(AppError::NotFound(_)) => {}
            Err(e) => return Err(e),
        }
        if let Some(tt) = c.target_type {
            target_type::Entity::find_by_id(tt)
                .one(&st.db)
                .await?
                .ok_or(AppError::NotFound("target type"))?;
        }
    }

    // Phase 2: Insert all items
    let interval = st.cfg.ddi.polling_duration();
    let mut out = Vec::with_capacity(body.len());
    for c in body {
        let now = now_ms();
        let t = target::ActiveModel {
            name: Set(c.name.unwrap_or_else(|| c.controller_id.clone())),
            controller_id: Set(c.controller_id),
            description: Set(c.description),
            security_token: Set(c.security_token.unwrap_or_else(random_token)),
            update_status: Set("unknown".into()),
            type_id: Set(c.target_type),
            group_name: Set(c.group),
            auto_confirm: Set(st.cfg.ddi.auto_confirm_default),
            created_at: Set(now),
            updated_at: Set(now),
            ..Default::default()
        }
        .insert(&st.db)
        .await?;
        out.push(target_rest(&t, interval, &base, who.role));
    }
    Ok((StatusCode::CREATED, Json(out)))
}

/// The sets with these ids, by id, in two queries. Missing ones are left out.
pub(super) async fn ds_refs(
    db: &DatabaseConnection,
    ds_ids: HashSet<i64>,
) -> Result<BTreeMap<i64, DsRef>, AppError> {
    let mut sets = BTreeMap::new();
    if !ds_ids.is_empty() {
        let ds_rows = distribution_set::Entity::find()
            .filter(distribution_set::Column::Id.is_in(ds_ids))
            .all(db)
            .await?;
        let type_ids: Vec<i64> = ds_rows
            .iter()
            .map(|d| d.type_id)
            .collect::<HashSet<_>>()
            .into_iter()
            .collect();
        let type_keys: BTreeMap<i64, String> = distribution_set_type::Entity::find()
            .filter(distribution_set_type::Column::Id.is_in(type_ids))
            .all(db)
            .await?
            .into_iter()
            .map(|t| (t.id, t.key))
            .collect();
        for d in ds_rows {
            sets.insert(
                d.id,
                DsRef {
                    id: d.id,
                    name: d.name,
                    version: d.version,
                    // A set whose type row vanished is a broken invariant, not a
                    // reason to fail the whole page.
                    ds_type: type_keys.get(&d.type_id).cloned().unwrap_or_default(),
                },
            );
        }
    }
    Ok(sets)
}

/// The distribution sets and tags a batch of targets refers to, resolved in a
/// fixed three queries rather than one per row.
///
/// `target` stores `assigned_ds_id` / `installed_ds_id` as plain columns, so the
/// sets are one `IN` lookup over the distinct ids on the page, their type keys a
/// second, and the tag assignments a third. That is what makes it safe to put
/// these on a list endpoint at all — the alternative is the caller issuing a
/// request per row, which is what this exists to remove.
async fn batch_refs(
    db: &DatabaseConnection,
    models: &[target::Model],
) -> Result<(BTreeMap<i64, DsRef>, BTreeMap<i64, Vec<TagRef>>), AppError> {
    let ds_ids = models
        .iter()
        .flat_map(|t| [t.assigned_ds_id, t.installed_ds_id])
        .flatten()
        .collect();
    let sets = ds_refs(db, ds_ids).await?;

    let target_ids: Vec<i64> = models.iter().map(|t| t.id).collect();
    let mut tags: BTreeMap<i64, Vec<TagRef>> = BTreeMap::new();
    if !target_ids.is_empty() {
        let links = target_tag_assignment::Entity::find()
            .filter(target_tag_assignment::Column::TargetId.is_in(target_ids))
            .all(db)
            .await?;
        let tag_ids: Vec<i64> = links
            .iter()
            .map(|l| l.tag_id)
            .collect::<HashSet<_>>()
            .into_iter()
            .collect();
        if !tag_ids.is_empty() {
            let by_id: BTreeMap<i64, TagRef> = target_tag::Entity::find()
                .filter(target_tag::Column::Id.is_in(tag_ids))
                .all(db)
                .await?
                .into_iter()
                .map(|t| {
                    (
                        t.id,
                        TagRef {
                            id: t.id,
                            name: t.name,
                            colour: t.colour,
                        },
                    )
                })
                .collect();
            for l in links {
                if let Some(tag) = by_id.get(&l.tag_id) {
                    tags.entry(l.target_id).or_default().push(tag.clone());
                }
            }
        }
    }
    Ok((sets, tags))
}

/// Fills the additive reference fields on an already-mapped target.
fn attach_refs(
    out: &mut TargetRest,
    model: &target::Model,
    sets: &BTreeMap<i64, DsRef>,
    tags: &BTreeMap<i64, Vec<TagRef>>,
    mismatches: &HashMap<i64, VersionMismatch>,
) {
    out.installed_ds = model.installed_ds_id.and_then(|id| sets.get(&id).cloned());
    out.assigned_ds = model.assigned_ds_id.and_then(|id| sets.get(&id).cloned());
    out.tags = tags.get(&model.id).cloned().unwrap_or_default();
    out.version_mismatch = mismatches.get(&model.id).cloned();
}

pub async fn list(
    State(st): State<AppState>,
    MgmtBase(base): MgmtBase,
    Extension(who): Extension<Principal>,
    Query(p): Query<ListParams>,
) -> Result<Json<Paged<TargetRest>>, AppError> {
    let interval = st.cfg.ddi.polling_duration();
    let mut sel = target::Entity::find();
    if let Some(q) = &p.q {
        sel = sel.filter(condition(q)?);
    }
    sel = apply_sort(sel, &p.sort, &fiql_map)?;
    let (rows, total) = page(&st.db, sel, &p).await?;
    let (sets, tags) = batch_refs(&st.db, &rows).await?;
    let mismatches = version_check::mismatches(&st, &rows).await?;
    let content = rows
        .iter()
        .map(|t| {
            let mut out = target_rest(t, interval, &base, who.role);
            attach_refs(&mut out, t, &sets, &tags, &mismatches);
            out
        })
        .collect();
    Ok(Json(Paged::new(content, total)))
}

pub async fn get_one(
    State(st): State<AppState>,
    MgmtBase(base): MgmtBase,
    Extension(who): Extension<Principal>,
    Path(cid): Path<String>,
) -> Result<Json<TargetRest>, AppError> {
    let t = find_by_cid(&st.db, &cid).await?;
    // Same shape as a row of the list, so a consumer does not have to special-case
    // the single-target payload.
    let (sets, tags) = batch_refs(&st.db, std::slice::from_ref(&t)).await?;
    let mismatches = version_check::mismatches(&st, std::slice::from_ref(&t)).await?;
    let mut out = target_rest(&t, st.cfg.ddi.polling_duration(), &base, who.role);
    attach_refs(&mut out, &t, &sets, &tags, &mismatches);
    Ok(Json(out))
}

pub async fn update(
    State(st): State<AppState>,
    MgmtBase(base): MgmtBase,
    Extension(who): Extension<Principal>,
    Path(cid): Path<String>,
    Json(u): Json<TargetUpdate>,
) -> Result<Json<TargetRest>, AppError> {
    let t = find_by_cid(&st.db, &cid).await?;
    let mut am: target::ActiveModel = t.into();
    if let Some(v) = u.name {
        am.name = Set(v);
    }
    if let Some(v) = u.description {
        am.description = Set(Some(v));
    }
    if let Some(v) = u.security_token {
        am.security_token = Set(v);
    }
    if let Some(v) = u.request_attributes {
        am.request_attributes = Set(v);
    }
    if let Some(v) = u.group {
        am.group_name = Set(Some(v));
    }
    am.updated_at = Set(now_ms());
    let t = am.update(&st.db).await?;
    Ok(Json(target_rest(
        &t,
        st.cfg.ddi.polling_duration(),
        &base,
        who.role,
    )))
}

pub async fn delete(
    State(st): State<AppState>,
    Path(cid): Path<String>,
) -> Result<StatusCode, AppError> {
    let t = find_by_cid(&st.db, &cid).await?;
    // Every table with a foreign key to `target`; none cascade.
    let txn = st.db.begin().await?;
    let action_ids: Vec<i64> = action::Entity::find()
        .filter(action::Column::TargetId.eq(t.id))
        .all(&txn)
        .await?
        .into_iter()
        .map(|a| a.id)
        .collect();
    crate::domain::cleanup::delete_actions(&txn, action_ids).await?;
    target_attribute::Entity::delete_many()
        .filter(target_attribute::Column::TargetId.eq(t.id))
        .exec(&txn)
        .await?;
    target_metadata::Entity::delete_many()
        .filter(target_metadata::Column::TargetId.eq(t.id))
        .exec(&txn)
        .await?;
    target_tag_assignment::Entity::delete_many()
        .filter(target_tag_assignment::Column::TargetId.eq(t.id))
        .exec(&txn)
        .await?;
    rollout_target_group::Entity::delete_many()
        .filter(rollout_target_group::Column::TargetId.eq(t.id))
        .exec(&txn)
        .await?;
    let blobs = crate::domain::diagnostics::delete_for_target(&txn, t.id).await?;
    t.delete(&txn).await?;
    txn.commit().await?;
    for sha in blobs {
        crate::domain::artifact::gc_blob(&st, &sha).await?;
    }
    Ok(StatusCode::OK)
}

pub async fn auto_confirm_status(
    State(st): State<AppState>,
    Path(cid): Path<String>,
) -> Result<Json<raptor_api_types::AutoConfirmState>, AppError> {
    let t = find_by_cid(&st.db, &cid).await?;
    Ok(Json(raptor_api_types::AutoConfirmState {
        active: t.auto_confirm,
        activated_at: None,
    }))
}

async fn set_auto_confirm(st: &AppState, cid: &str, on: bool) -> Result<StatusCode, AppError> {
    let t = find_by_cid(&st.db, cid).await?;
    let target_id = t.id;
    let mut am: target::ActiveModel = t.into();
    am.auto_confirm = Set(on);
    am.updated_at = Set(now_ms());
    am.update(&st.db).await?;
    if on {
        crate::domain::deployment::confirm_waiting_actions(st, target_id).await?;
    }
    Ok(StatusCode::OK)
}

pub async fn activate_auto_confirm(
    State(st): State<AppState>,
    Path(cid): Path<String>,
) -> Result<StatusCode, AppError> {
    set_auto_confirm(&st, &cid, true).await
}

pub async fn deactivate_auto_confirm(
    State(st): State<AppState>,
    Path(cid): Path<String>,
) -> Result<StatusCode, AppError> {
    set_auto_confirm(&st, &cid, false).await
}

/// `POST /rest/v1/targets/{cid}/targettype` — assign (or change) the target's
/// type. Body is `{ "id": <targetTypeId> }`.
pub async fn assign_type(
    State(st): State<AppState>,
    Path(cid): Path<String>,
    Json(r): Json<raptor_api_types::TypeRef>,
) -> Result<StatusCode, AppError> {
    let t = find_by_cid(&st.db, &cid).await?;
    target_type::Entity::find_by_id(r.id)
        .one(&st.db)
        .await?
        .ok_or(AppError::NotFound("target type"))?;
    let mut am: target::ActiveModel = t.into();
    am.type_id = Set(Some(r.id));
    am.updated_at = Set(now_ms());
    am.update(&st.db).await?;
    Ok(StatusCode::OK)
}

/// `DELETE /rest/v1/targets/{cid}/targettype` — unassign the target's type.
pub async fn unassign_type(
    State(st): State<AppState>,
    Path(cid): Path<String>,
) -> Result<StatusCode, AppError> {
    let t = find_by_cid(&st.db, &cid).await?;
    let mut am: target::ActiveModel = t.into();
    am.type_id = Set(None);
    am.updated_at = Set(now_ms());
    am.update(&st.db).await?;
    Ok(StatusCode::OK)
}

pub async fn attributes(
    State(st): State<AppState>,
    Path(cid): Path<String>,
) -> Result<Json<BTreeMap<String, String>>, AppError> {
    let t = find_by_cid(&st.db, &cid).await?;
    let rows = target_attribute::Entity::find()
        .filter(target_attribute::Column::TargetId.eq(t.id))
        .all(&st.db)
        .await?;
    Ok(Json(rows.into_iter().map(|r| (r.key, r.value)).collect()))
}
