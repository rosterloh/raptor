//! FIQL sub-entity fields (#213, hawkBit 1.2.0): `tag.id`/`tag.name`, the
//! referenced set's `id`/`name`/`version`/`type` on targets, actions, rollouts
//! and target filters, and the backward-compatible defaults (`tag` is the
//! name, `type` is the key, `distributionSet.type` is `distributionSet.type.key`).

use crate::common;

use axum::http::StatusCode;
use raptor::entity::target;
use sea_orm::{ActiveModelTrait, ActiveValue::Set, ColumnTrait, EntityTrait, QueryFilter};
use serde_json::json;
use tower::ServiceExt;

async fn post(app: &axum::Router, uri: &str, body: serde_json::Value) -> serde_json::Value {
    let resp = app
        .clone()
        .oneshot(common::req("POST", uri, Some(body)))
        .await
        .unwrap();
    assert!(resp.status().is_success(), "POST {uri}: {}", resp.status());
    common::body_json(resp).await
}

async fn get_status(app: &axum::Router, uri: &str) -> StatusCode {
    common::status(app, common::req("GET", uri, None)).await
}

/// `q` URL-encoded; FIQL's `=`, `;`, `(` would otherwise split the query string.
fn list_uri(path: &str, q: &str) -> String {
    let enc: String = q
        .bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'*' => {
                (b as char).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect();
    format!("{path}?q={enc}")
}

/// The `key` field of each row matching `q` on `path`, in id order.
async fn matches(app: &axum::Router, path: &str, q: &str, key: &str) -> Vec<String> {
    let uri = list_uri(path, q);
    let resp = app
        .clone()
        .oneshot(common::req("GET", &uri, None))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK, "GET {uri}");
    let body = common::body_json(resp).await;
    let mut out: Vec<String> = body["content"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| match &r[key] {
            serde_json::Value::String(s) => s.clone(),
            v => v.to_string(),
        })
        .collect();
    out.sort();
    out
}

async fn targets(app: &axum::Router, q: &str) -> Vec<String> {
    matches(app, "/rest/v1/targets", q, "controllerId").await
}

struct Fixture {
    /// DS type `fw` (name `Firmware`), so key and name differ.
    fw_type: i64,
    /// `fwds` 1.0, type `fw`, assigned to dev-1.
    fw_ds: i64,
    /// `osds` 2.0, type `os`, assigned to and installed on dev-2, tagged `lts`.
    os_ds: i64,
    /// Target tag on dev-1.
    beta: i64,
    /// DS tag on `osds`.
    lts: i64,
}

/// dev-1 (tagged `beta`, assigned `fwds`), dev-2 (assigned and installed
/// `osds`), dev-3 (nothing).
async fn fixture(app: &axum::Router, st: &raptor::state::AppState) -> Fixture {
    let fw_type = post(
        app,
        "/rest/v1/distributionsettypes",
        json!([{"key": "fw", "name": "Firmware"}]),
    )
    .await[0]["id"]
        .as_i64()
        .unwrap();
    // No mandatory module types, so complete without modules.
    let fw_ds = post(
        app,
        "/rest/v1/distributionsets",
        json!([{"name": "fwds", "version": "1.0", "type": "fw"}]),
    )
    .await[0]["id"]
        .as_i64()
        .unwrap();
    let sm = common::create_module(app, "rootfs").await;
    let os_ds = post(
        app,
        "/rest/v1/distributionsets",
        json!([{"name": "osds", "version": "2.0", "type": "os", "modules": [{"id": sm}]}]),
    )
    .await[0]["id"]
        .as_i64()
        .unwrap();
    for cid in ["dev-1", "dev-2", "dev-3"] {
        common::create_target(app, cid).await;
    }
    common::assign(app, "dev-1", fw_ds).await;
    common::assign(app, "dev-2", os_ds).await;
    // Installing needs the DDI round trip; tested elsewhere, so set it directly.
    let dev2 = target::Entity::find()
        .filter(target::Column::ControllerId.eq("dev-2"))
        .one(&st.db)
        .await
        .unwrap()
        .unwrap();
    let mut am: target::ActiveModel = dev2.into();
    am.installed_ds_id = Set(Some(os_ds));
    am.update(&st.db).await.unwrap();

    let beta = post(app, "/rest/v1/targettags", json!([{"name": "beta"}])).await[0]["id"]
        .as_i64()
        .unwrap();
    post(
        app,
        &format!("/rest/v1/targettags/{beta}/assigned"),
        json!(["dev-1"]),
    )
    .await;
    let lts = post(
        app,
        "/rest/v1/distributionsettags",
        json!([{"name": "lts"}]),
    )
    .await[0]["id"]
        .as_i64()
        .unwrap();
    post(
        app,
        &format!("/rest/v1/distributionsettags/{lts}/assigned"),
        json!([os_ds]),
    )
    .await;
    Fixture {
        fw_type,
        fw_ds,
        os_ds,
        beta,
        lts,
    }
}

