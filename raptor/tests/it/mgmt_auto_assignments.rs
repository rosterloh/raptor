use crate::common;

use axum::Router;
use axum::http::StatusCode;
use raptor::domain::auto_assignment::auto_assign_all;
use raptor::entity::action;
use raptor::state::AppState;
use sea_orm::EntityTrait;
use serde_json::{Value, json};
use tower::ServiceExt;

/// A complete `os` set at `version`; returns its id.
async fn complete_ds(app: &Router, version: &str) -> i64 {
    let sm = common::body_json(
        app.clone()
            .oneshot(common::req(
                "POST",
                "/rest/v1/softwaremodules",
                Some(json!([{"name": "rootfs", "version": version, "type": "os"}])),
            ))
            .await
            .unwrap(),
    )
    .await[0]["id"]
        .as_i64()
        .unwrap();
    common::body_json(
        app.clone()
            .oneshot(common::req(
                "POST",
                "/rest/v1/distributionsets",
                Some(json!([{"name": "stable", "version": version, "type": "os", "modules": [{"id": sm}]}])),
            ))
            .await
            .unwrap(),
    )
    .await[0]["id"]
        .as_i64()
        .unwrap()
}

async fn call(app: &Router, method: &str, uri: &str, body: Option<Value>) -> (StatusCode, Value) {
    let resp = app
        .clone()
        .oneshot(common::req(method, uri, body))
        .await
        .unwrap();
    let status = resp.status();
    let bytes = axum::body::to_bytes(resp.into_body(), usize::MAX)
        .await
        .unwrap();
    let v = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap()
    };
    (status, v)
}

async fn create(app: &Router, body: Value) -> Value {
    let (s, v) = call(app, "POST", "/rest/v1/autoassignments", Some(body)).await;
    assert_eq!(s, StatusCode::CREATED, "{v}");
    v
}

async fn get(app: &Router, id: i64) -> Value {
    let (s, v) = call(app, "GET", &format!("/rest/v1/autoassignments/{id}"), None).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    v
}

async fn op(app: &Router, id: i64, op: &str) -> StatusCode {
    call(
        app,
        "POST",
        &format!("/rest/v1/autoassignments/{id}/{op}"),
        None,
    )
    .await
    .0
}

async fn assigned_ds_id(app: &Router, cid: &str) -> Option<i64> {
    let (s, v) = call(
        app,
        "GET",
        &format!("/rest/v1/targets/{cid}/assignedDS"),
        None,
    )
    .await;
    (s == StatusCode::OK).then(|| v["id"].as_i64().unwrap())
}

fn link_names(v: &Value) -> Vec<String> {
    let mut k: Vec<String> = v["_links"].as_object().unwrap().keys().cloned().collect();
    k.sort();
    k
}

