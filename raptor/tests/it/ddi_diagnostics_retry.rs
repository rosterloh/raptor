//! Diagnostics reports a device may safely send again (#266): repeats, which
//! set a report counts against, and telling "later" from "never" on a `429`.

use crate::common::{
    self, app_on, assign, blob_exists, body_json, create_module, create_target, fake_core,
    fresh_db, multipart_parts, multipart_upload, post_crash, req, set_installed, setup_diagnostics,
    status, stop_clock,
};
use axum::Router;
use axum::body::Body;
use axum::http::{Request, Response, StatusCode, header};
use migration::{Migrator, MigratorTrait};
use raptor::entity::{crash_report, reboot_report, target_uptime};
use raptor::state::AppState;
use sea_orm::sea_query::{Expr, ExprTrait};
use sea_orm::{ColumnTrait, EntityTrait, PaginatorTrait, QueryFilter};
use serde_json::{Value, json};
use tower::ServiceExt;

const ID: &str = "0b6cf8a4-5d1e-4c57-9f3e-2f6d1c0a7b11";
const OTHER_ID: &str = "0b6cf8a4-5d1e-4c57-9f3e-2f6d1c0a7b12";
const MIN_MS: i64 = 60_000;

/// `base` with the keys of `extra` added.
fn with(mut base: Value, extra: &Value) -> Value {
    for (k, v) in extra.as_object().unwrap() {
        base[k] = v.clone();
    }
    base
}

fn manifest(extra: Value) -> String {
    with(
        json!({"boot_id": "b1", "time": 5, "program": "app"}),
        &extra,
    )
    .to_string()
}

async fn crash_parts(app: &Router, cid: &str, parts: &[(&str, &[u8])]) -> Response<Body> {
    let uri = format!("/DEFAULT/diag/v1/{cid}/crashes");
    let request = multipart_parts(&uri, None, parts);
    app.clone().oneshot(request).await.unwrap()
}

/// Posts a crash with the manifest first.
async fn crash(app: &Router, cid: &str, extra: Value, core: &[u8]) -> Response<Body> {
    let m = manifest(extra);
    crash_parts(app, cid, &[("manifest", m.as_bytes()), ("coredump", core)]).await
}

async fn reboot(app: &Router, cid: &str, extra: Value) -> Response<Body> {
    let body = with(
        json!({"reason": "kernel_panic", "boot_id": "b1", "time": 5}),
        &extra,
    );
    let request = Request::post(format!("/DEFAULT/diag/v1/{cid}/reboots"))
        .body(Body::from(body.to_string()))
        .unwrap();
    app.clone().oneshot(request).await.unwrap()
}

/// The id in a `201`.
async fn created(resp: Response<Body>) -> i64 {
    let (s, v) = (resp.status(), body_json(resp).await);
    assert_eq!(s, StatusCode::CREATED, "{v}");
    v["id"].as_i64().unwrap()
}

/// The `Retry-After` seconds of a `429`.
fn retry_after(resp: &Response<Body>) -> Option<i64> {
    assert_eq!(resp.status(), StatusCode::TOO_MANY_REQUESTS);
    let v = resp.headers().get(header::RETRY_AFTER)?;
    Some(v.to_str().unwrap().parse().unwrap())
}

async fn get(app: &Router, uri: &str) -> Value {
    let resp = app.clone().oneshot(req("GET", uri, None)).await.unwrap();
    assert_eq!(resp.status(), StatusCode::OK, "{uri}");
    body_json(resp).await
}

async fn health(app: &Router, ds: i64) -> Value {
    get(app, &format!("/rest/v1/distributionsets/{ds}/health")).await
}

async fn crashes(st: &AppState) -> u64 {
    crash_report::Entity::find().count(&st.db).await.unwrap()
}

async fn reboots(st: &AppState) -> u64 {
    reboot_report::Entity::find().count(&st.db).await.unwrap()
}

