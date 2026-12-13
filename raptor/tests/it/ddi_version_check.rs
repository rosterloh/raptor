//! `[ddi] version_attribute`: the device-reported running version against the
//! installed set's version (#219).

use crate::common;

use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use raptor::domain::rollout::evaluate_rollouts;
use raptor::domain::version_check::{VersionMismatch, mismatches};
use raptor::entity::target;
use raptor::state::AppState;
use sea_orm::{ColumnTrait, EntityTrait, QueryFilter};
use serde_json::{Value, json};
use tower::ServiceExt;

fn ddi_json(method: &str, uri: &str, body: Value) -> Request<Body> {
    Request::builder()
        .method(method)
        .uri(uri)
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(body.to_string()))
        .unwrap()
}

async fn mgmt(app: &Router, method: &str, uri: &str, body: Option<Value>) -> Value {
    common::body_json(
        app.clone()
            .oneshot(common::req(method, uri, body))
            .await
            .unwrap(),
    )
    .await
}

/// Set `r` at version 2.0; returns its id.
async fn ds_2_0(app: &Router) -> i64 {
    let sm = common::create_module(app, "fw").await;
    let body = json!([{"name": "r", "version": "2.0", "type": "os", "modules": [{"id": sm}]}]);
    mgmt(app, "POST", "/rest/v1/distributionsets", Some(body)).await[0]["id"]
        .as_i64()
        .unwrap()
}

async fn succeed(app: &Router, cid: &str, aid: i64) {
    let fb = json!({"status": {"execution": "closed", "result": {"finished": "success"}}});
    let uri = format!("/DEFAULT/controller/v1/{cid}/deploymentBase/{aid}/feedback");
    let req = ddi_json("POST", &uri, fb);
    assert_eq!(common::status(app, req).await, StatusCode::OK);
}

/// `d1` reports `before` (when given), then has set 2.0 installed through a
/// successful DDI deployment.
async fn installed_2_0(app: &Router, before: Option<Value>) {
    let ds = ds_2_0(app).await;
    common::create_target(app, "d1").await;
    if let Some(data) = before {
        report(app, "d1", data).await;
    }
    let aid = common::assign(app, "d1", ds).await;
    succeed(app, "d1", aid).await;
}

