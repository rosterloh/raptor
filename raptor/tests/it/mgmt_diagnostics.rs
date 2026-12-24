//! Operator side of `[diagnostics]`: listing and downloading reports, and what
//! retention, target deletion and set deletion do to them and their blobs.

use crate::common::{
    self, blob_exists, body_json, create_module, create_target, fake_core, multipart_upload,
    post_crash, req, setup_diagnostics, status,
};

use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use raptor::domain::diagnostics::{Swept, run_sweep};
use raptor::entity::{crash_report, reboot_report};
use raptor::state::AppState;
use sea_orm::{ActiveModelTrait, ActiveValue::Set, EntityTrait, PaginatorTrait};
use serde_json::{Value, json};
use tower::ServiceExt;

const DAY_MS: i64 = 24 * 60 * 60 * 1000;

async fn get(app: &Router, uri: &str) -> (StatusCode, Value) {
    let resp = app.clone().oneshot(req("GET", uri, None)).await.unwrap();
    (resp.status(), body_json(resp).await)
}

async fn post_reboot(app: &Router, cid: &str, reason: &str) -> i64 {
    let body = json!({"reason": reason, "boot_id": "b1", "time": 5}).to_string();
    let r = Request::post(format!("/DEFAULT/diag/v1/{cid}/reboots"))
        .body(Body::from(body))
        .unwrap();
    let resp = app.clone().oneshot(r).await.unwrap();
    assert_eq!(resp.status(), StatusCode::CREATED);
    body_json(resp).await["id"].as_i64().unwrap()
}

/// Makes a crash look as if it arrived `days` ago.
async fn age_crash(st: &AppState, id: i64, days: i64) {
    crash_report::ActiveModel {
        id: Set(id),
        created_at: Set(raptor::util::now_ms() - days * DAY_MS),
        ..Default::default()
    }
    .update(&st.db)
    .await
    .unwrap();
}

async fn crash_ids(st: &AppState) -> Vec<i64> {
    let mut ids: Vec<i64> = crash_report::Entity::find()
        .all(&st.db)
        .await
        .unwrap()
        .into_iter()
        .map(|r| r.id)
        .collect();
    ids.sort();
    ids
}

/// Uploads `content` as a module artifact; returns its management path.
async fn artifact(app: &Router, content: &[u8]) -> String {
    let m = create_module(app, "fw").await;
    let uri = format!("/rest/v1/softwaremodules/{m}/artifacts");
    let resp = app
        .clone()
        .oneshot(multipart_upload(&uri, "fw.bin", content))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::CREATED);
    format!("{uri}/{}", body_json(resp).await["id"])
}

