//! `[ddi] version_attribute`: the device-reported running version against the
//! installed set's version (#219).

use crate::common;

use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use raptor::domain::version_check::{VersionMismatch, mismatches};
use raptor::entity::target;
use raptor::state::AppState;
use sea_orm::{ColumnTrait, EntityTrait, QueryFilter};
use serde_json::json;
use tower::ServiceExt;

fn ddi_json(method: &str, uri: &str, body: serde_json::Value) -> Request<Body> {
    Request::builder()
        .method(method)
        .uri(uri)
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(body.to_string()))
        .unwrap()
}

/// `d1` with set `r` 2.0 installed through a successful DDI deployment.
async fn installed_2_0(app: &Router) {
    let sm = common::create_module(app, "fw").await;
    let ds = common::body_json(
        app.clone()
            .oneshot(common::req(
                "POST",
                "/rest/v1/distributionsets",
                Some(
                    json!([{"name": "r", "version": "2.0", "type": "os", "modules": [{"id": sm}]}]),
                ),
            ))
            .await
            .unwrap(),
    )
    .await[0]["id"]
        .as_i64()
        .unwrap();
    common::create_target(app, "d1").await;
    let aid = common::assign(app, "d1", ds).await;
    let fb = json!({"status": {"execution": "closed", "result": {"finished": "success"}}});
    let uri = format!("/DEFAULT/controller/v1/d1/deploymentBase/{aid}/feedback");
    assert_eq!(
        common::status(app, ddi_json("POST", &uri, fb)).await,
        StatusCode::OK
    );
}

async fn report(app: &Router, data: serde_json::Value) {
    let body = json!({"mode": "merge", "data": data});
    let req = ddi_json("PUT", "/DEFAULT/controller/v1/d1/configData", body);
    assert_eq!(common::status(app, req).await, StatusCode::OK);
}

async fn check(st: &AppState) -> Option<VersionMismatch> {
    let t = target::Entity::find()
        .filter(target::Column::ControllerId.eq("d1"))
        .all(&st.db)
        .await
        .unwrap();
    let mut m = mismatches(st, &t).await.unwrap();
    m.remove(&t[0].id)
}

fn with_attribute(cfg: &mut raptor::config::Config) {
    cfg.ddi.version_attribute = Some("sw_version".into());
}

#[tokio::test]
async fn matching_version_is_not_flagged() {
    let (app, st) = common::setup_with(with_attribute).await;
    installed_2_0(&app).await;
    report(&app, json!({"sw_version": "2.0"})).await;
    assert_eq!(check(&st).await, None);
}

#[tokio::test]
async fn differing_version_is_flagged() {
    let (app, st) = common::setup_with(with_attribute).await;
    installed_2_0(&app).await;
    report(&app, json!({"sw_version": "1.0"})).await;
    assert_eq!(
        check(&st).await,
        Some(VersionMismatch {
            reported: "1.0".into(),
            expected: "2.0".into()
        })
    );
}

#[tokio::test]
async fn absent_attribute_is_not_flagged() {
    let (app, st) = common::setup_with(with_attribute).await;
    installed_2_0(&app).await;
    report(&app, json!({"hw": "rev2"})).await;
    assert_eq!(check(&st).await, None);
}

#[tokio::test]
async fn unset_config_never_flags() {
    let (app, st) = common::setup().await;
    installed_2_0(&app).await;
    report(&app, json!({"sw_version": "1.0"})).await;
    assert_eq!(check(&st).await, None);
}