#[tokio::test]
async fn target_tag_by_id_and_name() {
    let (app, st) = common::setup().await;
    let f = fixture(&app, &st).await;
    let beta = f.beta;

    assert_eq!(targets(&app, &format!("tag.id=={beta}")).await, ["dev-1"]);
    assert_eq!(targets(&app, "tag.name==beta").await, ["dev-1"]);
    // Default sub-attribute stays the name.
    assert_eq!(targets(&app, "tag==beta").await, ["dev-1"]);
    assert_eq!(
        targets(&app, &format!("tag==\"{beta}\"")).await,
        Vec::<String>::new()
    );
    // Field names match case-insensitively, as in hawkBit.
    assert_eq!(
        targets(&app, &format!("TAG.ID!={beta}")).await,
        ["dev-2", "dev-3"]
    );
    assert_eq!(
        targets(&app, &format!("tag.id=out=({beta})")).await,
        ["dev-2", "dev-3"]
    );

    for bad in ["tag.id==beta", "tag.colour==red", "tag.id=gt=1"] {
        assert_eq!(
            get_status(&app, &list_uri("/rest/v1/targets", bad)).await,
            StatusCode::BAD_REQUEST,
            "{bad}"
        );
    }
}

#[tokio::test]
async fn target_assigned_and_installed_ds() {
    let (app, st) = common::setup().await;
    let f = fixture(&app, &st).await;
    let (fw, os, fw_type) = (f.fw_ds, f.os_ds, f.fw_type);

    assert_eq!(
        targets(&app, &format!("assignedDS.id=={fw}")).await,
        ["dev-1"]
    );
    assert_eq!(targets(&app, "assignedDS.name==osds").await, ["dev-2"]);
    assert_eq!(targets(&app, "assignedDS.version=lt=2").await, ["dev-1"]);
    assert_eq!(targets(&app, "assignedds.name==os*").await, ["dev-2"]);

    // `type` defaults to the type's key, also nested under the set.
    assert_eq!(targets(&app, "assignedDS.type==fw").await, ["dev-1"]);
    assert_eq!(targets(&app, "assignedDS.type.key==fw").await, ["dev-1"]);
    assert_eq!(
        targets(&app, "assignedDS.type==Firmware").await,
        Vec::<String>::new()
    );
    assert_eq!(
        targets(&app, "assignedDS.type.name==Firmware").await,
        ["dev-1"]
    );
    assert_eq!(
        targets(&app, &format!("assignedDS.type.id=={fw_type}")).await,
        ["dev-1"]
    );
    // Negation also matches a target with no set, like hawkBit's left join.
    assert_eq!(
        targets(&app, "assignedDS.type!=fw").await,
        ["dev-2", "dev-3"]
    );
    assert_eq!(
        targets(&app, &format!("assignedDS.id=out=({fw},{os})")).await,
        ["dev-3"]
    );

    assert_eq!(
        targets(&app, &format!("installedDS.id=={os}")).await,
        ["dev-2"]
    );
    assert_eq!(targets(&app, "installedDS.type==os").await, ["dev-2"]);
    assert_eq!(
        targets(&app, "installedDS.type==os;assignedDS.name==osds").await,
        ["dev-2"]
    );

    // A sub-entity needs a sub-attribute; unknown ones are rejected.
    for bad in [
        "assignedDS==fwds",
        "assignedDS.bogus==1",
        "installedDS.type.bogus==x",
    ] {
        assert_eq!(
            get_status(&app, &list_uri("/rest/v1/targets", bad)).await,
            StatusCode::BAD_REQUEST,
            "{bad}"
        );
    }

    // Saved target filters share the target query compiler.
    post(
        &app,
        "/rest/v1/targetfilters",
        json!({"name": "fw-boxes", "query": "assignedDS.type==fw;tag.id==1"}),
    )
    .await;
}

#[tokio::test]
async fn distribution_set_tag_and_type() {
    let (app, st) = common::setup().await;
    let f = fixture(&app, &st).await;
    let ds = |q: String| {
        let app = app.clone();
        async move { matches(&app, "/rest/v1/distributionsets", &q, "name").await }
    };

    assert_eq!(ds(format!("tag.id=={}", f.lts)).await, ["osds"]);
    assert_eq!(ds("tag.name==lts".into()).await, ["osds"]);
    assert_eq!(ds("tag==lts".into()).await, ["osds"]);
    assert_eq!(ds("type==fw".into()).await, ["fwds"]);
    assert_eq!(ds("type.key==os".into()).await, ["osds"]);
    assert_eq!(ds("type.name==Firmware".into()).await, ["fwds"]);
    assert_eq!(ds(format!("type.id=={}", f.fw_type)).await, ["fwds"]);
    assert_eq!(ds("type!=fw".into()).await, ["osds"]);
}