#[tokio::test]
async fn lists_one_targets_crashes_newest_first() {
    let (app, _) = setup_diagnostics(|_| {}).await;
    create_target(&app, "dev-1").await;
    create_target(&app, "dev-2").await;
    let a = post_crash(&app, "dev-1", "/usr/bin/app-a", &fake_core("a"), None).await;
    let b = post_crash(
        &app,
        "dev-1",
        "/usr/bin/app-b",
        &fake_core("b"),
        Some(b"log"),
    )
    .await;
    let c = post_crash(&app, "dev-1", "/sbin/init", &fake_core("c"), None).await;
    post_crash(&app, "dev-2", "/usr/bin/app-a", &fake_core("d"), None).await;

    let uri = "/rest/v1/targets/dev-1/crashes";
    let ids = |v: &Value| -> Vec<i64> {
        v["content"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["id"].as_i64().unwrap())
            .collect()
    };
    let (s, all) = get(&app, &format!("{uri}?limit=2")).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!((&all["total"], &all["size"]), (&json!(3), &json!(2)));
    assert_eq!(ids(&all), [c, b]);

    let row = &all["content"][1];
    let me = format!("http://localhost:8080{uri}/{b}");
    assert_eq!(row["program"], "/usr/bin/app-b");
    assert_eq!(row["attachmentType"], "coredump");
    assert_eq!(row["buildIds"], json!([]));
    assert_eq!(row["logSize"], 3);
    assert_eq!(
        row["_links"],
        json!({
            "attachment": {"href": format!("{me}/attachment")},
            "log": {"href": format!("{me}/log")}
        })
    );
    assert!(all["content"][0]["_links"].get("log").is_none());

    let (_, v) = get(&app, &format!("{uri}?q=program==/usr/bin/app*&sort=id:ASC")).await;
    assert_eq!(ids(&v), [a, b]);
    let (_, v) = get(&app, &format!("{uri}?q=attachmentType==stacktrace")).await;
    assert_eq!(v["total"], 0);
    for bad in ["q=nope==1", "sort=nope:ASC"] {
        let (s, _) = get(&app, &format!("{uri}?{bad}")).await;
        assert_eq!(s, StatusCode::BAD_REQUEST, "{bad}");
    }
    let (s, _) = get(&app, "/rest/v1/targets/ghost/crashes").await;
    assert_eq!(s, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn lists_reboots() {
    let (app, _) = setup_diagnostics(|_| {}).await;
    create_target(&app, "dev-1").await;
    post_reboot(&app, "dev-1", "power_on").await;
    let last = post_reboot(&app, "dev-1", "kernel_panic").await;
    let uri = "/rest/v1/targets/dev-1/reboots";
    let (s, v) = get(&app, uri).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(v["total"], 2);
    let mut newest = v["content"][0].clone();
    assert!(newest["createdAt"].as_i64().unwrap() > 0);
    newest["createdAt"] = json!(0);
    assert_eq!(
        newest,
        json!({"id": last, "reason": "kernel_panic", "bootId": "b1", "time": 5, "createdAt": 0})
    );
    let (_, v) = get(&app, &format!("{uri}?q=reason=in=(power_on,brown_out)")).await;
    assert_eq!(v["total"], 1);
    let (s, _) = get(&app, "/rest/v1/targets/ghost/reboots").await;
    assert_eq!(s, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn downloads_attachment_and_log() {
    let (app, _) = setup_diagnostics(|_| {}).await;
    create_target(&app, "dev-1").await;
    create_target(&app, "dev-2").await;
    let core = fake_core("download");
    let id = post_crash(&app, "dev-1", "app", &core, Some(b"last words")).await;
    let bare = post_crash(&app, "dev-1", "app", &core, None).await;

    for (path, mime, name, want) in [
        (
            "attachment",
            "application/gzip",
            format!("crash-{id}.core.gz"),
            core.as_slice(),
        ),
        (
            "log",
            "application/octet-stream",
            format!("crash-{id}.log"),
            b"last words",
        ),
    ] {
        let uri = format!("/rest/v1/targets/dev-1/crashes/{id}/{path}");
        let resp = app.clone().oneshot(req("GET", &uri, None)).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let h = resp.headers();
        assert_eq!(h[header::CONTENT_TYPE], mime);
        assert_eq!(h[header::CONTENT_LENGTH], want.len().to_string());
        assert_eq!(
            h[header::CONTENT_DISPOSITION],
            format!("attachment; filename=\"{name}\"")
        );
        let bytes = http_body_util::BodyExt::collect(resp.into_body())
            .await
            .unwrap()
            .to_bytes();
        assert_eq!(bytes, want);
    }
    for missing in [
        format!("dev-1/crashes/{bare}/log"),
        format!("dev-2/crashes/{id}/attachment"),
        "dev-1/crashes/999999/attachment".into(),
    ] {
        let (s, _) = get(&app, &format!("/rest/v1/targets/{missing}")).await;
        assert_eq!(s, StatusCode::NOT_FOUND, "{missing}");
    }
}

/// A core can hold the device's security token, which `read_only` may not see.
#[tokio::test]
async fn read_only_users_list_but_do_not_download() {
    let (app, st) = setup_diagnostics(|_| {}).await;
    common::insert_user(&st, "viewer", "read_only", "local").await;
    create_target(&app, "dev-1").await;
    let id = post_crash(&app, "dev-1", "app", &fake_core("ro"), Some(b"log")).await;
    for (path, want) in [
        ("crashes".into(), StatusCode::OK),
        ("reboots".into(), StatusCode::OK),
        (format!("crashes/{id}/attachment"), StatusCode::FORBIDDEN),
        (format!("crashes/{id}/log"), StatusCode::FORBIDDEN),
    ] {
        let uri = format!("/rest/v1/targets/dev-1/{path}");
        let r = common::req_as("viewer", "GET", &uri, None);
        assert_eq!(status(&app, r).await, want, "{path}");
    }
}

#[tokio::test]
async fn lists_are_served_while_diagnostics_is_off() {
    let (app, _) = common::setup().await;
    create_target(&app, "dev-1").await;
    for what in ["crashes", "reboots"] {
        let (s, v) = get(&app, &format!("/rest/v1/targets/dev-1/{what}")).await;
        assert_eq!((s, &v["total"]), (StatusCode::OK, &json!(0)), "{what}");
    }
}

#[tokio::test]
async fn sweep_expires_old_reports_and_their_blobs() {
    let (app, st) = setup_diagnostics(|_| {}).await;
    create_target(&app, "dev-1").await;
    let (old_core, shared_log) = (fake_core("old"), b"same log");
    let old = post_crash(&app, "dev-1", "app", &old_core, Some(shared_log)).await;
    let new_core = fake_core("new");
    let new = post_crash(&app, "dev-1", "app", &new_core, Some(shared_log)).await;
    age_crash(&st, old, 31).await;
    age_crash(&st, new, 29).await;
    let old_reboot = post_reboot(&app, "dev-1", "power_on").await;
    post_reboot(&app, "dev-1", "power_on").await;
    reboot_report::ActiveModel {
        id: Set(old_reboot),
        created_at: Set(raptor::util::now_ms() - 31 * DAY_MS),
        ..Default::default()
    }
    .update(&st.db)
    .await
    .unwrap();

    let swept = run_sweep(&st).await.unwrap();
    let want = Swept {
        crashes: 1,
        reboots: 1,
        blobs: 1,
    };
    assert_eq!(swept, want);
    assert_eq!(crash_ids(&st).await, [new]);
    assert!(!blob_exists(&st, &old_core).await);
    assert!(blob_exists(&st, &new_core).await);
    assert!(
        blob_exists(&st, shared_log).await,
        "the kept report uses it"
    );
    assert_eq!(run_sweep(&st).await.unwrap(), Swept::default());
}

#[tokio::test]
async fn sweep_drops_the_oldest_crashes_over_the_byte_cap() {
    let sized = |seed: &str| {
        let mut c = fake_core(seed);
        c.resize(100, b'.');
        c
    };
    // Room for two reports of 100 + 10 bytes, not three.
    let (app, st) = setup_diagnostics(|d| {
        d.max_total_bytes = 329;
        d.retention_days = 0;
    })
    .await;
    create_target(&app, "dev-1").await;
    create_target(&app, "dev-2").await;
    let log = |i: usize| format!("log-{i:06}");
    let mut ids = Vec::new();
    for (i, cid) in ["dev-1", "dev-2", "dev-1", "dev-1"].iter().enumerate() {
        let core = sized(&i.to_string());
        ids.push(post_crash(&app, cid, "app", &core, Some(log(i).as_bytes())).await);
    }
    // The cap spans targets and goes by age, not by id.
    for (i, days) in [400, 300, 500, 1].into_iter().enumerate() {
        age_crash(&st, ids[i], days).await;
    }
    let swept = run_sweep(&st).await.unwrap();
    assert_eq!((swept.crashes, swept.blobs), (2, 4));
    assert_eq!(crash_ids(&st).await, [ids[1], ids[3]]);
    assert!(!blob_exists(&st, &sized("0")).await);
    assert!(!blob_exists(&st, log(2).as_bytes()).await);
    assert!(blob_exists(&st, &sized("1")).await);
    assert_eq!(run_sweep(&st).await.unwrap(), Swept::default());
}

#[tokio::test]
async fn zero_keeps_everything() {
    let (app, st) = setup_diagnostics(|d| {
        d.retention_days = 0;
        d.max_total_bytes = 0;
    })
    .await;
    create_target(&app, "dev-1").await;
    let id = post_crash(&app, "dev-1", "app", &fake_core("keep"), None).await;
    age_crash(&st, id, 5000).await;
    assert_eq!(run_sweep(&st).await.unwrap(), Swept::default());
}

/// Crash blobs and artifacts share one content-addressed store, so neither
/// side may delete bytes the other still references.
#[tokio::test]
async fn blobs_shared_with_an_artifact_survive_either_side() {
    let (app, st) = setup_diagnostics(|_| {}).await;
    create_target(&app, "dev-1").await;
    let bytes = fake_core("both");
    let fw = artifact(&app, &bytes).await;
    let id = post_crash(&app, "dev-1", "app", &bytes, None).await;
    age_crash(&st, id, 31).await;
    let swept = run_sweep(&st).await.unwrap();
    assert_eq!((swept.crashes, swept.blobs), (1, 0));
    assert!(blob_exists(&st, &bytes).await, "the artifact uses it");

    post_crash(&app, "dev-1", "app", &fake_core("x"), Some(&bytes)).await;
    assert_eq!(status(&app, req("DELETE", &fw, None)).await, StatusCode::OK);
    assert!(blob_exists(&st, &bytes).await, "the crash log uses it");
}

#[tokio::test]
async fn deleting_a_target_deletes_its_reports() {
    let (app, st) = setup_diagnostics(|_| {}).await;
    create_target(&app, "dev-1").await;
    create_target(&app, "dev-2").await;
    let core = fake_core("mine");
    post_crash(&app, "dev-1", "app", &core, Some(b"my log")).await;
    post_reboot(&app, "dev-1", "power_on").await;
    let other = fake_core("other");
    let kept = post_crash(&app, "dev-2", "app", &other, None).await;

    let del = req("DELETE", "/rest/v1/targets/dev-1", None);
    assert_eq!(status(&app, del).await, StatusCode::OK);
    assert_eq!(crash_ids(&st).await, [kept]);
    assert_eq!(
        reboot_report::Entity::find().count(&st.db).await.unwrap(),
        0
    );
    assert!(!blob_exists(&st, &core).await);
    assert!(!blob_exists(&st, b"my log").await);
    assert!(blob_exists(&st, &other).await);
}

#[tokio::test]
async fn deleting_a_set_keeps_its_crash_reports() {
    use raptor::entity::target;
    let (app, st) = setup_diagnostics(|_| {}).await;
    create_target(&app, "dev-1").await;
    let m = create_module(&app, "fw").await;
    let sets = json!([{"name": "s", "version": "1", "type": "os", "modules": [{"id": m}]}]);
    let resp = app
        .clone()
        .oneshot(req("POST", "/rest/v1/distributionsets", Some(sets)))
        .await
        .unwrap();
    let ds = body_json(resp).await[0]["id"].as_i64().unwrap();
    let t = target::Entity::find().one(&st.db).await.unwrap().unwrap();
    let mut t: target::ActiveModel = t.into();
    t.installed_ds_id = Set(Some(ds));
    t.update(&st.db).await.unwrap();
    post_crash(&app, "dev-1", "app", &fake_core("ds"), None).await;

    let uri = "/rest/v1/targets/dev-1/crashes";
    let (_, v) = get(&app, &format!("{uri}?q=distributionSetId=={ds}")).await;
    let row = &v["content"][0];
    assert_eq!(row["distributionSetId"], ds);
    assert_eq!(
        row["_links"]["distributionset"]["href"],
        format!("http://localhost:8080/rest/v1/distributionsets/{ds}")
    );

    let del = req("DELETE", &format!("/rest/v1/distributionsets/{ds}"), None);
    assert!(status(&app, del).await.is_success());
    let (_, v) = get(&app, uri).await;
    assert_eq!(v["total"], 1);
    assert!(v["content"][0].get("distributionSetId").is_none());
}
