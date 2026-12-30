//! A target's crash and reboot reports and heartbeats
//! (`/rest/v1/targets/{cid}/crashes`, `/reboots` and `/heartbeats`), a raptor
//! extension. Served whether or not `[diagnostics]` is
//! enabled, so reports stay readable after ingest is turned off.

use super::MgmtBase;
use super::mappers::{crash_report_rest, heartbeat_rest, reboot_report_rest};
use super::targets::find_by_cid;
use crate::api::paging::{ListParams, Paged, apply_sort, page};
use crate::auth::principal::Principal;
use crate::domain::diagnostics::{COREDUMP, stacktrace_blob};
use crate::entity::{crash_report, heartbeat, reboot_report};
use crate::error::AppError;
use crate::state::AppState;
use axum::Json;
use axum::Router;
use axum::body::Body;
use axum::extract::{Extension, Path, Query, State};
use axum::http::header;
use axum::response::Response;
use axum::routing::get;
use raptor_api_types::{CrashReportRest, HeartbeatRest, RebootReportRest};
use sea_orm::{ColumnTrait, EntityTrait, QueryFilter, QueryOrder, Select};

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/rest/v1/targets/{cid}/crashes", get(crashes))
        .route(
            "/rest/v1/targets/{cid}/crashes/{crash_id}/attachment",
            get(attachment),
        )
        .route(
            "/rest/v1/targets/{cid}/crashes/{crash_id}/stacktrace",
            get(stacktrace),
        )
        .route("/rest/v1/targets/{cid}/crashes/{crash_id}/log", get(log))
        .route("/rest/v1/targets/{cid}/reboots", get(reboots))
        .route("/rest/v1/targets/{cid}/heartbeats", get(heartbeats))
}

pub(super) fn crash_column(f: &str) -> Option<crash_report::Column> {
    use crash_report::Column as C;
    Some(match f {
        "id" => C::Id,
        "program" => C::Program,
        "signal" => C::Signal,
        "bootId" => C::BootId,
        "time" => C::OccurredAt,
        "softwareVersion" => C::SoftwareVersion,
        "distributionSetId" => C::DsId,
        "attachmentType" => C::AttachmentType,
        "createdAt" => C::CreatedAt,
        _ => return None,
    })
}

fn reboot_column(f: &str) -> Option<reboot_report::Column> {
    use reboot_report::Column as C;
    Some(match f {
        "id" => C::Id,
        "reason" => C::Reason,
        "bootId" => C::BootId,
        "time" => C::OccurredAt,
        "softwareVersion" => C::SoftwareVersion,
        "createdAt" => C::CreatedAt,
        _ => return None,
    })
}

fn heartbeat_column(f: &str) -> Option<heartbeat::Column> {
    use heartbeat::Column as C;
    Some(match f {
        "id" => C::Id,
        "bootId" => C::BootId,
        "time" => C::OccurredAt,
        "durationMs" => C::DurationMs,
        "uptimeMs" => C::UptimeMs,
        "softwareVersion" => C::SoftwareVersion,
        "distributionSetId" => C::DsId,
        "crashes" => C::Crashes,
        "createdAt" => C::CreatedAt,
        _ => return None,
    })
}

/// Applies `q` and `sort`, newest first (by `id`) when there is no `sort`.
pub(super) fn filtered<E: EntityTrait>(
    mut sel: Select<E>,
    p: &ListParams,
    map: &dyn Fn(&str) -> Option<E::Column>,
    id: E::Column,
) -> Result<Select<E>, AppError> {
    if let Some(q) = p.q.as_deref().filter(|q| !q.trim().is_empty()) {
        let expr = crate::fiql::parse(q).map_err(AppError::BadRequest)?;
        sel = sel.filter(crate::fiql::to_condition(&expr, map)?);
    }
    match &p.sort {
        Some(_) => apply_sort(sel, &p.sort, map),
        None => Ok(sel.order_by_desc(id)),
    }
}

async fn crashes(
    State(st): State<AppState>,
    MgmtBase(base): MgmtBase,
    Path(cid): Path<String>,
    Query(p): Query<ListParams>,
) -> Result<Json<Paged<CrashReportRest>>, AppError> {
    let t = find_by_cid(&st.db, &cid).await?;
    let sel = crash_report::Entity::find().filter(crash_report::Column::TargetId.eq(t.id));
    let sel = filtered(sel, &p, &crash_column, crash_report::Column::Id)?;
    let (rows, total) = page(&st.db, sel, &p).await?;
    Ok(Json(Paged::new(
        rows.iter()
            .map(|r| crash_report_rest(r, &cid, &base))
            .collect(),
        total,
    )))
}