async fn report(app: &Router, cid: &str, data: Value) {
    let body = json!({"mode": "merge", "data": data});
    let req = ddi_json(
        "PUT",
        &format!("/DEFAULT/controller/v1/{cid}/configData"),
        body,
    );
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

/// Whether the next DDI poll asks `cid` for its attributes.
async fn asks_for_attributes(app: &Router, cid: &str) -> bool {
    let resp = app
        .clone()
        .oneshot(common::ddi_get(&format!("/DEFAULT/controller/v1/{cid}")))
        .await
        .unwrap();
    common::body_json(resp).await["_links"]
        .get("configData")
        .is_some()
}

fn with_attribute(cfg: &mut raptor::config::Config) {
    cfg.ddi.version_attribute = Some("sw_version".into());
}

#[tokio::test]
async fn matching_version_is_not_flagged() {
    let (app, st) = common::setup_with(with_attribute).await;
    installed_2_0(&app, None).await;
    report(&app, "d1", json!({"sw_version": "2.0"})).await;
    assert_eq!(check(&st).await, None);
    let t = mgmt(&app, "GET", "/rest/v1/targets/d1", None).await;
    assert!(t.get("versionMismatch").is_none());
    assert!(!asks_for_attributes(&app, "d1").await);
}

#[tokio::test]
async fn differing_version_is_flagged() {
    let (app, st) = common::setup_with(with_attribute).await;
    installed_2_0(&app, None).await;
    report(&app, "d1", json!({"sw_version": "1.0"})).await;
    assert_eq!(
        check(&st).await,
        Some(VersionMismatch {
            reported: "1.0".into(),
            expected: "2.0".into()
        })
    );
    let mismatch = json!({"reported": "1.0", "expected": "2.0"});
    let t = mgmt(&app, "GET", "/rest/v1/targets/d1", None).await;
    assert_eq!(t["versionMismatch"], mismatch);
    let list = mgmt(&app, "GET", "/rest/v1/targets", None).await;
    assert_eq!(list["content"][0]["versionMismatch"], mismatch);
    // Still mismatched, so the device is asked again on the next poll.
    assert!(asks_for_attributes(&app, "d1").await);
}

#[tokio::test]
async fn absent_attribute_is_not_flagged() {
    let (app, st) = common::setup_with(with_attribute).await;
    installed_2_0(&app, None).await;
    report(&app, "d1", json!({"hw": "rev2"})).await;
    assert_eq!(check(&st).await, None);
    assert!(!asks_for_attributes(&app, "d1").await);
}

#[tokio::test]
async fn unset_config_never_flags() {
    let (app, st) = common::setup().await;
    installed_2_0(&app, None).await;
    report(&app, "d1", json!({"sw_version": "1.0"})).await;
    assert_eq!(check(&st).await, None);
    assert!(!asks_for_attributes(&app, "d1").await);
}

/// The device sent its version before the update, so success re-requests it:
/// the report from the rebooted image is the one that counts.
#[tokio::test]
async fn success_rerequests_attributes_from_a_reporting_device() {
    let (app, st) = common::setup_with(with_attribute).await;
    installed_2_0(&app, Some(json!({"sw_version": "1.0"}))).await;
    assert!(asks_for_attributes(&app, "d1").await);
    // Still the pre-update value: unconfirmed until the device reports again.
    assert!(check(&st).await.is_some());
    report(&app, "d1", json!({"sw_version": "2.0"})).await;
    assert_eq!(check(&st).await, None);
    assert!(!asks_for_attributes(&app, "d1").await);
}

#[tokio::test]
async fn success_leaves_a_non_reporting_device_alone() {
    let (app, _) = common::setup_with(with_attribute).await;
    installed_2_0(&app, Some(json!({"hw": "rev2"}))).await;
    assert!(!asks_for_attributes(&app, "d1").await);
}

/// A one-group rollout over `dev-0`, which first reports `before`; returns
/// the rollout id once `dev-0` has reported success.
async fn rollout_succeeded(app: &Router, before: Value) -> i64 {
    let ds = ds_2_0(app).await;
    common::create_target(app, "dev-0").await;
    report(app, "dev-0", before).await;
    let body = json!({
        "name": "r1",
        "distributionSetId": ds,
        "targetFilterQuery": "controllerId==dev-*",
        "amountGroups": 1,
        "successCondition": {"condition": "THRESHOLD", "expression": "100"},
    });
    let id = mgmt(app, "POST", "/rest/v1/rollouts", Some(body)).await["id"]
        .as_i64()
        .unwrap();
    mgmt(app, "POST", &format!("/rest/v1/rollouts/{id}/start"), None).await;
    let actions = mgmt(app, "GET", "/rest/v1/actions", None).await;
    succeed(app, "dev-0", actions["content"][0]["id"].as_i64().unwrap()).await;
    id
}

async fn rollout_status(app: &Router, id: i64) -> Value {
    mgmt(app, "GET", &format!("/rest/v1/rollouts/{id}"), None).await["status"].clone()
}

#[tokio::test]
async fn rollout_waits_for_a_confirmed_version() {
    let (app, st) = common::setup_with(with_attribute).await;
    let id = rollout_succeeded(&app, json!({"sw_version": "1.0"})).await;
    evaluate_rollouts(&st).await.unwrap();
    assert_eq!(rollout_status(&app, id).await, "running");

    report(&app, "dev-0", json!({"sw_version": "2.0"})).await;
    evaluate_rollouts(&st).await.unwrap();
    assert_eq!(rollout_status(&app, id).await, "finished");
}

#[tokio::test]
async fn rollout_counts_a_non_reporting_device_as_before() {
    let (app, st) = common::setup_with(with_attribute).await;
    let id = rollout_succeeded(&app, json!({"hw": "rev2"})).await;
    evaluate_rollouts(&st).await.unwrap();
    assert_eq!(rollout_status(&app, id).await, "finished");
}
