//! Action status code catalogue (#217): CRUD, list filtering and sorting, the
//! undocumented-codes list, and the codes the server writes on its own
//! statuses when `[action_status_codes]` sets them.

use crate::common::{self, body_json, multipart_upload, req, setup, setup_with};

use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use raptor::config::Config;
use raptor::entity::{action, action_status};
use raptor::state::AppState;
use sea_orm::{ColumnTrait, EntityTrait, QueryFilter, QueryOrder};
use serde_json::{Value, json};
use tower::ServiceExt;

const BASE: &str = "/rest/v1/action-status-codes";

async fn call(
    app: &axum::Router,
    method: &str,
    uri: &str,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let resp = app.clone().oneshot(req(method, uri, body)).await.unwrap();
    let status = resp.status();
    (status, body_json(resp).await)
}

async fn post_code(app: &axum::Router, code: i32, name: &str, severity: &str) -> i64 {
    let (s, b) = call(
        app,
        "POST",
        BASE,
        Some(json!({"code": code, "name": name, "severity": severity})),
    )
    .await;
    assert_eq!(s, StatusCode::CREATED, "{b}");
    b["id"].as_i64().unwrap()
}

fn codes_of(page: &Value) -> Vec<i64> {
    page["content"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["code"].as_i64().unwrap())
        .collect()
}

/// Every server-written code set, each to a distinct value.
fn all_codes(c: &mut Config) {
    let s = &mut c.action_status_codes;
    s.assigned = Some(1);
    s.offline_assigned = Some(2);
    s.skipped = Some(3);
    s.retrieved = Some(4);
    s.download = Some(5);
    s.auto_confirmation = Some(6);
    s.wait_for_confirmation = Some(7);
    s.canceling = Some(8);
    s.canceled = Some(9);
}

async fn history(st: &AppState, action_id: i64) -> Vec<(String, Option<i32>)> {
    action_status::Entity::find()
        .filter(action_status::Column::ActionId.eq(action_id))
        .order_by_asc(action_status::Column::Id)
        .all(&st.db)
        .await
        .unwrap()
        .into_iter()
        .map(|s| (s.status, s.code))
        .collect()
}

async fn last_code(st: &AppState, action_id: i64) -> Option<i32> {
    action::Entity::find_by_id(action_id)
        .one(&st.db)
        .await
        .unwrap()
        .unwrap()
        .last_status_code
}