async fn ds(app: &Router, name: &str, version: &str) -> i64 {
    let m = create_module(app, name).await;
    let body = json!([{"name": name, "version": version, "type": "os", "modules": [{"id": m}]}]);
    let r = req("POST", "/rest/v1/distributionsets", Some(body));
    body_json(app.clone().oneshot(r).await.unwrap()).await[0]["id"]
        .as_i64()
        .unwrap()
}

/// `dev-1` with version 1.0 installed and 2.0 assigned but not reported back.
async fn mid_update(app: &Router, st: &AppState) -> (i64, i64) {
    create_target(app, "dev-1").await;
    let (old, new) = (ds(app, "old", "1.0").await, ds(app, "new", "2.0").await);
    set_installed(st, "dev-1", old).await;
    assign(app, "dev-1", new).await;
    (old, new)
}

/// Like `setup_diagnostics`, but with a database that runs queries in
/// parallel: the in-memory SQLite one has a single connection.
async fn setup_parallel() -> (Router, AppState) {
    let db = if std::env::var("TEST_DATABASE_URL").is_ok_and(|u| u.starts_with("postgres")) {
        fresh_db().await
    } else {
        let dir = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
        let url = format!("sqlite://{}/t.db?mode=rwc", dir.path().display());
        std::mem::forget(dir); // under target/, as in `app_on`
        sea_orm::Database::connect(url).await.unwrap()
    };
    Migrator::up(&db, None).await.unwrap();
    app_on(db, |c| {
        c.diagnostics.enabled = true;
        c.diagnostics.max_crashes_per_hour = 1;
    })
}

#[tokio::test]
async fn a_repeated_crash_is_stored_and_counted_once() {
    // The first report takes the only place, so a repeat must not need one.
    let (app, st) = setup_diagnostics(|d| d.max_crashes_per_hour = 1).await;
    create_target(&app, "dev-1").await;
    let set = ds(&app, "a", "1.0").await;
    set_installed(&st, "dev-1", set).await;
    let core = fake_core("first");
    let id = created(crash(&app, "dev-1", json!({"report_id": ID}), &core).await).await;

    let same = json!({"report_id": ID});
    assert_eq!(created(crash(&app, "dev-1", same, &core).await).await, id);
    let upper = json!({"report_id": ID.to_uppercase()});
    assert_eq!(created(crash(&app, "dev-1", upper, &core).await).await, id);
    let changed = fake_core("not the first");
    let other = json!({"report_id": ID, "program": "else"});
    let again = crash(&app, "dev-1", other, &changed).await;
    assert_eq!(created(again).await, id);

    assert_eq!(crashes(&st).await, 1);
    assert_eq!(health(&app, set).await["crashCount"], 1);
    let groups = get(&app, "/rest/v1/crashgroups").await;
    assert_eq!(
        (&groups["total"], &groups["content"][0]["count"]),
        (&json!(1), &json!(1))
    );
    assert!(blob_exists(&st, &core).await, "the first report's core");
    assert!(!blob_exists(&st, &changed).await, "the repeat's core");
}

/// raptor learns that it is a repeat only after storing the attachment.
#[tokio::test]
async fn a_repeat_with_the_manifest_last_cleans_up_only_its_own_blobs() {
    let (app, st) = setup_diagnostics(|_| {}).await;
    create_target(&app, "dev-1").await;
    let m = manifest(json!({"report_id": ID}));
    let m = m.as_bytes();
    let (core, log): (_, &[u8]) = (fake_core("late"), b"late log");
    let parts = [("log", log), ("coredump", &core), ("manifest", m)];
    let id = created(crash_parts(&app, "dev-1", &parts).await).await;
    assert_eq!(created(crash_parts(&app, "dev-1", &parts).await).await, id);
    assert!(blob_exists(&st, &core).await && blob_exists(&st, log).await);

    // Another log, but the core the first report uses.
    let other: &[u8] = b"other log";
    let parts = [("log", other), ("coredump", &core), ("manifest", m)];
    assert_eq!(created(crash_parts(&app, "dev-1", &parts).await).await, id);
    assert!(blob_exists(&st, &core).await && blob_exists(&st, log).await);
    assert!(!blob_exists(&st, other).await);
    assert_eq!(crashes(&st).await, 1);
}