#[tokio::test]
async fn actions_by_distribution_set() {
    let (app, st) = common::setup().await;
    let f = fixture(&app, &st).await;
    let actions = |path: &'static str, q: String| {
        let app = app.clone();
        async move { matches(&app, path, &q, "id").await.len() }
    };
    let all = "/rest/v1/actions";

    assert_eq!(
        actions(all, format!("distributionSet.id=={}", f.fw_ds)).await,
        1
    );
    assert_eq!(actions(all, "distributionSet.name==osds".into()).await, 1);
    assert_eq!(actions(all, "distributionSet.version==1.0".into()).await, 1);
    assert_eq!(actions(all, "distributionSet.type==os".into()).await, 1);
    assert_eq!(actions(all, "distributionSet.type.key==os".into()).await, 1);
    assert_eq!(
        actions(all, "distributionSet.type.name==Firmware".into()).await,
        1
    );
    assert_eq!(actions(all, "distributionSet.type==nope".into()).await, 0);
    assert_eq!(actions(all, "distributionSet.type!=nope".into()).await, 2);
    assert_eq!(
        actions(
            "/rest/v1/targets/dev-1/actions",
            "distributionSet.type==os".into()
        )
        .await,
        0
    );
    assert_eq!(
        get_status(&app, &list_uri(all, "distributionSet==osds")).await,
        StatusCode::BAD_REQUEST
    );
}

#[tokio::test]
async fn rollouts_by_distribution_set() {
    let (app, st) = common::setup().await;
    let f = fixture(&app, &st).await;
    post(
        &app,
        "/rest/v1/rollouts",
        json!({
            "name": "r1",
            "distributionSetId": f.os_ds,
            "targetFilterQuery": "controllerId==dev-3",
            "amountGroups": 1,
            "successCondition": {"condition": "THRESHOLD", "expression": "100"},
        }),
    )
    .await;
    let rollouts = |q: String| {
        let app = app.clone();
        async move { matches(&app, "/rest/v1/rollouts", &q, "name").await }
    };

    assert_eq!(
        rollouts(format!("distributionSet.id=={}", f.os_ds)).await,
        ["r1"]
    );
    assert_eq!(rollouts("distributionSet.type==os".into()).await, ["r1"]);
    assert_eq!(
        rollouts("distributionSet.type.key==os".into()).await,
        ["r1"]
    );
    assert_eq!(
        rollouts("distributionSet.type!=os".into()).await,
        Vec::<String>::new()
    );
    assert_eq!(
        rollouts(format!("distributionSet.type.id=={}", f.fw_type)).await,
        Vec::<String>::new()
    );
}

#[tokio::test]
async fn target_filters_by_auto_assign_ds() {
    let (app, st) = common::setup().await;
    let f = fixture(&app, &st).await;
    // Queries match no target, so setting the auto-assign set assigns nothing.
    let with = post(
        &app,
        "/rest/v1/targetfilters",
        json!({"name": "with", "query": "controllerId==none"}),
    )
    .await["id"]
        .as_i64()
        .unwrap();
    post(
        &app,
        "/rest/v1/targetfilters",
        json!({"name": "without", "query": "controllerId==none"}),
    )
    .await;
    post(
        &app,
        &format!("/rest/v1/targetfilters/{with}/autoAssignDS"),
        json!({"id": f.fw_ds}),
    )
    .await;
    let filters = |q: String| {
        let app = app.clone();
        async move { matches(&app, "/rest/v1/targetfilters", &q, "name").await }
    };

    assert_eq!(
        filters(format!("autoAssignDistributionSet.id=={}", f.fw_ds)).await,
        ["with"]
    );
    assert_eq!(
        filters("autoAssignDistributionSet.name==fwds".into()).await,
        ["with"]
    );
    assert_eq!(
        filters("autoAssignDistributionSet.version==2.0".into()).await,
        Vec::<String>::new()
    );
    assert_eq!(
        filters("autoAssignDistributionSet.name!=fwds".into()).await,
        ["without"]
    );
    // hawkBit offers no type sub-attribute here.
    assert_eq!(
        get_status(
            &app,
            &list_uri(
                "/rest/v1/targetfilters",
                "autoAssignDistributionSet.type==fw"
            )
        )
        .await,
        StatusCode::BAD_REQUEST
    );
}
