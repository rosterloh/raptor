//! Management (`/rest/v1/...`) API: each submodule owns one resource family
//! and exposes a `routes()` (or `router()`) building just its own routes;
//! [`router`] merges them all and applies the `mgmt_auth` middleware once,
//! covering every merged route. `login` is deliberately excluded — see its
//! module doc. `/{tenant}/rest/...` (hawkBit 1.2.1) reaches the same routes
//! through [`tenant_alias`].

pub mod action_status_codes;
pub mod actions;
pub mod artifacts;
pub mod auto_assignments;
pub mod crash_groups;
pub mod diagnostics;
pub mod distribution_sets;
pub mod events;
pub mod login;
pub mod mappers;
pub mod metadata;
pub mod oidc;
pub mod rollouts;
pub mod software_modules;
pub mod system;
pub mod tags;
pub mod target_filters;
pub mod targets;
pub mod types;
pub mod users;

use crate::state::AppState;
use axum::Router;
use axum::extract::{FromRequestParts, Request};
use axum::http::Uri;
use axum::http::request::Parts;
use axum::middleware;
use std::convert::Infallible;

/// `/{tenant}` when the request came in on the tenant alias, else empty.
/// Prepended to Management API `_links` so a client stays on the path it used.
/// Holds the configured tenant, not the request's casing, like `ddi_base`.
#[derive(Clone, Debug, Default)]
pub struct TenantPrefix(pub String);

impl<S: Send + Sync> FromRequestParts<S> for TenantPrefix {
    type Rejection = Infallible;

    async fn from_request_parts(parts: &mut Parts, _: &S) -> Result<Self, Infallible> {
        Ok(parts.extensions.get::<Self>().cloned().unwrap_or_default())
    }
}

/// Absolute base for Management API `_links`: [`crate::util::base_url`] plus
/// any [`TenantPrefix`].
pub struct MgmtBase(pub String);

impl FromRequestParts<AppState> for MgmtBase {
    type Rejection = Infallible;

    async fn from_request_parts(parts: &mut Parts, st: &AppState) -> Result<Self, Infallible> {
        let TenantPrefix(prefix) = TenantPrefix::from_request_parts(parts, st).await?;
        Ok(Self(format!(
            "{}{prefix}",
            crate::util::base_url(&st.cfg, &parts.headers)
        )))
    }
}

/// Rewrite `/{tenant}/rest/...` to `/rest/...` when `{tenant}` matches the
/// configured tenant (case-insensitively, as DDI does), recording the prefix
/// as a [`TenantPrefix`] extension. Any other request is returned unchanged,
/// so a wrong tenant falls through to the router's ordinary 404.
pub fn tenant_alias(tenant: &str, mut req: Request) -> Request {
    let Some(rest) = strip_tenant(tenant, req.uri()) else {
        return req;
    };
    let mut parts = req.uri().clone().into_parts();
    parts.path_and_query = rest.parse().ok();
    let Ok(uri) = Uri::from_parts(parts) else {
        return req;
    };
    *req.uri_mut() = uri;
    req.extensions_mut()
        .insert(TenantPrefix(format!("/{tenant}")));
    req
}

/// The path and query after `/{tenant}`, if the path is `/{tenant}/rest/...`.
fn strip_tenant(tenant: &str, uri: &Uri) -> Option<String> {
    let (seg, tail) = uri.path().strip_prefix('/')?.split_once('/')?;
    if !seg.eq_ignore_ascii_case(tenant) || !tail.starts_with("rest/") {
        return None;
    }
    Some(match uri.query() {
        Some(q) => format!("/{tail}?{q}"),
        None => format!("/{tail}"),
    })
}

pub fn router(state: AppState) -> Router<AppState> {
    // A limit beyond the address space means "no limit", not a truncated one.
    let max_artifact_size = usize::try_from(state.cfg.max_artifact_size).unwrap_or(usize::MAX);
    Router::new()
        .merge(software_modules::routes())
        .merge(artifacts::routes(max_artifact_size))
        .merge(types::routes(max_artifact_size))
        .merge(metadata::routes())
        .merge(targets::routes())
        .merge(diagnostics::routes())
        .merge(crash_groups::routes())
        .merge(distribution_sets::routes())
        .merge(actions::routes())
        .merge(action_status_codes::routes())
        .merge(rollouts::routes())
        .merge(target_filters::routes())
        .merge(auto_assignments::routes())
        .merge(tags::routes())
        .merge(system::routes())
        .merge(events::routes())
        .merge(login::gated_routes())
        .merge(users::routes())
        .route_layer(middleware::from_fn_with_state(
            state,
            crate::auth::mgmt::mgmt_auth,
        ))
}

#[cfg(test)]
mod tests {
    use super::strip_tenant;
    use axum::http::Uri;

    #[test]
    fn strip_tenant_matches_only_the_configured_tenant() {
        let strip = |u: &str| strip_tenant("DEFAULT", &u.parse::<Uri>().expect("valid uri"));
        assert_eq!(
            strip("/default/rest/v1/targets?limit=1").as_deref(),
            Some("/rest/v1/targets?limit=1")
        );
        assert_eq!(
            strip("/DEFAULT/rest/v1/targets").as_deref(),
            Some("/rest/v1/targets")
        );
        assert_eq!(strip("/other/rest/v1/targets"), None);
        assert_eq!(strip("/DEFAULT/controller/v1/dev"), None);
        assert_eq!(strip("/rest/v1/targets"), None);
        assert_eq!(strip("/DEFAULT/restless"), None);
    }
}
