//! Device diagnostics (`/{tenant}/diag/v1/{controllerId}/...`), a raptor
//! extension outside hawkBit's `controller/v1` namespace. Authenticated like
//! DDI. Only routed when `[diagnostics]` is enabled, so a server without it
//! answers these paths exactly as it did before they existed.

use crate::api::drain::{self, drain_before_answer};
use crate::domain::artifact::BlobClaim;
use crate::domain::diagnostics::{
    COREDUMP, CrashBlobs, CrashManifest, CrashShas, RebootBody, STACKTRACE, assert_crash_quota,
    first_crash, log_repeated_crash, record_crash, record_reboot,
};
use crate::domain::heartbeat::{HeartbeatBody, record_heartbeat};
use crate::entity::{crash_report, target};
use crate::error::AppError;
use crate::state::AppState;
use crate::storage::StoredArtifact;
use axum::Json;
use axum::Router;
use axum::body::Bytes;
use axum::extract::multipart::{Field, MultipartError};
use axum::extract::{DefaultBodyLimit, Multipart, Path, State};
use axum::http::StatusCode;
use axum::middleware;
use axum::routing::post;
use raptor_api_types::DiagnosticReportCreated;
use serde::de::DeserializeOwned;
use sha2::{Digest, Sha256};
use std::time::Duration;
use tracing::Instrument;

const MANIFEST_MAX: u64 = 64 * 1024;
const LOG_MAX: u64 = 1024 * 1024;
/// Room for the multipart framing around the parts.
const FRAMING_MAX: u64 = 64 * 1024;
/// What is read of an upload after refusing it, so that the device gets to see
/// the answer: the largest report the default limits allow, which takes 60 s at
/// 9 Mbit/s. Clients commonly give up after 300 s, and need the answer before.
const DRAIN: drain::Limits = drain::Limits {
    bytes: 2 * 32 * 1024 * 1024 + MANIFEST_MAX + LOG_MAX + FRAMING_MAX,
    time: Duration::from_secs(60),
};

pub fn router(state: AppState) -> Router<AppState> {
    if !state.cfg.diagnostics.enabled {
        return Router::new();
    }
    // Each part has its own cap below; this bounds what surrounds them.
    let body_limit = match state.cfg.diagnostics.max_attachment_size {
        0 => DefaultBodyLimit::disable(),
        n => DefaultBodyLimit::max(
            // A core and a stacktrace, each up to `n`.
            usize::try_from(
                n.saturating_mul(2)
                    .saturating_add(MANIFEST_MAX + LOG_MAX + FRAMING_MAX),
            )
            .unwrap_or(usize::MAX),
        ),
    };
    Router::new()
        .route(
            "/{tenant}/diag/v1/{controllerId}/crashes",
            post(post_crash).layer(body_limit),
        )
        .route(
            "/{tenant}/diag/v1/{controllerId}/reboots",
            post(post_reboot),
        )
        .route(
            "/{tenant}/diag/v1/{controllerId}/heartbeats",
            post(post_heartbeat),
        )
        // Inside the authentication: strangers get their answer right away.
        .route_layer(middleware::from_fn_with_state(DRAIN, drain_before_answer))
        .route_layer(middleware::from_fn_with_state(
            state,
            crate::auth::ddi::ddi_auth,
        ))
}

async fn post_crash(
    State(st): State<AppState>,
    Path((_tenant, cid)): Path<(String, String)>,
    mp: Multipart,
) -> Result<(StatusCode, Json<DiagnosticReportCreated>), AppError> {
    let t = crate::api::mgmt::targets::find_by_cid(&st.db, &cid).await?;
    // Before reading the body, so an over-limit device costs no disk.
    if let Err(e) = assert_crash_quota(&st, &t).await {
        let id = match e {
            AppError::RateLimited { .. } => repeated_crash(&st, &t, mp).await?.ok_or(e)?,
            e => return Err(e),
        };
        return Ok((StatusCode::CREATED, Json(DiagnosticReportCreated { id })));
    }
    // Its own task: a device that hangs up cancels this handler, and a blob
    // stored by then would have no row for the limits or retention to count.
    let id = tokio::spawn(receive_crash(st, t, mp).in_current_span())
        .await
        .map_err(|e| AppError::Io(std::io::Error::other(e)))??;
    Ok((StatusCode::CREATED, Json(DiagnosticReportCreated { id })))
}