async fn reboots(
    State(st): State<AppState>,
    Path(cid): Path<String>,
    Query(p): Query<ListParams>,
) -> Result<Json<Paged<RebootReportRest>>, AppError> {
    let t = find_by_cid(&st.db, &cid).await?;
    let sel = reboot_report::Entity::find().filter(reboot_report::Column::TargetId.eq(t.id));
    let sel = filtered(sel, &p, &reboot_column, reboot_report::Column::Id)?;
    let (rows, total) = page(&st.db, sel, &p).await?;
    Ok(Json(Paged::new(
        rows.iter().map(reboot_report_rest).collect(),
        total,
    )))
}

async fn heartbeats(
    State(st): State<AppState>,
    Path(cid): Path<String>,
    Query(p): Query<ListParams>,
) -> Result<Json<Paged<HeartbeatRest>>, AppError> {
    let t = find_by_cid(&st.db, &cid).await?;
    let sel = heartbeat::Entity::find().filter(heartbeat::Column::TargetId.eq(t.id));
    let sel = filtered(sel, &p, &heartbeat_column, heartbeat::Column::Id)?;
    let (rows, total) = page(&st.db, sel, &p).await?;
    Ok(Json(Paged::new(
        rows.iter().map(heartbeat_rest).collect(),
        total,
    )))
}

async fn attachment(
    State(st): State<AppState>,
    Extension(who): Extension<Principal>,
    Path((cid, crash_id)): Path<(String, i64)>,
) -> Result<Response, AppError> {
    let r = find_crash(&st, &who, &cid, crash_id).await?;
    if r.attachment_type != COREDUMP {
        return stacktrace_response(&st, &r).await;
    }
    let name = format!("crash-{crash_id}.core.gz");
    let (sha256, size) = (&r.attachment_sha256, r.attachment_size);
    blob(&st, sha256, size, "application/gzip", &name).await
}

async fn stacktrace(
    State(st): State<AppState>,
    Extension(who): Extension<Principal>,
    Path((cid, crash_id)): Path<(String, i64)>,
) -> Result<Response, AppError> {
    let r = find_crash(&st, &who, &cid, crash_id).await?;
    stacktrace_response(&st, &r).await
}

async fn stacktrace_response(st: &AppState, r: &crash_report::Model) -> Result<Response, AppError> {
    let (sha256, size) = stacktrace_blob(r).ok_or(AppError::NotFound("crash stacktrace"))?;
    let name = format!("crash-{}.json", r.id);
    blob(st, sha256, size, "application/json", &name).await
}

async fn log(
    State(st): State<AppState>,
    Extension(who): Extension<Principal>,
    Path((cid, crash_id)): Path<(String, i64)>,
) -> Result<Response, AppError> {
    let r = find_crash(&st, &who, &cid, crash_id).await?;
    let sha = r.log_sha256.ok_or(AppError::NotFound("crash log"))?;
    let name = format!("crash-{crash_id}.log");
    blob(&st, &sha, r.log_size, "application/octet-stream", &name).await
}

/// A core holds whatever the process had in memory, which may include the
/// device's security token, so it takes the same permission as the token.
async fn find_crash(
    st: &AppState,
    who: &Principal,
    cid: &str,
    crash_id: i64,
) -> Result<crash_report::Model, AppError> {
    if !who.role.sees_security_tokens() {
        return Err(AppError::Forbidden("insufficient permission".into()));
    }
    let t = find_by_cid(&st.db, cid).await?;
    crash_report::Entity::find_by_id(crash_id)
        .filter(crash_report::Column::TargetId.eq(t.id))
        .one(&st.db)
        .await?
        .ok_or(AppError::NotFound("crash report"))
}

async fn blob(
    st: &AppState,
    sha256: &str,
    size: i64,
    mime: &'static str,
    filename: &str,
) -> Result<Response, AppError> {
    let stream = st.store.open(sha256, None).await?;
    Ok(Response::builder()
        .header(header::CONTENT_TYPE, mime)
        .header(header::CONTENT_LENGTH, size)
        .header(
            header::CONTENT_DISPOSITION,
            crate::api::attachment(filename),
        )
        .body(Body::from_stream(stream))
        .expect("constant and numeric headers"))
}
