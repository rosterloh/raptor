//! Device diagnostics (`/{tenant}/diag/v1/{controllerId}/...`), a raptor
//! extension outside hawkBit's `controller/v1` namespace. Authenticated like
//! DDI. Only routed when `[diagnostics]` is enabled, so a server without it
//! answers these paths exactly as it did before they existed.

use crate::domain::artifact::BlobClaim;
use crate::domain::diagnostics::{
    COREDUMP, CrashManifest, RebootBody, STACKTRACE, assert_crash_quota, first_crash,
    log_repeated_crash, record_crash, record_reboot,
};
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
use tracing::Instrument;

const MANIFEST_MAX: u64 = 64 * 1024;
const LOG_MAX: u64 = 1024 * 1024;
/// Room for the multipart framing around the parts.
const FRAMING_MAX: u64 = 64 * 1024;

pub fn router(state: AppState) -> Router<AppState> {
    if !state.cfg.diagnostics.enabled {
        return Router::new();
    }
    // Each part has its own cap below; this bounds what surrounds them.
    let body_limit = match state.cfg.diagnostics.max_attachment_size {
        0 => DefaultBodyLimit::disable(),
        n => DefaultBodyLimit::max(
            usize::try_from(n.saturating_add(MANIFEST_MAX + LOG_MAX + FRAMING_MAX))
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
    let (mut attachment, mut log) = (None, None);
    while let Ok(Some(mut field)) = mp.next_field().await {
        let name = field.name().unwrap_or_default().to_owned();
        let mut hash = Sha256::new();
        while let Ok(Some(chunk)) = field.chunk().await {
            hash.update(&chunk);
        }
        let sha256 = hex::encode(hash.finalize());
        if name == "log" {
            log = Some(sha256);
        } else {
            attachment = Some((name, sha256));
        }
    }
    let attachment = attachment.as_ref().map(|(n, s)| (n.as_str(), s.as_str()));
    log_repeated_crash(t, first, m, attachment, log.as_deref());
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
    attachment: Option<(&'static str, StoredArtifact)>,
    log: Option<StoredArtifact>,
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
        let claims = &mut parts.claims;
        match field.name().unwrap_or_default() {
            "manifest" if parts.manifest.is_none() => {
                let m = read_manifest(field).await?;
                // With parts already stored, `record_crash` finds the repeat.
                if parts.claims.is_empty()
                    && let Some(first) = first_crash(st, t.id, m.report_id.as_deref()).await?
                {
                    return Ok(answer_repeat(t, &first, &m, mp).await);
                }
                parts.manifest = Some(m);
            }
            COREDUMP if parts.attachment.is_none() => {
                let a = store_part(st, field, COREDUMP, max, Some(&[0x1f, 0x8b]), claims).await?;
                parts.attachment = Some((COREDUMP, a));
            }
            STACKTRACE if parts.attachment.is_none() => {
                let a = store_part(st, field, STACKTRACE, max, Some(b"{"), claims).await?;
                parts.attachment = Some((STACKTRACE, a));
            }
            "log" if parts.log.is_none() => {
                parts.log = Some(store_part(st, field, "log", LOG_MAX, None, claims).await?);
            }
            name => {
                return Err(AppError::BadRequest(format!(
                    "unexpected multipart field {name:.40?}: expected one 'manifest', one \
                     'coredump' or 'stacktrace', and at most one 'log'"
                )));
            }
        }
    }
    let manifest = parts
        .manifest
        .take()
        .ok_or_else(|| AppError::BadRequest("multipart field 'manifest' missing".into()))?;
    let (kind, attachment) = parts.attachment.as_ref().ok_or_else(|| {
        AppError::BadRequest("multipart field 'coredump' or 'stacktrace' missing".into())
    })?;
    let r = record_crash(st, t, manifest, kind, attachment, parts.log.as_ref()).await?;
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

fn parse_json<T: DeserializeOwned>(what: &str, bytes: &[u8]) -> Result<T, AppError> {
    serde_json::from_slice(bytes).map_err(|e| AppError::BadRequest(format!("{what}: {e}")))
}