/// The first report's id, if the body starts with the manifest of a repeat.
/// Reads no further otherwise.
async fn repeated_crash(
    st: &AppState,
    t: &target::Model,
    mut mp: Multipart,
) -> Result<Option<i64>, AppError> {
    let m = match mp.next_field().await {
        Ok(Some(f)) if f.name() == Some("manifest") => read_manifest(f).await,
        _ => return Ok(None),
    };
    // A bad manifest is for the limit to refuse, not a 400.
    let Ok(m) = m else {
        return Ok(None);
    };
    let Some(first) = first_crash(st, t.id, m.report_id.as_deref()).await? else {
        return Ok(None);
    };
    Ok(Some(answer_repeat(t, &first, &m, mp).await))
}

/// Reads the rest of a repeat without storing it. Many clients only look for
/// the answer once they have sent everything.
async fn answer_repeat(
    t: &target::Model,
    first: &crash_report::Model,
    m: &CrashManifest,
    mut mp: Multipart,
) -> i64 {
    let mut sent = CrashShas::default();
    while let Ok(Some(mut field)) = mp.next_field().await {
        let name = field.name().unwrap_or_default().to_owned();
        let mut hash = Sha256::new();
        while let Ok(Some(chunk)) = field.chunk().await {
            hash.update(&chunk);
        }
        let part = match name.as_str() {
            COREDUMP => 0,
            STACKTRACE => 1,
            "log" => 2,
            _ => continue,
        };
        sent[part] = Some(hex::encode(hash.finalize()));
    }
    log_repeated_crash(t, first, m, &sent);
    first.id
}

/// Records the crash, or removes whatever it had stored.
async fn receive_crash(st: AppState, t: target::Model, mp: Multipart) -> Result<i64, AppError> {
    let mut parts = CrashParts::default();
    let result = store_crash(&st, &t, mp, &mut parts).await;
    for claim in parts.claims {
        if let Err(e) = claim.release().await {
            tracing::warn!(error = ?e, "crash blob not checked for removal");
        }
    }
    result
}

#[derive(Default)]
struct CrashParts {
    manifest: Option<CrashManifest>,
    blobs: CrashBlobs,
    /// On every blob above, and on any whose storing failed half-way.
    claims: Vec<BlobClaim>,
}

/// Fills `parts` as it goes, so [`receive_crash`] can clean up.
async fn store_crash(
    st: &AppState,
    t: &target::Model,
    mut mp: Multipart,
    parts: &mut CrashParts,
) -> Result<i64, AppError> {
    let max = st.cfg.diagnostics.max_attachment_size;
    while let Some(field) = mp.next_field().await.map_err(multipart_error)? {
        let (blobs, claims) = (&mut parts.blobs, &mut parts.claims);
        match field.name().unwrap_or_default() {
            "manifest" if parts.manifest.is_none() => {
                let m = read_manifest(field).await?;
                // With parts already stored, `record_crash` finds the repeat.
                if claims.is_empty()
                    && let Some(first) = first_crash(st, t.id, m.report_id.as_deref()).await?
                {
                    return Ok(answer_repeat(t, &first, &m, mp).await);
                }
                parts.manifest = Some(m);
            }
            COREDUMP if blobs.coredump.is_none() => {
                let magic = Some(&[0x1f, 0x8b][..]);
                blobs.coredump = Some(store_part(st, field, COREDUMP, max, magic, claims).await?);
            }
            STACKTRACE if blobs.stacktrace.is_none() => {
                let magic = Some(&b"{"[..]);
                blobs.stacktrace =
                    Some(store_part(st, field, STACKTRACE, max, magic, claims).await?);
            }
            "log" if blobs.log.is_none() => {
                blobs.log = Some(store_part(st, field, "log", LOG_MAX, None, claims).await?);
            }
            name => {
                return Err(AppError::BadRequest(format!(
                    "unexpected multipart field {name:.40?}: expected one 'manifest', a \
                     'coredump', a 'stacktrace' or both, and at most one 'log'"
                )));
            }
        }
    }
    let manifest = parts
        .manifest
        .take()
        .ok_or_else(|| AppError::BadRequest("multipart field 'manifest' missing".into()))?;
    let r = record_crash(st, t, manifest, &parts.blobs).await?;
    Ok(r.id)
}