/// A complete set with one artifact (`fw.bin`); returns (module id, set id).
async fn set_with_artifact(app: &axum::Router, name: &str) -> (i64, i64) {
    let sm = common::create_module(app, name).await;
    let resp = app
        .clone()
        .oneshot(multipart_upload(
            &format!("/rest/v1/softwaremodules/{sm}/artifacts"),
            "fw.bin",
            b"hello world",
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::CREATED);
    let (s, b) = call(
        app,
        "POST",
        "/rest/v1/distributionsets",
        Some(json!([{"name": name, "version": "1", "type": "os", "modules": [{"id": sm}]}])),
    )
    .await;
    assert_eq!(s, StatusCode::CREATED, "{b}");
    (sm, b[0]["id"].as_i64().unwrap())
}

async fn ddi(app: &axum::Router, uri: &str, range: Option<&str>) -> StatusCode {
    let mut r = Request::get(uri);
    if let Some(range) = range {
        r = r.header(header::RANGE, range);
    }
    app.clone()
        .oneshot(r.body(Body::empty()).unwrap())
        .await
        .unwrap()
        .status()
}

async fn feedback(
    app: &axum::Router,
    cid: &str,
    action_id: i64,
    execution: &str,
    code: Option<i32>,
) {
    let mut status = json!({"execution": execution, "result": {"finished": "none"}});
    if let Some(c) = code {
        status["code"] = json!(c);
    }
    let resp = app
        .clone()
        .oneshot(
            Request::post(format!(
                "/DEFAULT/controller/v1/{cid}/deploymentBase/{action_id}/feedback"
            ))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(
                json!({"id": action_id.to_string(), "status": status}).to_string(),
            ))
            .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
}

#[tokio::test]
async fn crud_matches_hawkbit() {
    let (app, _) = setup().await;
    let (s, created) = call(
        &app,
        "POST",
        BASE,
        Some(json!({"code": 1234, "name": "TEST_CODE"})),
    )
    .await;
    assert_eq!(s, StatusCode::CREATED);
    assert_eq!(created["code"], 1234);
    assert_eq!(created["severity"], "INFO");
    assert!(created.get("description").is_none(), "{created}");
    let id = created["id"].as_i64().unwrap();
    assert!(
        created["_links"]["self"]["href"]
            .as_str()
            .unwrap()
            .ends_with(&format!("{BASE}/{id}"))
    );

    let (s, b) = call(
        &app,
        "POST",
        BASE,
        Some(json!({"code": 1234, "name": "OTHER"})),
    )
    .await;
    assert_eq!(s, StatusCode::CONFLICT, "{b}");
    let (s, _) = call(&app, "POST", BASE, Some(json!({"code": 1, "name": "  "}))).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    let long = "x".repeat(129);
    let (s, _) = call(&app, "POST", BASE, Some(json!({"code": 1, "name": long}))).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);

    let (s, b) = call(
        &app,
        "PUT",
        &format!("{BASE}/{id}"),
        Some(json!({"severity": "WARN", "description": "Test description", "code": 99})),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(b["code"], 1234, "code is fixed after create");
    assert_eq!(b["severity"], "WARN");
    assert_eq!(b["name"], "TEST_CODE");
    assert_eq!(b["description"], "Test description");

    let (s, b) = call(&app, "GET", &format!("{BASE}/{id}"), None).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(b["severity"], "WARN");
    assert_eq!(
        call(&app, "GET", &format!("{BASE}/999"), None).await.0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        call(&app, "GET", &format!("{BASE}/abc"), None).await.0,
        StatusCode::BAD_REQUEST
    );

    assert_eq!(
        call(&app, "DELETE", &format!("{BASE}/{id}"), None).await.0,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        call(&app, "GET", &format!("{BASE}/{id}"), None).await.0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        call(&app, "DELETE", &format!("{BASE}/{id}"), None).await.0,
        StatusCode::NOT_FOUND
    );
}

#[tokio::test]
async fn list_filters_and_sorts() {
    let (app, _) = setup().await;
    post_code(&app, 300, "CORRUPT", "ERROR").await;
    post_code(&app, 100, "slow", "INFO").await;
    post_code(&app, 200, "Retry", "WARN").await;
    post_code(&app, 50, "noise", "TRACE").await;

    let list = |q: &str| {
        let app = app.clone();
        let uri = format!("{BASE}?{q}");
        async move { call(&app, "GET", &uri, None).await }
    };
    let (_, b) = list("").await;
    assert_eq!(
        codes_of(&b),
        [50, 100, 200, 300],
        "default sort is code ASC"
    );
    assert_eq!(b["total"], 4);

    // Severity sorts by level, not alphabetically.
    let (_, b) = list("sort=severity:DESC").await;
    assert_eq!(codes_of(&b), [300, 200, 100, 50]);
    let (_, b) = list("sort=name:ASC").await;
    assert_eq!(codes_of(&b)[0], 300);

    let (_, b) = list("q=severity=in=(warn,ERROR)&sort=code:DESC").await;
    assert_eq!(codes_of(&b), [300, 200]);
    let (_, b) = list("q=severity=ge=INFO;code=lt=300").await;
    assert_eq!(codes_of(&b), [100, 200]);
    let (_, b) = list("q=name==retry").await;
    assert_eq!(codes_of(&b), [200]);
    let (_, b) = list("q=code=gt=60&limit=1&offset=1").await;
    assert_eq!(codes_of(&b), [200]);
    assert_eq!(b["total"], 3);

    assert_eq!(list("q=severity==FATAL").await.0, StatusCode::BAD_REQUEST);
    assert_eq!(list("q=description==x").await.0, StatusCode::BAD_REQUEST);
    assert_eq!(list("sort=id:ASC").await.0, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn undocumented_lists_reported_codes_without_entry() {
    let (app, st) = setup().await;
    let (_, ds) = set_with_artifact(&app, "fw").await;
    common::create_target(&app, "d1").await;
    let aid = common::assign(&app, "d1", ds).await;
    for code in [Some(300), Some(100), None, Some(200), Some(100)] {
        feedback(&app, "d1", aid, "proceeding", code).await;
    }
    assert_eq!(last_code(&st, aid).await, Some(100));

    let (s, b) = call(&app, "GET", &format!("{BASE}/undocumented"), None).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(b["total"], 3);
    assert_eq!(
        b["content"],
        json!([{"code": 100}, {"code": 200}, {"code": 300}])
    );

    let id = post_code(&app, 200, "DOCUMENTED", "WARN").await;
    let (_, b) = call(
        &app,
        "GET",
        &format!("{BASE}/undocumented?offset=1&limit=1"),
        None,
    )
    .await;
    assert_eq!(b["total"], 2);
    assert_eq!(b["content"], json!([{"code": 300}]));

    // Deleting the entry leaves the history alone, so 200 is undocumented again.
    call(&app, "DELETE", &format!("{BASE}/{id}"), None).await;
    let (_, b) = call(&app, "GET", &format!("{BASE}/undocumented"), None).await;
    assert_eq!(b["total"], 3);
}

#[tokio::test]
async fn system_configs_report_codes() {
    let (app, _) = setup_with(|c| c.action_status_codes.canceled = Some(900)).await;
    let (_, b) = call(&app, "GET", "/rest/v1/system/configs", None).await;
    assert_eq!(
        b["action.status.code.canceled"],
        json!({"value": 900, "global": true})
    );
    for key in [
        "assigned",
        "offline-assigned",
        "skipped",
        "retrieved",
        "download",
        "auto-confirmation",
        "wait-for-confirmation",
        "canceling",
    ] {
        assert_eq!(
            b[format!("action.status.code.{key}")]["value"],
            Value::Null,
            "{key}"
        );
    }
    let (s, b) = call(
        &app,
        "GET",
        "/rest/v1/system/configs/action.status.code.canceled",
        None,
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(b["value"], 900);
}

#[tokio::test]
async fn unset_codes_write_nothing_new() {
    let (app, st) = setup().await;
    let (sm, ds) = set_with_artifact(&app, "fw").await;
    common::create_target(&app, "d1").await;
    let aid = common::assign(&app, "d1", ds).await;
    let base = "/DEFAULT/controller/v1/d1";
    assert_eq!(
        ddi(&app, &format!("{base}/deploymentBase/{aid}"), None).await,
        StatusCode::OK
    );
    let dl = format!("{base}/softwaremodules/{sm}/artifacts/fw.bin");
    assert_eq!(ddi(&app, &dl, None).await, StatusCode::OK);
    assert_eq!(history(&st, aid).await, [("running".to_string(), None)]);
    assert_eq!(last_code(&st, aid).await, None);
}

#[tokio::test]
async fn assigned_retrieved_and_download_codes() {
    let (app, st) = setup_with(all_codes).await;
    let (sm, ds) = set_with_artifact(&app, "fw").await;
    common::create_target(&app, "d1").await;
    let aid = common::assign(&app, "d1", ds).await;
    assert_eq!(history(&st, aid).await, [("running".into(), Some(1))]);
    assert_eq!(last_code(&st, aid).await, Some(1));

    let base = "/DEFAULT/controller/v1/d1";
    let deployment = format!("{base}/deploymentBase/{aid}");
    ddi(&app, &deployment, None).await;
    ddi(&app, &deployment, None).await; // newest is already `retrieved`: no second row
    assert_eq!(
        history(&st, aid).await,
        [("running".into(), Some(1)), ("retrieved".into(), Some(4))]
    );
    assert_eq!(last_code(&st, aid).await, Some(4));

    // A re-fetch after device feedback is recorded but keeps the device's code.
    feedback(&app, "d1", aid, "proceeding", Some(50)).await;
    ddi(&app, &deployment, None).await;
    assert_eq!(
        history(&st, aid).await.last(),
        Some(&("retrieved".into(), Some(4)))
    );
    assert_eq!(last_code(&st, aid).await, Some(50));

    // Download: status only, and a Range request writes nothing.
    let dl = format!("{base}/softwaremodules/{sm}/artifacts/fw.bin");
    assert_eq!(ddi(&app, &dl, None).await, StatusCode::OK);
    assert_eq!(
        ddi(&app, &dl, Some("bytes=0-4")).await,
        StatusCode::PARTIAL_CONTENT
    );
    assert_eq!(
        ddi(&app, &format!("{dl}.MD5SUM"), None).await,
        StatusCode::OK
    );
    let h = history(&st, aid).await;
    assert_eq!(
        h.iter().filter(|(s, _)| s == "download").count(),
        1,
        "{h:?}"
    );
    assert_eq!(h.last(), Some(&("download".into(), Some(5))));
    assert_eq!(last_code(&st, aid).await, Some(50));
}

#[tokio::test]
async fn confirmation_codes() {
    let (app, st) = setup_with(|c| {
        all_codes(c);
        c.ddi.confirmation_flow = true;
    })
    .await;
    let (_, ds) = set_with_artifact(&app, "fw").await;
    common::create_target(&app, "d1").await;
    let aid = common::assign(&app, "d1", ds).await;
    assert_eq!(
        history(&st, aid).await,
        [("wait_for_confirmation".into(), Some(7))]
    );
    assert_eq!(last_code(&st, aid).await, Some(7));

    // Activating auto-confirm confirms the waiting action.
    let (s, _) = call(
        &app,
        "POST",
        "/rest/v1/targets/d1/autoConfirm/activate",
        None,
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(
        history(&st, aid).await.last(),
        Some(&("confirmed".into(), Some(6)))
    );
    assert_eq!(last_code(&st, aid).await, Some(6));

    // With auto-confirm already on, the assignment itself is auto-confirmed.
    let (_, ds2) = set_with_artifact(&app, "fw2").await;
    let aid2 = common::assign(&app, "d1", ds2).await;
    assert_eq!(history(&st, aid2).await, [("running".into(), Some(6))]);
    assert_eq!(
        history(&st, aid).await.last(),
        Some(&("canceled".into(), Some(9)))
    );
}

#[tokio::test]
async fn cancel_codes() {
    let (app, st) = setup_with(all_codes).await;
    let (_, ds) = set_with_artifact(&app, "fw").await;
    let (_, ds2) = set_with_artifact(&app, "fw2").await;
    for cid in ["d1", "d2"] {
        common::create_target(&app, cid).await;
    }

    // Manual cancel, then the device fetching it: the retrieved code is on the
    // status only while the action is canceling.
    let a1 = common::assign(&app, "d1", ds).await;
    let (s, _) = call(
        &app,
        "DELETE",
        &format!("/rest/v1/targets/d1/actions/{a1}"),
        None,
    )
    .await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    assert_eq!(
        history(&st, a1).await.last(),
        Some(&("canceling".into(), Some(8)))
    );
    let cancel = format!("/DEFAULT/controller/v1/d1/cancelAction/{a1}");
    assert_eq!(ddi(&app, &cancel, None).await, StatusCode::OK);
    assert_eq!(
        history(&st, a1).await.last(),
        Some(&("retrieved".into(), Some(4)))
    );
    assert_eq!(last_code(&st, a1).await, Some(8));

    // Force cancel.
    let (s, _) = call(
        &app,
        "DELETE",
        &format!("/rest/v1/targets/d1/actions/{a1}?force=true"),
        None,
    )
    .await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    assert_eq!(
        history(&st, a1).await.last(),
        Some(&("canceled".into(), Some(9)))
    );
    assert_eq!(last_code(&st, a1).await, Some(9));

    // Superseded by a new assignment.
    let a2 = common::assign(&app, "d2", ds).await;
    common::assign(&app, "d2", ds2).await;
    assert_eq!(
        history(&st, a2).await.last(),
        Some(&("canceled".into(), Some(9)))
    );

    // Invalidating a set with a soft cancel.
    let a3 = common::assign(&app, "d1", ds2).await;
    let (s, _) = call(
        &app,
        "POST",
        &format!("/rest/v1/distributionsets/{ds2}/invalidate"),
        Some(json!({"actionCancelationType": "soft"})),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(
        history(&st, a3).await.last(),
        Some(&("canceling".into(), Some(8)))
    );
}

#[tokio::test]
async fn rollout_stop_and_delete_codes() {
    let (app, st) = setup_with(all_codes).await;
    let (_, ds) = set_with_artifact(&app, "fw").await;
    common::create_target(&app, "dev-1").await;
    let rollout = |name: &str| {
        json!({
            "name": name,
            "distributionSetId": ds,
            "targetFilterQuery": "controllerId==dev-*",
            "amountGroups": 1,
            "successCondition": {"condition": "THRESHOLD", "expression": "100"},
        })
    };
    let action_of = |st: AppState| async move {
        action::Entity::find()
            .filter(action::Column::Active.eq(true))
            .one(&st.db)
            .await
            .unwrap()
            .unwrap()
            .id
    };

    let (_, r) = call(&app, "POST", "/rest/v1/rollouts", Some(rollout("stopped"))).await;
    let id = r["id"].as_i64().unwrap();
    call(&app, "POST", &format!("/rest/v1/rollouts/{id}/start"), None).await;
    let aid = action_of(st.clone()).await;
    let (s, _) = call(&app, "POST", &format!("/rest/v1/rollouts/{id}/stop"), None).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(
        history(&st, aid).await.last(),
        Some(&("canceling".into(), Some(8)))
    );
    call(
        &app,
        "DELETE",
        &format!("/rest/v1/targets/dev-1/actions/{aid}?force=true"),
        None,
    )
    .await;

    let (_, r) = call(&app, "POST", "/rest/v1/rollouts", Some(rollout("deleted"))).await;
    let id = r["id"].as_i64().unwrap();
    call(&app, "POST", &format!("/rest/v1/rollouts/{id}/start"), None).await;
    let aid = action_of(st.clone()).await;
    call(&app, "DELETE", &format!("/rest/v1/rollouts/{id}"), None).await;
    assert_eq!(
        history(&st, aid).await.last(),
        Some(&("canceled".into(), Some(9)))
    );
}