#[tokio::test]
async fn a_repeat_with_a_core_and_a_stacktrace_counts_once() {
    let (app, st) = setup_diagnostics(|_| {}).await;
    create_target(&app, "dev-1").await;
    let set = ds(&app, "a", "1.0").await;
    set_installed(&st, "dev-1", set).await;
    let m = manifest(json!({"report_id": ID}));
    let (core, trace): (_, &[u8]) = (fake_core("both"), br#"{"both": 1}"#);
    let [m, c, s] = [
        ("manifest", m.as_bytes()),
        ("coredump", &core[..]),
        ("stacktrace", trace),
    ];
    let id = created(crash_parts(&app, "dev-1", &[m, c, s]).await).await;
    for parts in [[m, s, c], [c, s, m], [s, m, c]] {
        assert_eq!(created(crash_parts(&app, "dev-1", &parts).await).await, id);
    }
    // Another stacktrace under the same id goes, and takes nothing with it.
    let other: &[u8] = br#"{"other": 1}"#;
    let parts = [c, ("stacktrace", other), m];
    assert_eq!(created(crash_parts(&app, "dev-1", &parts).await).await, id);

    assert!(!blob_exists(&st, other).await);
    assert!(blob_exists(&st, &core).await && blob_exists(&st, trace).await);
    assert_eq!(crashes(&st).await, 1);
    assert_eq!(health(&app, set).await["crashCount"], 1);
    let groups = get(&app, "/rest/v1/crashgroups").await;
    assert_eq!(groups["content"][0]["count"], 1);
}

#[tokio::test]
async fn a_repeated_reboot_is_stored_and_counted_once() {
    let (app, st) = setup_diagnostics(|_| {}).await;
    create_target(&app, "dev-1").await;
    create_target(&app, "dev-2").await;
    let set = ds(&app, "a", "1.0").await;
    set_installed(&st, "dev-1", set).await;
    let id = created(reboot(&app, "dev-1", json!({"report_id": ID})).await).await;
    for body in [
        json!({"report_id": ID}),
        json!({"report_id": ID, "reason": "power_on"}),
    ] {
        assert_eq!(created(reboot(&app, "dev-1", body).await).await, id);
    }
    assert_eq!(reboots(&st).await, 1);
    assert_eq!(health(&app, set).await["abnormalReboots"], 1);

    // The id only means something for one target and one kind of report.
    let other = created(reboot(&app, "dev-2", json!({"report_id": ID})).await).await;
    assert_ne!(other, id);
    created(reboot(&app, "dev-1", json!({"report_id": OTHER_ID})).await).await;
    created(crash(&app, "dev-1", json!({"report_id": ID}), &fake_core("x")).await).await;
    assert_eq!((reboots(&st).await, crashes(&st).await), (3, 1));
}

#[tokio::test]
async fn reports_without_an_id_are_never_repeats() {
    let (app, st) = setup_diagnostics(|_| {}).await;
    create_target(&app, "dev-1").await;
    let core = fake_core("same");
    for extra in [json!({}), json!({}), json!({"report_id": null})] {
        created(crash(&app, "dev-1", extra.clone(), &core).await).await;
        created(reboot(&app, "dev-1", extra).await).await;
    }
    assert_eq!((crashes(&st).await, reboots(&st).await), (3, 3));
}

#[tokio::test]
async fn a_bad_report_id_or_version_is_400() {
    let (app, st) = setup_diagnostics(|_| {}).await;
    create_target(&app, "dev-1").await;
    let core = fake_core("bad");
    for bad in [
        json!({"report_id": ""}),
        json!({"report_id": "17"}),
        json!({"report_id": ID.replace('-', "")}),
        json!({"report_id": ID.replace('0', "g")}),
        json!({"report_id": format!("{ID}0")}),
        json!({"report_id": 17}),
        json!({"software_version": " "}),
    ] {
        let r = crash(&app, "dev-1", bad.clone(), &core).await;
        assert_eq!(r.status(), StatusCode::BAD_REQUEST, "crash {bad}");
        let r = reboot(&app, "dev-1", bad.clone()).await;
        assert_eq!(r.status(), StatusCode::BAD_REQUEST, "reboot {bad}");
    }
    assert_eq!((crashes(&st).await, reboots(&st).await), (0, 0));
    assert!(!blob_exists(&st, &core).await);
}

/// Copies of one report racing each other, with room for one in the hour.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn parallel_repeats_agree_on_one_report() {
    let (app, st) = setup_parallel().await;
    for round in 0..12 {
        let cid = format!("dev-{round}");
        create_target(&app, &cid).await;
        let set = ds(&app, &cid, "1.0").await;
        set_installed(&st, &cid, set).await;
        // Odd rounds send different blobs in every copy.
        let core = |i: usize| fake_core(&format!("{round}/{}", if round % 2 == 1 { i } else { 0 }));
        let log = |i: usize| [b"log of ", &core(i)[..]].concat();
        let trace = |i: usize| [b"{ of ", &core(i)[..]].concat();

        let sent = (0..6).map(|i| {
            let (app, cid) = (app.clone(), cid.clone());
            let (core, trace, log) = (core(i), trace(i), log(i));
            tokio::spawn(async move {
                let m = manifest(json!({"report_id": ID}));
                let mut parts = vec![
                    ("coredump", &core[..]),
                    ("stacktrace", &trace[..]),
                    ("log", &log[..]),
                ];
                // At the limit only a manifest that comes first identifies a
                // repeat; these start together, so none is there yet.
                parts.insert(0, ("manifest", m.as_bytes()));
                let c = created(crash_parts(&app, &cid, &parts).await).await;
                let r = created(reboot(&app, &cid, json!({"report_id": ID})).await).await;
                (c, r)
            })
        });
        let ids: Vec<(i64, i64)> = futures::future::join_all(sent)
            .await
            .into_iter()
            .map(Result::unwrap)
            .collect();
        assert!(ids.iter().all(|i| *i == ids[0]), "{ids:?}");

        let rows = crash_report::Entity::find().all(&st.db).await.unwrap();
        assert_eq!(rows.len(), round + 1);
        assert_eq!(reboots(&st).await, round as u64 + 1);
        let row = rows.iter().find(|r| r.id == ids[0].0).unwrap();
        for i in 0..6 {
            for (blob, used) in [
                (core(i), &row.attachment_sha256),
                (trace(i), row.stacktrace_sha256.as_ref().unwrap()),
                (log(i), row.log_sha256.as_ref().unwrap()),
            ] {
                use sha2::Digest;
                let mine = hex::encode(sha2::Sha256::digest(&blob)) == *used;
                assert_eq!(
                    blob_exists(&st, &blob).await,
                    mine,
                    "round {round}, copy {i}"
                );
            }
        }
        let h = health(&app, set).await;
        assert_eq!(
            (&h["crashCount"], &h["abnormalReboots"]),
            (&json!(1), &json!(1))
        );
    }
}

