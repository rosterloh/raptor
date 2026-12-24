//! All HTTP access. Same-origin fetch sends the session cookie by default;
//! any non-login 401 hard-redirects to /ui/login.

use raptor_api_types::*;
use serde::Serialize;
use serde::de::DeserializeOwned;

mod actions;
mod crashes;
mod distribution_sets;
mod metadata;
mod modules;
mod rollouts;
mod system;
mod tags;
mod target_filters;
mod targets;
mod types;
mod users;

pub use actions::*;
pub use crashes::*;
pub use distribution_sets::*;
pub use metadata::*;
pub use modules::*;
pub use rollouts::*;
pub use system::*;
pub use tags::*;
pub use target_filters::*;
pub use targets::*;
pub use types::*;
pub use users::*;

#[derive(Debug, Clone, PartialEq)]
pub enum ApiError {
    Unauthorized,
    Server { status: u16, message: String },
    Network(String),
}

impl ApiError {
    /// The server's message on its own, without the `(HTTP nnn)` suffix
    /// `Display` adds — for showing an error inline against a form field.
    pub fn message(&self) -> String {
        match self {
            ApiError::Server { message, .. } => message.clone(),
            other => other.to_string(),
        }
    }
}

impl std::fmt::Display for ApiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ApiError::Unauthorized => write!(f, "not logged in"),
            ApiError::Server { status, message } => write!(f, "{message} (HTTP {status})"),
            ApiError::Network(e) => write!(f, "network error: {e}"),
        }
    }
}

pub type ApiResult<T> = Result<T, ApiError>;

pub(crate) fn base() -> String {
    #[cfg(target_arch = "wasm32")]
    {
        web_sys::window()
            .and_then(|w| w.location().origin().ok())
            .expect("console runs in a browser window")
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        "http://localhost:8088".to_string()
    }
}

fn redirect_to_login() {
    dioxus::prelude::navigator().replace(crate::Route::Login {});
}

fn net(e: reqwest::Error) -> ApiError {
    ApiError::Network(e.to_string())
}

async fn check(resp: reqwest::Response) -> ApiResult<reqwest::Response> {
    let status = resp.status().as_u16();
    if status == 401 {
        redirect_to_login();
        return Err(ApiError::Unauthorized);
    }
    if status >= 400 {
        let message = resp
            .json::<ErrorBody>()
            .await
            .map(|e| e.message)
            .unwrap_or_else(|_| format!("HTTP {status}"));
        return Err(ApiError::Server { status, message });
    }
    Ok(resp)
}

/// Marks requests as SPA-originated so the server skips `WWW-Authenticate`
/// on 401s — otherwise browsers pop their native Basic-Auth dialog.
const AJAX_HEADER: (&str, &str) = ("X-Requested-With", "XMLHttpRequest");

/// Anchors `send`'s body type parameter for requests that carry no body, so the
/// call sites below read as `send(method, path, NO_BODY)` instead of turbofishing.
const NO_BODY: Option<&()> = None;

/// The one place a request is built: prefixes [`base`], marks it SPA-originated,
/// attaches `body` when there is one, and runs the response through [`check`] so
/// no caller can accidentally skip the 401 redirect. Everything below is a thin
/// adapter that only decides the method and the response shape.
async fn send<B: Serialize + ?Sized>(
    method: reqwest::Method,
    path: &str,
    body: Option<&B>,
) -> ApiResult<reqwest::Response> {
    let mut req = reqwest::Client::new()
        .request(method, format!("{}{path}", base()))
        .header(AJAX_HEADER.0, AJAX_HEADER.1);
    if let Some(body) = body {
        req = req.json(body);
    }
    check(req.send().await.map_err(net)?).await
}

async fn json<T: DeserializeOwned>(resp: reqwest::Response) -> ApiResult<T> {
    resp.json().await.map_err(net)
}

async fn get_json<T: DeserializeOwned>(path: &str) -> ApiResult<T> {
    json(send(reqwest::Method::GET, path, NO_BODY).await?).await
}