#[tokio::test]
async fn create_assigns_matching_targets_and_reads_back() {
    let (app, _) = common::setup().await;
    let ds = complete_ds(&app, "1.0").await;
    for cid in ["dev-1", "dev-2", "prod-1"] {
        common::create_target(&app, cid).await;
    }

    let a = create(
        &app,
        json!({"name": "devs", "description": "all dev boards",
               "targetFilterQuery": "controllerId==dev-*", "distributionSetId": ds,
               "actionType": "soft", "weight": 400}),
    )
    .await;
    let id = a["id"].as_i64().unwrap();
    assert_eq!(a["name"], "devs");
    assert_eq!(a["description"], "all dev boards");
    assert_eq!(a["targetFilterQuery"], "controllerId==dev-*");
    assert_eq!(a["distributionSetId"], ds);
    assert_eq!(a["actionType"], "soft");
    assert_eq!(a["weight"], 400);
    assert_eq!(a["confirmationRequired"], false);
    // No startAt, no approval gate: started and run on creation.
    assert_eq!(a["status"], "running");
    assert!(a.get("approvalDecidedBy").is_none());
    assert_eq!(link_names(&a), ["distributionset", "pause", "self"]);
    assert_eq!(a["_links"]["distributionset"]["name"], "stable:1.0");

    assert_eq!(assigned_ds_id(&app, "dev-1").await, Some(ds));
    assert_eq!(assigned_ds_id(&app, "dev-2").await, Some(ds));
    assert_eq!(assigned_ds_id(&app, "prod-1").await, None);

    assert_eq!(get(&app, id).await, a);
    let (s, _) = call(&app, "GET", "/rest/v1/autoassignments/999", None).await;
    assert_eq!(s, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn create_rejects_bad_input() {
    let (app, _) = common::setup().await;
    let ds = complete_ds(&app, "1.0").await;
    let (_, empty) = call(
        &app,
        "POST",
        "/rest/v1/distributionsets",
        Some(json!([{"name": "empty", "version": "1.0", "type": "os"}])),
    )
    .await;
    let empty = empty[0]["id"].as_i64().unwrap();
    let base = json!({"name": "a", "targetFilterQuery": "name==*", "distributionSetId": ds});
    let with = |k: &str, v: Value| {
        let mut b = base.clone();
        b[k] = v;
        b
    };

    for (body, want) in [
        (
            with("actionType", json!("timeforced")),
            StatusCode::BAD_REQUEST,
        ),
        (with("weight", json!(1001)), StatusCode::BAD_REQUEST),
        (with("weight", json!(-1)), StatusCode::BAD_REQUEST),
        (
            with("targetFilterQuery", json!("nope==1")),
            StatusCode::BAD_REQUEST,
        ),
        (
            with("distributionSetId", json!(empty)),
            StatusCode::BAD_REQUEST,
        ),
        (with("distributionSetId", json!(999)), StatusCode::NOT_FOUND),
    ] {
        let (s, v) = call(&app, "POST", "/rest/v1/autoassignments", Some(body.clone())).await;
        assert_eq!(s, want, "{body} -> {v}");
    }

    create(&app, base.clone()).await;
    let (s, _) = call(&app, "POST", "/rest/v1/autoassignments", Some(base)).await;
    assert_eq!(s, StatusCode::CONFLICT);
}

#[tokio::test]
async fn list_pages_and_filters() {
    let (app, _) = common::setup().await;
    let ds = complete_ds(&app, "1.0").await;
    let mut ids = vec![];
    for (name, ty) in [("a", "forced"), ("b", "soft"), ("c", "downloadonly")] {
        let a = create(
            &app,
            json!({"name": name, "targetFilterQuery": "name==x", "distributionSetId": ds, "actionType": ty}),
        )
        .await;
        ids.push(a["id"].as_i64().unwrap());
    }
    assert_eq!(op(&app, ids[1], "pause").await, StatusCode::NO_CONTENT);

    let (_, page) = call(&app, "GET", "/rest/v1/autoassignments?limit=2", None).await;
    assert_eq!(page["total"], 3);
    assert_eq!(page["size"], 2);

    let (_, v) = call(
        &app,
        "GET",
        "/rest/v1/autoassignments?q=status==paused",
        None,
    )
    .await;
    assert_eq!(v["total"], 1);
    assert_eq!(v["content"][0]["name"], "b");

    let (_, v) = call(
        &app,
        "GET",
        "/rest/v1/autoassignments?q=actionType==downloadonly",
        None,
    )
    .await;
    assert_eq!(v["content"][0]["name"], "c");

    let (_, v) = call(&app, "GET", "/rest/v1/autoassignments?sort=name:DESC", None).await;
    assert_eq!(v["content"][0]["name"], "c");

    let (s, _) = call(&app, "GET", "/rest/v1/autoassignments?q=bogus==1", None).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn update_changes_only_name_and_description_and_delete_is_204() {
    let (app, _) = common::setup().await;
    let ds = complete_ds(&app, "1.0").await;
    let a = create(
        &app,
        json!({"name": "a", "targetFilterQuery": "name==x", "distributionSetId": ds}),
    )
    .await;
    let id = a["id"].as_i64().unwrap();
    create(
        &app,
        json!({"name": "taken", "targetFilterQuery": "name==x", "distributionSetId": ds}),
    )
    .await;

    let (s, v) = call(
        &app,
        "PUT",
        &format!("/rest/v1/autoassignments/{id}"),
        Some(json!({"name": "b", "description": "d", "targetFilterQuery": "name==other"})),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(v["name"], "b");
    assert_eq!(v["description"], "d");
    assert_eq!(v["targetFilterQuery"], "name==x");
    assert_eq!(v["status"], a["status"]);

    let (s, _) = call(
        &app,
        "PUT",
        &format!("/rest/v1/autoassignments/{id}"),
        Some(json!({"name": "taken"})),
    )
    .await;
    assert_eq!(s, StatusCode::CONFLICT);

    let (s, _) = call(
        &app,
        "DELETE",
        &format!("/rest/v1/autoassignments/{id}"),
        None,
    )
    .await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    let (s, _) = call(&app, "GET", &format!("/rest/v1/autoassignments/{id}"), None).await;
    assert_eq!(s, StatusCode::NOT_FOUND);
}

async fn setup_approval() -> (Router, AppState) {
    common::setup_with(|c| c.auto_assignment_approval_enabled = true).await
}

#[tokio::test]
async fn approval_gates_assignment() {
    let (app, st) = setup_approval().await;
    let ds = complete_ds(&app, "1.0").await;
    common::create_target(&app, "dev-1").await;
    let a = create(
        &app,
        json!({"name": "a", "targetFilterQuery": "controllerId==dev-*", "distributionSetId": ds}),
    )
    .await;
    let id = a["id"].as_i64().unwrap();
    assert_eq!(a["status"], "waiting_for_approval");
    assert_eq!(
        link_names(&a),
        ["approve", "deny", "distributionset", "self"]
    );
    assert_eq!(assigned_ds_id(&app, "dev-1").await, None);
    auto_assign_all(&st).await.unwrap();
    assert_eq!(assigned_ds_id(&app, "dev-1").await, None);

    assert_eq!(op(&app, id, "start").await, StatusCode::CONFLICT);
    assert_eq!(
        op(&app, id, "approve?remark=ok").await,
        StatusCode::NO_CONTENT
    );
    let a = get(&app, id).await;
    assert_eq!(a["status"], "ready");
    assert_eq!(a["approvalDecidedBy"], "admin");
    assert_eq!(a["approvalRemark"], "ok");
    assert_eq!(op(&app, id, "approve").await, StatusCode::CONFLICT);

    auto_assign_all(&st).await.unwrap();
    assert_eq!(get(&app, id).await["status"], "running");
    assert_eq!(assigned_ds_id(&app, "dev-1").await, Some(ds));
}

#[tokio::test]
async fn denied_never_assigns() {
    let (app, st) = setup_approval().await;
    let ds = complete_ds(&app, "1.0").await;
    common::create_target(&app, "dev-1").await;
    let id = create(
        &app,
        json!({"name": "a", "targetFilterQuery": "controllerId==dev-*", "distributionSetId": ds}),
    )
    .await["id"]
        .as_i64()
        .unwrap();
    assert_eq!(op(&app, id, "deny").await, StatusCode::NO_CONTENT);
    let a = get(&app, id).await;
    assert_eq!(a["status"], "approval_denied");
    assert_eq!(a["approvalDecidedBy"], "admin");
    assert!(a.get("approvalRemark").is_none());
    assert_eq!(link_names(&a), ["distributionset", "self"]);
    for o in ["approve", "deny", "start", "resume"] {
        assert_eq!(op(&app, id, o).await, StatusCode::CONFLICT, "{o}");
    }
    auto_assign_all(&st).await.unwrap();
    assert_eq!(assigned_ds_id(&app, "dev-1").await, None);
}

#[tokio::test]
async fn future_start_waits_then_start_pause_resume() {
    let (app, st) = common::setup().await;
    let ds = complete_ds(&app, "1.0").await;
    common::create_target(&app, "dev-1").await;
    let future = raptor::util::now_ms() + 3_600_000;
    let a = create(
        &app,
        json!({"name": "a", "targetFilterQuery": "controllerId==dev-*",
               "distributionSetId": ds, "startAt": future}),
    )
    .await;
    let id = a["id"].as_i64().unwrap();
    assert_eq!(a["status"], "ready");
    assert_eq!(a["startAt"], future);
    assert_eq!(link_names(&a), ["distributionset", "self", "start"]);
    auto_assign_all(&st).await.unwrap();
    assert_eq!(get(&app, id).await["status"], "ready");
    assert_eq!(assigned_ds_id(&app, "dev-1").await, None);

    assert_eq!(op(&app, id, "resume").await, StatusCode::CONFLICT);
    assert_eq!(op(&app, id, "start").await, StatusCode::NO_CONTENT);
    auto_assign_all(&st).await.unwrap();
    assert_eq!(assigned_ds_id(&app, "dev-1").await, Some(ds));

    assert_eq!(op(&app, id, "pause").await, StatusCode::NO_CONTENT);
    assert_eq!(op(&app, id, "pause").await, StatusCode::CONFLICT);
    assert_eq!(get(&app, id).await["status"], "paused");
    // A device registering while paused gets nothing, poll or sweep.
    let (s, _) = call(&app, "GET", "/DEFAULT/controller/v1/dev-2", None).await;
    assert_eq!(s, StatusCode::OK);
    auto_assign_all(&st).await.unwrap();
    assert_eq!(assigned_ds_id(&app, "dev-2").await, None);

    assert_eq!(op(&app, id, "resume").await, StatusCode::NO_CONTENT);
    assert_eq!(get(&app, id).await["status"], "running");
    auto_assign_all(&st).await.unwrap();
    assert_eq!(assigned_ds_id(&app, "dev-2").await, Some(ds));
}

#[tokio::test]
async fn confirmation_required_false_skips_confirmation() {
    let (app, st) = common::setup_with(|c| c.ddi.confirmation_flow = true).await;
    let ds = complete_ds(&app, "1.0").await;
    common::create_target(&app, "a-1").await;
    common::create_target(&app, "b-1").await;
    let a = create(
        &app,
        json!({"name": "a", "targetFilterQuery": "controllerId==a-*", "distributionSetId": ds}),
    )
    .await;
    // Defaults to the confirmation flow setting, as hawkBit.
    assert_eq!(a["confirmationRequired"], true);
    create(
        &app,
        json!({"name": "b", "targetFilterQuery": "controllerId==b-*",
               "distributionSetId": ds, "confirmationRequired": false}),
    )
    .await;
    let mut statuses: Vec<String> = action::Entity::find()
        .all(&st.db)
        .await
        .unwrap()
        .into_iter()
        .map(|a| a.status)
        .collect();
    statuses.sort();
    assert_eq!(statuses, ["running", "wait_for_confirmation"]);
}

#[tokio::test]
async fn listings_by_distribution_set() {
    let (app, _) = common::setup().await;
    let ds1 = complete_ds(&app, "1.0").await;
    let ds2 = complete_ds(&app, "2.0").await;
    for (name, ds) in [("a", ds1), ("b", ds1), ("c", ds2)] {
        create(
            &app,
            json!({"name": name, "targetFilterQuery": "name==x", "distributionSetId": ds}),
        )
        .await;
    }
    // One filter-linked auto-assignment on ds1.
    let (_, f) = call(
        &app,
        "POST",
        "/rest/v1/targetfilters",
        Some(json!({"name": "flt", "query": "name==y"})),
    )
    .await;
    let fid = f["id"].as_i64().unwrap();
    let (s, _) = call(
        &app,
        "POST",
        &format!("/rest/v1/targetfilters/{fid}/autoAssignDS"),
        Some(json!({"id": ds1})),
    )
    .await;
    assert_eq!(s, StatusCode::OK);

    let (_, v) = call(
        &app,
        "GET",
        &format!("/rest/v1/distributionsets/{ds1}/autoAssignments"),
        None,
    )
    .await;
    assert_eq!(v["total"], 3);
    let (_, v) = call(
        &app,
        "GET",
        &format!("/rest/v1/distributionsets/{ds1}/autoAssignments?q=name==a"),
        None,
    )
    .await;
    assert_eq!(v["total"], 1);
    let (_, v) = call(
        &app,
        "GET",
        &format!("/rest/v1/distributionsets/{ds2}/autoAssignments"),
        None,
    )
    .await;
    assert_eq!(v["total"], 1);
    assert_eq!(v["content"][0]["name"], "c");

    let (_, v) = call(
        &app,
        "GET",
        &format!("/rest/v1/distributionsets/{ds1}/autoAssignTargetFilters"),
        None,
    )
    .await;
    assert_eq!(v["total"], 1);
    assert_eq!(v["content"][0]["id"], fid);
    assert_eq!(v["content"][0]["autoAssignDistributionSet"], ds1);
    let (_, v) = call(
        &app,
        "GET",
        &format!("/rest/v1/distributionsets/{ds2}/autoAssignTargetFilters"),
        None,
    )
    .await;
    assert_eq!(v["total"], 0);

    for path in ["autoAssignments", "autoAssignTargetFilters"] {
        let (s, _) = call(
            &app,
            "GET",
            &format!("/rest/v1/distributionsets/999/{path}"),
            None,
        )
        .await;
        assert_eq!(s, StatusCode::NOT_FOUND, "{path}");
    }
}

#[tokio::test]
async fn invalidating_a_set_deletes_its_auto_assignments() {
    let (app, _) = common::setup().await;
    let ds = complete_ds(&app, "1.0").await;
    let other = complete_ds(&app, "2.0").await;
    let id = create(
        &app,
        json!({"name": "a", "targetFilterQuery": "name==x", "distributionSetId": ds}),
    )
    .await["id"]
        .as_i64()
        .unwrap();
    create(
        &app,
        json!({"name": "b", "targetFilterQuery": "name==x", "distributionSetId": other}),
    )
    .await;
    let (s, _) = call(
        &app,
        "POST",
        &format!("/rest/v1/distributionsets/{ds}/invalidate"),
        Some(json!({"actionCancelationType": "none"})),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    let (s, _) = call(&app, "GET", &format!("/rest/v1/autoassignments/{id}"), None).await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    let (_, v) = call(&app, "GET", "/rest/v1/autoassignments", None).await;
    assert_eq!(v["total"], 1);
}

#[tokio::test]
async fn deleting_a_set_deletes_its_auto_assignments() {
    let (app, _) = common::setup().await;
    let ds = complete_ds(&app, "1.0").await;
    create(
        &app,
        json!({"name": "a", "targetFilterQuery": "name==nothing", "distributionSetId": ds}),
    )
    .await;
    let (s, _) = call(
        &app,
        "DELETE",
        &format!("/rest/v1/distributionsets/{ds}"),
        None,
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    let (_, v) = call(&app, "GET", "/rest/v1/autoassignments", None).await;
    assert_eq!(v["total"], 0);
}