#[tokio::test]
async fn only_the_hourly_limit_says_when_to_retry() {
    let (app, st) = setup_diagnostics(|d| {
        d.max_crashes_per_hour = 2;
        d.max_attachment_size = 1000;
    })
    .await;
    create_target(&app, "dev-1").await;
    let mut big = fake_core("big");
    big.resize(1001, b'x');
    let r = crash(&app, "dev-1", json!({}), &big).await;
    assert_eq!(retry_after(&r), None, "too large now is too large later");
    let log = vec![b'l'; 1024 * 1024 + 1];
    let (m, core) = (manifest(json!({})), fake_core("ok"));
    let parts = [
        ("manifest", m.as_bytes()),
        ("coredump", &core),
        ("log", &log),
    ];
    assert_eq!(retry_after(&crash_parts(&app, "dev-1", &parts).await), None);

    let first = post_crash(&app, "dev-1", "app", &fake_core("1"), None).await;
    post_crash(&app, "dev-1", "app", &fake_core("2"), None).await;
    let age = async |id: i64, min: i64| {
        crash_report::Entity::update_many()
            .col_expr(
                crash_report::Column::CreatedAt,
                Expr::value(raptor::util::now_ms() - min * MIN_MS),
            )
            .filter(crash_report::Column::Id.eq(id))
            .exec(&st.db)
            .await
            .unwrap();
    };
    // A place comes free when the older of the two is an hour old.
    age(first, 50).await;
    let r = crash(&app, "dev-1", json!({"report_id": ID}), &core).await;
    let wait = retry_after(&r).expect("Retry-After");
    assert!((590..=600).contains(&wait), "{wait}");
    let v = body_json(r).await;
    assert_eq!(v["errorCode"], "hawkbit.server.error.quota.tooManyEntries");
    // Whatever is wrong with the request, the limit answers first, as before.
    let r = crash_parts(&app, "dev-1", &[("manifest", b"{")]).await;
    assert!(retry_after(&r).is_some());
    let r = crash_parts(&app, "dev-1", &[("coredump", &core)]).await;
    assert!(retry_after(&r).is_some());
    assert!(!blob_exists(&st, &core).await);

    age(first, 60).await;
    created(crash(&app, "dev-1", json!({"report_id": ID}), &core).await).await;
}

