//! `/{tenant}/rest/v1/...` as an alias of `/rest/v1/...` (hawkBit 1.2.1, #243).

use crate::common::{self, body_json, req, req_as};

use axum::body::Body;
use axum::http::{Request, StatusCode};
use serde_json::json;
use tower::ServiceExt;

#[tokio::test]
async fn tenant_path_serves_the_management_api() {
    let (app, _) = common::setup().await;
    let resp = app
        .clone()
        .oneshot(req(
            "POST",
            "/DEFAULT/rest/v1/targets",
            Some(json!([{"controllerId": "dev-1"}])),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::CREATED);
    assert_eq!(
        body_json(resp).await[0]["_links"]["self"]["href"],
        "http://localhost:8080/DEFAULT/rest/v1/targets/dev-1"
    );

    let resp = app
        .clone()
        .oneshot(req(
            "GET",
            "/DEFAULT/rest/v1/targets?q=controllerId==dev-1",
            None,
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(body_json(resp).await["total"], 1);
}

#[tokio::test]
async fn tenant_matches_case_insensitively_and_links_use_the_configured_spelling() {
    let (app, _) = common::setup().await;
    common::create_target(&app, "dev-1").await;
    let resp = app
        .clone()
        .oneshot(req("GET", "/default/rest/v1/targets/dev-1", None))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(
        body_json(resp).await["_links"]["self"]["href"],
        "http://localhost:8080/DEFAULT/rest/v1/targets/dev-1"
    );
}

#[tokio::test]
async fn another_tenant_is_not_found() {
    let (app, _) = common::setup().await;
    common::create_target(&app, "dev-1").await;
    for uri in ["/other/rest/v1/targets", "/other/rest/v1/targets/dev-1"] {
        assert_eq!(
            common::status(&app, req("GET", uri, None)).await,
            StatusCode::NOT_FOUND,
            "{uri}"
        );
    }
}

#[tokio::test]
async fn plain_rest_path_keeps_unprefixed_links() {
    let (app, _) = common::setup().await;
    common::create_target(&app, "dev-1").await;
    let resp = app
        .clone()
        .oneshot(req("GET", "/rest/v1/targets/dev-1", None))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(
        body_json(resp).await["_links"]["self"]["href"],
        "http://localhost:8080/rest/v1/targets/dev-1"
    );

    let resp = app
        .clone()
        .oneshot(req(
            "POST",
            "/rest/v1/targettags",
            Some(json!([{"name": "t"}])),
        ))
        .await
        .unwrap();
    assert_eq!(
        body_json(resp).await[0]["_links"]["self"]["href"],
        "/rest/v1/targettags/1"
    );
}

#[tokio::test]
async fn relative_links_keep_the_tenant_prefix() {
    let (app, _) = common::setup().await;
    let resp = app
        .clone()
        .oneshot(req(
            "POST",
            "/DEFAULT/rest/v1/targettags",
            Some(json!([{"name": "t"}])),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::CREATED);
    let body = body_json(resp).await;
    assert_eq!(
        body[0]["_links"]["self"]["href"],
        "/DEFAULT/rest/v1/targettags/1"
    );
    assert_eq!(
        body[0]["_links"]["assignedTargets"]["href"],
        "/DEFAULT/rest/v1/targettags/1/assigned"
    );

    let resp = app
        .clone()
        .oneshot(req("GET", "/DEFAULT/rest/v1/softwaremoduletypes", None))
        .await
        .unwrap();
    let href = body_json(resp).await["content"][0]["_links"]["self"]["href"].clone();
    assert!(
        href.as_str()
            .unwrap()
            .starts_with("/DEFAULT/rest/v1/softwaremoduletypes/"),
        "{href}"
    );
}

#[tokio::test]
async fn tenant_path_keeps_auth_and_the_role_gate() {
    let (app, st) = common::setup().await;
    let anon = Request::get("/DEFAULT/rest/v1/targets")
        .body(Body::empty())
        .unwrap();
    assert_eq!(common::status(&app, anon).await, StatusCode::UNAUTHORIZED);

    common::insert_user(&st, "viewer", "read_only", "local").await;
    assert_eq!(
        common::status(
            &app,
            req_as("viewer", "GET", "/DEFAULT/rest/v1/targets", None)
        )
        .await,
        StatusCode::OK
    );
    assert_eq!(
        common::status(
            &app,
            req_as("viewer", "GET", "/DEFAULT/rest/v1/users", None)
        )
        .await,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        common::status(
            &app,
            req_as(
                "viewer",
                "POST",
                "/DEFAULT/rest/v1/targets",
                Some(json!([{"controllerId": "dev-1"}]))
            )
        )
        .await,
        StatusCode::FORBIDDEN
    );
}
