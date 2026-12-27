//! `AppError`: the crate-wide error type, and its `IntoResponse` mapping to
//! hawkBit-compatible error bodies (status code, exception class,
//! `errorCode` string — clients mostly branch on the status code).

use axum::Json;
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use raptor_api_types::ErrorBody;

#[derive(Debug)]
pub enum AppError {
    NotFound(&'static str),
    BadRequest(String),
    Unauthorized,
    /// Same as `Unauthorized` but omits `WWW-Authenticate`, so browsers don't
    /// pop their native Basic-Auth dialog for the SPA's own session checks.
    UnauthorizedQuiet,
    Conflict(String),
    Forbidden(String),
    Gone,
    /// A configured `[quota]` limit would be exceeded. hawkBit answers these
    /// with 429, not 403 — see the `IntoResponse` arm.
    QuotaExceeded(String),
    /// Like `QuotaExceeded`, but room comes back by itself: adds `Retry-After`.
    RateLimited {
        message: String,
        retry_after_secs: u64,
    },
    /// A dependency other than the database is down (the OIDC provider).
    Unavailable(String),
    Db(sea_orm::DbErr),
    Io(std::io::Error),
}

impl AppError {
    /// The database or disk failing, as opposed to one entity's data being
    /// unacceptable. Background sweeps skip an entity on the latter but abort
    /// on this: carrying on against a broken database gains nothing.
    pub fn is_infrastructure(&self) -> bool {
        matches!(self, AppError::Db(_) | AppError::Io(_))
    }
}

impl From<sea_orm::DbErr> for AppError {
    fn from(e: sea_orm::DbErr) -> Self {
        AppError::Db(e)
    }
}
impl From<std::io::Error> for AppError {
    fn from(e: std::io::Error) -> Self {
        AppError::Io(e)
    }
}

impl IntoResponse for AppError {
    fn into_response(self) -> Response {
        // errorCode strings mirror hawkBit's (incl. its "entitiy" typo); clients mostly
        // branch on status codes, which are the hard contract.
        let (status, class, code, msg) = match self {
            AppError::NotFound(what) => (
                StatusCode::NOT_FOUND,
                "org.eclipse.hawkbit.repository.exception.EntityNotFoundException",
                "hawkbit.server.error.repo.entitiyNotFound",
                format!("{what} not found"),
            ),
            AppError::BadRequest(m) => (
                StatusCode::BAD_REQUEST,
                "org.eclipse.hawkbit.rest.exception.MessageNotReadableException",
                "hawkbit.server.error.rest.body.notReadable",
                m,
            ),
            AppError::Unauthorized | AppError::UnauthorizedQuiet => {
                let body = ErrorBody {
                    exception_class:
                        "org.springframework.security.authentication.BadCredentialsException".into(),
                    error_code: "hawkbit.server.error.unauthorized".into(),
                    message: "unauthorized".into(),
                };
                return if matches!(self, AppError::Unauthorized) {
                    (
                        StatusCode::UNAUTHORIZED,
                        [("WWW-Authenticate", "Basic realm=\"raptor\"")],
                        Json(body),
                    )
                        .into_response()
                } else {
                    (StatusCode::UNAUTHORIZED, Json(body)).into_response()
                };
            }
            AppError::Conflict(m) => (
                StatusCode::CONFLICT,
                "org.eclipse.hawkbit.repository.exception.EntityAlreadyExistsException",
                "hawkbit.server.error.repo.entitiyAlreadyExists",
                m,
            ),
            AppError::Forbidden(m) => (
                StatusCode::FORBIDDEN,
                "org.eclipse.hawkbit.repository.exception.InsufficientPermissionException",
                "hawkbit.server.error.insufficientPermission",
                m,
            ),
            // 429, verified against hawkBit's own REST tests
            // (`MgmtSoftwareModuleResourceTest#uploadArtifactsUntilQuotaExceeded`
            // asserts `status().isTooManyRequests()`), not the 403 that the
            // "insufficient permission" shape might suggest.
            AppError::QuotaExceeded(m) => (
                StatusCode::TOO_MANY_REQUESTS,
                "org.eclipse.hawkbit.repository.exception.AssignmentQuotaExceededException",
                "hawkbit.server.error.quota.tooManyEntries",
                m,
            ),
            AppError::RateLimited {
                message,
                retry_after_secs,
            } => {
                let mut resp = AppError::QuotaExceeded(message).into_response();
                resp.headers_mut()
                    .insert(header::RETRY_AFTER, retry_after_secs.into());
                return resp;
            }
            AppError::Unavailable(m) => (
                StatusCode::SERVICE_UNAVAILABLE,
                "java.lang.RuntimeException",
                "hawkbit.server.error.serviceUnavailable",
                m,
            ),
            AppError::Gone => (
                StatusCode::GONE,
                "org.eclipse.hawkbit.repository.exception.CancelActionNotAllowedException",
                "hawkbit.server.error.repo.actionNotActive",
                "action is not active".into(),
            ),
            AppError::Db(e) => {
                tracing::error!(error = %e, "database error");
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "java.lang.RuntimeException",
                    "hawkbit.server.error.internal",
                    "internal error".into(),
                )
            }
            AppError::Io(e) => {
                tracing::error!(error = %e, "io error");
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "java.lang.RuntimeException",
                    "hawkbit.server.error.internal",
                    "internal error".into(),
                )
            }
        };
        (
            status,
            Json(ErrorBody {
                exception_class: class.into(),
                error_code: code.into(),
                message: msg,
            }),
        )
            .into_response()
    }
}