/// A new image that fails before it reports success is what a rollout gate has
/// to see.
#[tokio::test]
async fn reports_count_against_the_set_whose_version_they_name() {
    for (version, on_new) in [
        (Some("2.0"), true),
        (Some(" 2.0 "), true),
        (Some("1.0"), false),
        (Some("3.0"), false),
        (None, false),
    ] {
        let (app, st) = setup_diagnostics(|_| {}).await;
        let (old, new) = mid_update(&app, &st).await;
        let extra = version.map_or_else(|| json!({}), |v| json!({"software_version": v}));
        created(crash(&app, "dev-1", extra.clone(), &fake_core("v")).await).await;
        created(reboot(&app, "dev-1", extra).await).await;

        let (hit, spared) = if on_new { (new, old) } else { (old, new) };
        let row = &get(&app, "/rest/v1/targets/dev-1/crashes").await["content"][0];
        assert_eq!(row["distributionSetId"], hit, "{version:?}");
        let group = &get(&app, "/rest/v1/crashgroups").await["content"][0];
        assert_eq!(group["distributionSets"][0]["id"], hit, "{version:?}");
        for (set, n) in [(hit, 1), (spared, 0)] {
            let h = health(&app, set).await;
            assert_eq!(h["crashCount"], n, "{version:?}: {h}");
            assert_eq!(h["abnormalReboots"], n, "{version:?}: {h}");
        }
    }
}

#[tokio::test]
async fn attribution_without_an_installed_set_or_with_equal_versions() {
    let (app, st) = setup_diagnostics(|_| {}).await;
    create_target(&app, "dev-1").await;
    let (a, b) = (ds(&app, "a", "2.0").await, ds(&app, "b", "2.0").await);
    let v = json!({"software_version": "2.0"});
    // Nothing assigned: a set the target has no part in is no match.
    created(crash(&app, "dev-1", v.clone(), &fake_core("0")).await).await;
    assign(&app, "dev-1", a).await;
    created(crash(&app, "dev-1", v.clone(), &fake_core("1")).await).await;
    // Both sets match: the installed one is what raptor knows is running.
    set_installed(&st, "dev-1", b).await;
    created(crash(&app, "dev-1", v, &fake_core("2")).await).await;
    let rows = get(&app, "/rest/v1/targets/dev-1/crashes?sort=id:ASC").await;
    let sets: Vec<_> = (0..3)
        .map(|i| rows["content"][i].get("distributionSetId").cloned())
        .collect();
    assert_eq!(sets, [None, Some(json!(a)), Some(json!(b))]);
}