/// GET where the server answers 204 for "nothing assigned" (assigned/installed
/// DS). 204 is not an error, so it passes [`check`] untouched and is mapped here.
async fn get_opt<T: DeserializeOwned>(path: &str) -> ApiResult<Option<T>> {
    let resp = send(reqwest::Method::GET, path, NO_BODY).await?;
    if resp.status().as_u16() == 204 {
        return Ok(None);
    }
    json(resp).await.map(Some)
}

async fn post_json<B: Serialize + ?Sized, T: DeserializeOwned>(
    path: &str,
    body: &B,
) -> ApiResult<T> {
    json(send(reqwest::Method::POST, path, Some(body)).await?).await
}

async fn put_json<B: Serialize + ?Sized, T: DeserializeOwned>(
    path: &str,
    body: &B,
) -> ApiResult<T> {
    json(send(reqwest::Method::PUT, path, Some(body)).await?).await
}

/// POST with no request body, decoding a JSON response (start/pause/resume).
async fn post_empty<T: DeserializeOwned>(path: &str) -> ApiResult<T> {
    json(send(reqwest::Method::POST, path, NO_BODY).await?).await
}

/// POST with neither request nor response body of interest (tag assignment).
async fn post_nothing(path: &str) -> ApiResult<()> {
    send(reqwest::Method::POST, path, NO_BODY).await.map(|_| ())
}

async fn post_no_content<B: Serialize + ?Sized>(path: &str, body: &B) -> ApiResult<()> {
    send(reqwest::Method::POST, path, Some(body))
        .await
        .map(|_| ())
}

async fn delete(path: &str) -> ApiResult<()> {
    send(reqwest::Method::DELETE, path, NO_BODY)
        .await
        .map(|_| ())
}

fn list_path(prefix: &str, offset: u64, limit: u64, q: Option<&str>) -> String {
    let mut p = format!("{prefix}?offset={offset}&limit={limit}");
    if let Some(q) = q {
        p.push_str("&q=");
        p.push_str(&crate::logic::urlencode(q));
    }
    p
}

fn with_sort(mut path: String, sort: Option<&str>) -> String {
    if let Some(s) = sort {
        path.push_str("&sort=");
        path.push_str(&crate::logic::urlencode(s));
    }
    path
}

// ---- auth ----

pub async fn login(username: &str, password: &str) -> ApiResult<()> {
    // Deliberately not via check(): a failed login must show inline, not redirect.
    let resp = reqwest::Client::new()
        .post(format!("{}/rest/v1/login", base()))
        .json(&LoginRequest {
            username: username.into(),
            password: password.into(),
        })
        .send()
        .await
        .map_err(net)?;
    match resp.status().as_u16() {
        204 => Ok(()),
        401 => Err(ApiError::Server {
            status: 401,
            message: "invalid username or password".into(),
        }),
        s => Err(ApiError::Server {
            status: s,
            message: format!("HTTP {s}"),
        }),
    }
}

pub async fn logout() -> ApiResult<()> {
    post_nothing("/rest/v1/logout").await
}

/// Whether the API answers at all, without needing a session.
///
/// Any HTTP status proves the server is there — a 401 is a *success* for this
/// question. Only a transport failure means unreachable. Deliberately not via
/// [`check`], which would treat the 401 as "log in" and redirect to the page
/// asking this in the first place.
///
/// Probes a `/rest` path rather than `/health` because `dx serve` only proxies
/// `/rest` to the API in development; `/health` would hit the dev server and
/// answer even with the API down, which is precisely the case worth catching.
/// Whether the server has `[mgmt.oidc]` configured (204 from the probe).
pub async fn sso_available() -> bool {
    reqwest::Client::new()
        .get(format!("{}/rest/v1/oidc/login?probe", base()))
        .send()
        .await
        .is_ok_and(|r| r.status().as_u16() == 204)
}

/// Where the SSO button sends the browser; the server redirects on to the
/// provider and back to `/ui` with a session.
pub fn sso_login_url() -> String {
    format!("{}/rest/v1/oidc/login", base())
}

pub async fn api_reachable() -> bool {
    reqwest::Client::new()
        .get(format!("{}/rest/v1/session", base()))
        .header(AJAX_HEADER.0, AJAX_HEADER.1)
        .send()
        .await
        .is_ok()
}
