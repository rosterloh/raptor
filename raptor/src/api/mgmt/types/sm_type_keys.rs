//! Signing keys on a software-module type (`/rest/v1/softwaremoduletypes/{id}/keys`,
//! raptor extension, #197), and a dry run of the upload check for
//! `raptorctl publish`.

use crate::api::mgmt::MgmtBase;
use crate::api::mgmt::mappers::sm_type_key_rest;
use crate::domain::mcuboot::{SigningKey, TypeKeys};
use crate::entity::{sm_type_key, software_module_type};
use crate::error::AppError;
use crate::state::AppState;
use crate::util::now_ms;
use axum::extract::{Multipart, Path, State};
use axum::http::StatusCode;
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use raptor_api_types::{SmTypeKeyCheck, SmTypeKeyCreate, SmTypeKeyRest};
use sea_orm::{
    ActiveModelTrait, ActiveValue::Set, ColumnTrait, EntityTrait, QueryFilter, QueryOrder,
};

pub fn routes(max_artifact_size: usize) -> Router<AppState> {
    Router::new()
        .route(
            "/rest/v1/softwaremoduletypes/{id}/keys",
            get(list).post(create),
        )
        .route(
            "/rest/v1/softwaremoduletypes/{id}/keys/verify",
            post(verify).layer(axum::extract::DefaultBodyLimit::max(max_artifact_size)),
        )
        .route(
            "/rest/v1/softwaremoduletypes/{id}/keys/{kid}",
            delete(remove),
        )
}

async fn find_type(st: &AppState, id: i64) -> Result<software_module_type::Model, AppError> {
    software_module_type::Entity::find_by_id(id)
        .one(&st.db)
        .await?
        .ok_or(AppError::NotFound("software module type"))
}

pub async fn list(
    State(st): State<AppState>,
    MgmtBase(base): MgmtBase,
    Path(id): Path<i64>,
) -> Result<Json<Vec<SmTypeKeyRest>>, AppError> {
    find_type(&st, id).await?;
    let rows = sm_type_key::Entity::find()
        .filter(sm_type_key::Column::SmTypeId.eq(id))
        .order_by_asc(sm_type_key::Column::Id)
        .all(&st.db)
        .await?;
    Ok(Json(
        rows.iter().map(|k| sm_type_key_rest(k, &base)).collect(),
    ))
}

pub async fn create(
    State(st): State<AppState>,
    MgmtBase(base): MgmtBase,
    Path(id): Path<i64>,
    Json(body): Json<SmTypeKeyCreate>,
) -> Result<(StatusCode, Json<SmTypeKeyRest>), AppError> {
    let t = find_type(&st, id).await?;
    let key = SigningKey::from_pem(&body.pem).map_err(AppError::BadRequest)?;
    let key_hash = key.key_hash();
    let dup = sm_type_key::Entity::find()
        .filter(sm_type_key::Column::SmTypeId.eq(id))
        .filter(sm_type_key::Column::KeyHash.eq(&key_hash))
        .one(&st.db)
        .await?;
    if dup.is_some() {
        return Err(AppError::Conflict(format!(
            "key {key_hash} is already registered on software module type {}",
            t.key
        )));
    }
    let row = sm_type_key::ActiveModel {
        sm_type_id: Set(id),
        algorithm: Set(key.algorithm.to_string()),
        key_hash: Set(key_hash),
        pem: Set(body.pem.trim().to_string() + "\n"),
        created_at: Set(now_ms()),
        ..Default::default()
    }
    .insert(&st.db)
    .await?;
    Ok((StatusCode::CREATED, Json(sm_type_key_rest(&row, &base))))
}

pub async fn remove(
    State(st): State<AppState>,
    Path((id, kid)): Path<(i64, i64)>,
) -> Result<StatusCode, AppError> {
    let res = sm_type_key::Entity::delete_many()
        .filter(sm_type_key::Column::SmTypeId.eq(id))
        .filter(sm_type_key::Column::Id.eq(kid))
        .exec(&st.db)
        .await?;
    if res.rows_affected == 0 {
        return Err(AppError::NotFound("software module type key"));
    }
    Ok(StatusCode::NO_CONTENT)
}

/// The upload check without the upload: spools the `file` field, checks it
/// against the type's keys, and discards it.
pub async fn verify(
    State(st): State<AppState>,
    Path(id): Path<i64>,
    mut mp: Multipart,
) -> Result<Json<SmTypeKeyCheck>, AppError> {
    let keys = TypeKeys::load(&st, id).await?;
    while let Some(field) = mp
        .next_field()
        .await
        .map_err(|e| AppError::BadRequest(e.to_string()))?
    {
        if field.name() != Some("file") {
            continue;
        }
        let sp = st
            .store
            .spool(Box::pin(futures::stream::unfold(
                field,
                |mut f| async move { f.chunk().await.transpose().map(|c| (c, f)) },
            )))
            .await?;
        let key_hash = keys.check(&sp).await?;
        return Ok(Json(SmTypeKeyCheck { key_hash }));
    }
    Err(AppError::BadRequest(
        "multipart field 'file' missing".into(),
    ))
}