#[tokio::test]
async fn a_crash_on_the_pending_set_leaves_the_installed_ones_clock_alone() {
    let _stopped = stop_clock();
    let (app, st) = setup_diagnostics(|_| {}).await;
    let (old, new) = mid_update(&app, &st).await;
    let poll = || common::ddi_get("/DEFAULT/controller/v1/dev-1");
    let rewind = async |min: i64| {
        use target_uptime::Column as U;
        target_uptime::Entity::update_many()
            .col_expr(U::LastContact, U::LastContact.into_expr().sub(min * MIN_MS))
            .exec(&st.db)
            .await
            .unwrap();
    };
    assert_eq!(status(&app, poll()).await, StatusCode::OK);
    let on_new = json!({"software_version": "2.0"});
    rewind(10).await;
    created(crash(&app, "dev-1", on_new.clone(), &fake_core("n")).await).await;
    rewind(10).await;
    created(reboot(&app, "dev-1", on_new).await).await;
    rewind(10).await;
    assert_eq!(status(&app, poll()).await, StatusCode::OK);

    let h = health(&app, old).await;
    let hours = h["operationalHours"].as_f64().unwrap();
    assert!((hours * 60.0 - 30.0).abs() < 0.5, "{h}");
    assert_eq!(h["crashFreePercent"], 100.0);
    assert_eq!(
        (&h["crashCount"], &h["affectedTargets"]),
        (&json!(0), &json!(0))
    );
    let h = health(&app, new).await;
    assert_eq!(
        (&h["crashCount"], &h["abnormalReboots"]),
        (&json!(1), &json!(1))
    );
    assert_eq!(h["operationalHours"], 0.0);
}

#[tokio::test]
async fn reboots_list_the_version_the_device_gave() {
    let (app, _) = setup_diagnostics(|_| {}).await;
    create_target(&app, "dev-1").await;
    created(reboot(&app, "dev-1", json!({"software_version": "1.4.0"})).await).await;
    created(reboot(&app, "dev-1", json!({})).await).await;
    let uri = "/rest/v1/targets/dev-1/reboots";
    let v = get(&app, uri).await;
    assert!(v["content"][0].get("softwareVersion").is_none());
    assert_eq!(v["content"][1]["softwareVersion"], "1.4.0");
    let v = get(&app, &format!("{uri}?q=softwareVersion==1.4.0")).await;
    assert_eq!(v["total"], 1);
    get(&app, &format!("{uri}?sort=softwareVersion:ASC")).await;
}