async fn read_manifest(mut field: Field<'_>) -> Result<CrashManifest, AppError> {
    let mut out = Vec::new();
    while let Some(chunk) = field.chunk().await.map_err(multipart_error)? {
        if (out.len() + chunk.len()) as u64 > MANIFEST_MAX {
            return Err(AppError::BadRequest(format!(
                "manifest is larger than {MANIFEST_MAX} bytes"
            )));
        }
        out.extend_from_slice(&chunk);
    }
    let m: CrashManifest = parse_json("manifest", &out)?;
    m.validate()?;
    Ok(m)
}

/// Streams a part into the artifact store, stopping as soon as it passes `max`
/// bytes (`0` is unlimited) or doesn't start with `magic`. Adds a claim on the
/// blob to `claims` first.
async fn store_part(
    st: &AppState,
    field: Field<'_>,
    what: &str,
    max: u64,
    magic: Option<&[u8]>,
    claims: &mut Vec<BlobClaim>,
) -> Result<StoredArtifact, AppError> {
    // The store turns any stream error into a 400; this keeps the real one.
    let mut rejected = None;
    let head = magic.unwrap_or_default();
    let stream = futures::stream::unfold(
        (field, 0u64, head, &mut rejected),
        |(mut field, mut seen, mut head, rejected)| async move {
            let chunk = match field.chunk().await {
                // `head` is what is still missing of the magic.
                Ok(None) if head.is_empty() => return None,
                Ok(None) => Err(bad_type(what)),
                Ok(Some(c)) => {
                    seen += c.len() as u64;
                    let n = head.len().min(c.len());
                    if c[..n] != head[..n] {
                        Err(bad_type(what))
                    } else if max > 0 && seen > max {
                        Err(AppError::QuotaExceeded(format!(
                            "Quota exceeded: {what} is larger than the maximum of {max} bytes."
                        )))
                    } else {
                        head = &head[n..];
                        Ok(c)
                    }
                }
                Err(e) => Err(multipart_error(e)),
            };
            let item = chunk.map_err(|e| {
                *rejected = Some(e);
                "rejected"
            });
            Some((item, (field, seen, head, rejected)))
        },
    );
    let spooled = st.store.spool(Box::pin(stream)).await;
    if let Some(e) = rejected {
        return Err(e);
    }
    let spooled = spooled?;
    claims.push(BlobClaim::new(st, &spooled.meta.sha256).await);
    st.store.commit(spooled).await
}

/// The parser reads ahead, so the whole-request limit can trip before
/// [`store_part`] has counted to its own; that is the same quota breach.
fn multipart_error(e: MultipartError) -> AppError {
    if e.status() == StatusCode::PAYLOAD_TOO_LARGE {
        AppError::QuotaExceeded("Quota exceeded: the crash report is too large.".into())
    } else {
        AppError::BadRequest(e.to_string())
    }
}

fn bad_type(what: &str) -> AppError {
    AppError::BadRequest(match what {
        COREDUMP => "coredump must be gzip-compressed".into(),
        _ => format!("{what} must be a JSON object"),
    })
}

async fn post_reboot(
    State(st): State<AppState>,
    Path((_tenant, cid)): Path<(String, String)>,
    body: Bytes,
) -> Result<(StatusCode, Json<DiagnosticReportCreated>), AppError> {
    let t = crate::api::mgmt::targets::find_by_cid(&st.db, &cid).await?;
    let b: RebootBody = parse_json("reboot report", &body)?;
    b.validate()?;
    let id = record_reboot(&st, &t, b).await?.id;
    Ok((StatusCode::CREATED, Json(DiagnosticReportCreated { id })))
}

async fn post_heartbeat(
    State(st): State<AppState>,
    Path((_tenant, cid)): Path<(String, String)>,
    body: Bytes,
) -> Result<(StatusCode, Json<DiagnosticReportCreated>), AppError> {
    let t = crate::api::mgmt::targets::find_by_cid(&st.db, &cid).await?;
    let b: HeartbeatBody = parse_json("heartbeat", &body)?;
    b.validate()?;
    let id = record_heartbeat(&st, &t, b).await?;
    Ok((StatusCode::CREATED, Json(DiagnosticReportCreated { id })))
}

fn parse_json<T: DeserializeOwned>(what: &str, bytes: &[u8]) -> Result<T, AppError> {
    serde_json::from_slice(bytes).map_err(|e| AppError::BadRequest(format!("{what}: {e}")))
}