/// A device whose connection stalls hangs up and sends the same crash again.
/// Cleaning up after the first must not take the core the second one matched.
#[tokio::test]
async fn a_dropped_upload_leaves_its_retrys_core_alone() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let (app, st) = setup_diagnostics(|_| {}).await;
    create_target(&app, "dev-1").await;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

    let core = fake_core("retried");
    let part = |name: &str| {
        format!("--b\r\nContent-Disposition: form-data; name=\"{name}\"; filename=\"f\"\r\n\r\n")
    };
    let head = [part("coredump").as_bytes(), &core, b"\r\n"].concat();
    let head = [&head, part("log").as_bytes(), b"the log sto"].concat();
    let m = manifest(json!({"report_id": ID}));
    let tail = format!("ps here\r\n{}{m}\r\n--b--\r\n", part("manifest"));
    let len = head.len() + tail.len();
    let stalled = async || {
        let mut c = tokio::net::TcpStream::connect(addr).await.unwrap();
        let request = format!(
            "POST /DEFAULT/diag/v1/dev-1/crashes HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\
             Content-Length: {len}\r\nContent-Type: multipart/form-data; boundary=b\r\n\r\n"
        );
        c.write_all(request.as_bytes()).await.unwrap();
        c.write_all(&head).await.unwrap();
        c
    };
    // Each upload waiting for the rest of its log has one spool file.
    let spooling = async |n: usize| {
        let dir = st.cfg.artifact_dir.join(".tmp");
        for _ in 0..250 {
            if std::fs::read_dir(&dir).unwrap().count() == n && blob_exists(&st, &core).await {
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        panic!("never {n} uploads waiting with the core stored");
    };
    let first = stalled().await;
    spooling(1).await;
    let mut second = stalled().await;
    spooling(2).await;
    drop(first);
    spooling(1).await;
    // Its cleanup runs right after the spool file goes.
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    second.write_all(tail.as_bytes()).await.unwrap();
    let mut answer = String::new();
    second.read_to_string(&mut answer).await.unwrap();
    assert!(answer.starts_with("HTTP/1.1 201"), "{answer}");
    assert_eq!(crashes(&st).await, 1);
    assert!(
        blob_exists(&st, &core).await,
        "the stored report lost its core"
    );
}

/// The store is shared: a rejected crash with an artifact's bytes must not
/// delete them between the artifact's upload and its row.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_rejected_crash_leaves_an_artifact_being_uploaded_alone() {
    let (app, st) = setup_parallel().await;
    create_target(&app, "dev-1").await;
    let module = create_module(&app, "m").await;
    for round in 0..40 {
        let bytes = fake_core(&format!("artifact {round}"));
        let uri = format!("/rest/v1/softwaremodules/{module}/artifacts");
        let upload = multipart_upload(&uri, &format!("f{round}"), &bytes);
        let upload = tokio::spawn(app.clone().oneshot(upload));
        // No manifest, so these are 400 once the core is stored.
        let bad: Vec<_> = (0..4)
            .map(|_| {
                let r = multipart_parts(
                    "/DEFAULT/diag/v1/dev-1/crashes",
                    None,
                    &[("coredump", &bytes)],
                );
                tokio::spawn(app.clone().oneshot(r))
            })
            .collect();
        assert_eq!(upload.await.unwrap().unwrap().status(), StatusCode::CREATED);
        for b in bad {
            assert_eq!(b.await.unwrap().unwrap().status(), StatusCode::BAD_REQUEST);
        }
        assert!(blob_exists(&st, &bytes).await, "round {round}");
    }
}

/// However an upload ends, its claim on a blob must end with it, or cleanup
/// would skip that blob until the next restart.
#[tokio::test]
async fn a_claim_keeps_a_blob_until_the_upload_ends() {
    use raptor::domain::artifact::BlobClaim;
    let (app, st) = setup_diagnostics(|_| {}).await;
    create_target(&app, "dev-1").await;
    let core = fake_core("claimed");
    let store = async || {
        let bytes = Ok::<_, std::io::Error>(bytes::Bytes::from(core.clone()));
        let stored = st
            .store
            .store_bytes_stream(futures::stream::iter([bytes]))
            .await
            .unwrap();
        BlobClaim::new(&st, &stored.sha256).await
    };
    let gone = async || {
        for _ in 0..200 {
            if !blob_exists(&st, &core).await {
                return true;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        false
    };

    let claim = store().await;
    // No manifest: rejected, and cleaned up but for the claim.
    let r = crash_parts(&app, "dev-1", &[("coredump", &core)]).await;
    assert_eq!(r.status(), StatusCode::BAD_REQUEST);
    assert!(blob_exists(&st, &core).await);
    let second = BlobClaim::new(&st, "00").await;
    assert!(claim.release().await.unwrap());
    assert!(!blob_exists(&st, &core).await);
    drop(second);

    let claim = store().await;
    let panicked = tokio::spawn(async move {
        let _claim = claim;
        panic!("on purpose");
    });
    assert!(panicked.await.unwrap_err().is_panic());
    assert!(gone().await, "after a panic");

    let claim = store().await;
    let cancelled = tokio::spawn(async move {
        let _claim = claim;
        std::future::pending::<()>().await;
    });
    tokio::task::yield_now().await;
    cancelled.abort();
    assert!(gone().await, "after a cancel");
}

/// A client that reuses ids loses reports, so an operator must be able to find
/// it in the log.
#[tokio::test]
async fn an_id_reused_for_another_report_is_logged() {
    #[derive(Clone, Default)]
    struct Log(std::sync::Arc<std::sync::Mutex<Vec<u8>>>);
    impl std::io::Write for Log {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(b);
            Ok(b.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let log = Log::default();
    let writer = log.clone();
    let _guard = tracing::subscriber::set_default(
        tracing_subscriber::fmt()
            .with_max_level(tracing::Level::WARN)
            .with_ansi(false)
            .with_writer(move || writer.clone())
            .finish(),
    );
    let warnings = || {
        let text = String::from_utf8(std::mem::take(&mut *log.0.lock().unwrap())).unwrap();
        let lines = text.lines().filter(|l| l.contains("used again"));
        lines.map(str::to_owned).collect::<Vec<_>>()
    };

    let (app, _) = setup_diagnostics(|_| {}).await;
    create_target(&app, "dev-1").await;
    let id_only = json!({"report_id": ID});
    let m = manifest(id_only.clone());
    let (m, core, changed) = (m.as_bytes(), fake_core("a"), fake_core("b"));
    let first = [("manifest", m), ("coredump", &core[..]), ("log", b"l")];
    let crash_id = created(crash_parts(&app, "dev-1", &first).await).await;
    let reboot_id = created(reboot(&app, "dev-1", id_only.clone()).await).await;

    // Exact repeats, in either order of parts.
    let last = [first[1], first[2], first[0]];
    let middle = [first[1], first[0], first[2]];
    for parts in [first, last, middle] {
        created(crash_parts(&app, "dev-1", &parts).await).await;
    }
    created(reboot(&app, "dev-1", id_only.clone()).await).await;
    // With a stacktrace too, and one that then goes missing.
    let both_m = manifest(json!({"report_id": OTHER_ID}));
    let both_m = ("manifest", both_m.as_bytes());
    let trace: (&str, &[u8]) = ("stacktrace", b"{}");
    let both_id = created(crash_parts(&app, "dev-1", &[both_m, first[1], trace]).await).await;
    created(crash_parts(&app, "dev-1", &[both_m, trace, first[1]]).await).await;
    created(crash_parts(&app, "dev-1", &[trace, first[1], both_m]).await).await;
    assert_eq!(warnings(), Vec::<String>::new());
    created(crash_parts(&app, "dev-1", &[both_m, first[1]]).await).await;
    created(crash_parts(&app, "dev-1", &[both_m, trace]).await).await;
    let got = warnings();
    assert_eq!(got.len(), 2, "{got:?}");
    assert!(got.iter().all(|l| l.contains(&format!(" id={both_id} "))));

    let other_core = [("manifest", m), ("coredump", &changed[..]), ("log", b"l")];
    let no_log = [("coredump", &core[..]), ("manifest", m)];
    created(crash_parts(&app, "dev-1", &other_core).await).await;
    created(crash_parts(&app, "dev-1", &no_log).await).await;
    let other = with(id_only, &json!({"time": 6}));
    created(crash(&app, "dev-1", other.clone(), &core).await).await;
    created(reboot(&app, "dev-1", other).await).await;
    let got = warnings();
    assert_eq!(got.len(), 4, "{got:?}");
    for (line, id) in got.iter().zip([crash_id, crash_id, crash_id, reboot_id]) {
        for part in [ID, "dev-1", &format!(" id={id} ")] {
            assert!(line.contains(part), "{part:?} in {line}");
        }
    }
}
