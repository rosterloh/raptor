//! Device side of `[diagnostics]`: crash and reboot ingest, its auth and its
//! limits. What operators see is in `mgmt_diagnostics`.

use crate::common::{
    self, blob_exists, body_json, create_target, fake_core, multipart_parts, post_crash,
    setup_diagnostics, status,
};

use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use migration::MigratorTrait;
use raptor::domain::diagnostics::{CrashBlobs, REBOOT_REASONS, record_crash};
use raptor::entity::{crash_report, reboot_report, target};
use raptor::state::AppState;
use sea_orm::{ActiveModelTrait, ActiveValue::Set, EntityTrait, PaginatorTrait};
use serde_json::{Value, json};
use tower::ServiceExt;

const CRASHES: &str = "/DEFAULT/diag/v1/dev-1/crashes";
const REBOOTS: &str = "/DEFAULT/diag/v1/dev-1/reboots";
const MANIFEST: &[u8] = br#"{"boot_id": "b1", "time": 5, "program": "/usr/bin/app"}"#;

type Part<'a> = (&'a str, &'a [u8]);

fn reboot(uri: &str, auth: Option<&str>, body: &Value) -> Request<Body> {
    let mut b = Request::post(uri);
    if let Some(a) = auth {
        b = b.header(header::AUTHORIZATION, a);
    }
    b.body(Body::from(body.to_string())).unwrap()
}

fn power_on() -> Value {
    json!({"reason": "power_on", "boot_id": "b1", "time": 5})
}

async fn send(app: &Router, parts: &[Part<'_>]) -> (StatusCode, Value) {
    let resp = app
        .clone()
        .oneshot(multipart_parts(CRASHES, None, parts))
        .await
        .unwrap();
    (resp.status(), body_json(resp).await)
}

async fn crash_count(st: &AppState) -> u64 {
    crash_report::Entity::find().count(&st.db).await.unwrap()
}

#[tokio::test]
async fn disabled_by_default() {
    let (app, st) = common::setup().await;
    create_target(&app, "dev-1").await;
    let core = fake_core("off");
    let (s, _) = send(&app, &[("manifest", MANIFEST), ("coredump", &core)]).await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    assert_eq!(
        status(&app, reboot(REBOOTS, None, &power_on())).await,
        StatusCode::NOT_FOUND
    );
    assert_eq!(crash_count(&st).await, 0);
    assert!(!blob_exists(&st, &core).await);
}

#[tokio::test]
async fn uses_ddi_auth_and_never_registers_a_target() {
    let (app, st) = common::setup_with(|c| {
        c.diagnostics.enabled = true;
        c.ddi.anonymous = false;
    })
    .await;
    let targets = json!([
        {"controllerId": "dev-1", "securityToken": "t1"},
        {"controllerId": "dev-2", "securityToken": "t2"}
    ]);
    common::status(&app, common::req("POST", "/rest/v1/targets", Some(targets))).await;

    let core = fake_core("auth");
    let parts: [Part; 2] = [("manifest", MANIFEST), ("coredump", &core)];
    for (auth, want) in [
        (None, StatusCode::UNAUTHORIZED),
        (Some("TargetToken t2"), StatusCode::UNAUTHORIZED),
        (Some("GatewayToken nope"), StatusCode::UNAUTHORIZED),
        (Some("TargetToken t1"), StatusCode::CREATED),
        (Some("GatewayToken gw-token"), StatusCode::CREATED),
    ] {
        let crash = multipart_parts(CRASHES, auth, &parts);
        assert_eq!(status(&app, crash).await, want, "crash with {auth:?}");
        let reboot = reboot(REBOOTS, auth, &power_on());
        assert_eq!(status(&app, reboot).await, want, "reboot with {auth:?}");
    }
    assert_eq!(crash_count(&st).await, 2);

    let gw = Some("GatewayToken gw-token");
    for uri in [
        "/OTHER/diag/v1/dev-1/reboots",
        "/DEFAULT/diag/v1/ghost/reboots",
    ] {
        assert_eq!(
            status(&app, reboot(uri, gw, &power_on())).await,
            StatusCode::NOT_FOUND,
            "{uri}"
        );
    }
    // The tenant matches case-insensitively, as on DDI.
    let lower = reboot("/default/diag/v1/dev-1/reboots", gw, &power_on());
    assert_eq!(status(&app, lower).await, StatusCode::CREATED);

    let rows = target::Entity::find().all(&st.db).await.unwrap();
    assert_eq!(rows.len(), 2, "no target registered");
    assert!(rows.iter().all(|t| t.last_poll_at.is_none()), "not a poll");
}

#[tokio::test]
async fn stores_a_core_with_its_log_and_manifest() {
    let (app, st) = setup_diagnostics(|_| {}).await;
    create_target(&app, "dev-1").await;
    let t = target::Entity::find().one(&st.db).await.unwrap().unwrap();
    let target_id = t.id;
    let mut t: target::ActiveModel = t.into();
    t.installed_ds_id = Set(Some(7));
    t.update(&st.db).await.unwrap();

    let manifest = json!({
        "boot_id": "5f0c", "time": 1700000000000_i64, "program": "/usr/bin/app",
        "uptime_ms": 1234, "signal": 11, "software_version": "1.4.0",
        "build_ids": ["ABCD01"], "from_the_future": true
    })
    .to_string();
    let core = fake_core("with log");
    // The manifest may come last.
    let (s, body) = send(
        &app,
        &[
            ("log", b"last words"),
            ("coredump", &core),
            ("manifest", manifest.as_bytes()),
        ],
    )
    .await;
    assert_eq!(s, StatusCode::CREATED, "{body}");
    let r = crash_report::Entity::find_by_id(body["id"].as_i64().unwrap())
        .one(&st.db)
        .await
        .unwrap()
        .unwrap();
    assert_eq!((r.target_id, r.ds_id), (target_id, Some(7)));
    assert_eq!(r.boot_id, "5f0c");
    assert_eq!(r.occurred_at, 1700000000000);
    assert_eq!((r.uptime_ms, r.signal), (Some(1234), Some(11)));
    assert_eq!(r.software_version.as_deref(), Some("1.4.0"));
    assert_eq!(r.build_ids, r#"["abcd01"]"#);
    assert_eq!(r.attachment_type, "coredump");
    assert_eq!(r.attachment_size, core.len() as i64);
    assert_eq!(r.log_size, 10);
    assert!(blob_exists(&st, &core).await);
    assert!(blob_exists(&st, b"last words").await);
}

#[tokio::test]
async fn stores_a_stacktrace() {
    let (app, st) = setup_diagnostics(|_| {}).await;
    create_target(&app, "dev-1").await;
    let trace = br#"{"threads": []}"#;
    let (s, _) = send(&app, &[("manifest", MANIFEST), ("stacktrace", trace)]).await;
    assert_eq!(s, StatusCode::CREATED);
    let r = crash_report::Entity::find()
        .one(&st.db)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(r.attachment_type, "stacktrace");
    assert_eq!((r.signal, r.ds_id, r.log_sha256), (None, None, None));
    assert!(blob_exists(&st, trace).await);
}

#[tokio::test]
async fn stores_a_core_and_its_stacktrace_in_either_order() {
    let (app, st) = setup_diagnostics(|_| {}).await;
    create_target(&app, "dev-1").await;
    let trace: &[u8] = br#"{"threads": []}"#;
    for core_first in [true, false] {
        let core = fake_core(&format!("both {core_first}"));
        let mut parts: [Part; 3] = [
            ("coredump", &core),
            ("manifest", MANIFEST),
            ("stacktrace", trace),
        ];
        if !core_first {
            parts.reverse();
        }
        let (s, body) = send(&app, &parts).await;
        assert_eq!(s, StatusCode::CREATED, "{body}");
        let r = crash_report::Entity::find_by_id(body["id"].as_i64().unwrap())
            .one(&st.db)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(r.attachment_type, "coredump");
        assert_eq!(r.attachment_size, core.len() as i64);
        assert_eq!(r.stacktrace_size, trace.len() as i64);
        assert!(blob_exists(&st, &core).await);
        assert!(blob_exists(&st, trace).await);
    }
}

#[tokio::test]
async fn malformed_crashes_are_400_and_leave_nothing() {
    let (app, st) = setup_diagnostics(|_| {}).await;
    create_target(&app, "dev-1").await;
    let core = fake_core("malformed");
    let trace: &[u8] = br#"{"malformed": 1}"#;
    let log: &[u8] = b"malformed log";
    let cases: &[(&str, &[Part])] = &[
        ("no manifest", &[("coredump", &core), ("log", log)]),
        ("no attachment", &[("manifest", MANIFEST), ("log", log)]),
        ("bad json", &[("coredump", &core), ("manifest", b"{")]),
        ("missing key", &[("coredump", &core), ("manifest", b"{}")]),
        ("not gzip", &[("manifest", MANIFEST), ("coredump", trace)]),
        ("empty core", &[("manifest", MANIFEST), ("coredump", b"")]),
        ("not json", &[("manifest", MANIFEST), ("stacktrace", &core)]),
        (
            "both, no manifest",
            &[("coredump", &core), ("stacktrace", trace)],
        ),
        (
            "core twice",
            &[
                ("manifest", MANIFEST),
                ("coredump", &core),
                ("stacktrace", trace),
                ("coredump", &core),
            ],
        ),
        (
            "stacktrace twice",
            &[
                ("manifest", MANIFEST),
                ("stacktrace", trace),
                ("coredump", &core),
                ("stacktrace", trace),
            ],
        ),
        (
            "good core, bad stacktrace",
            &[
                ("manifest", MANIFEST),
                ("coredump", &core),
                ("stacktrace", log),
            ],
        ),
        (
            "good stacktrace, bad core",
            &[
                ("manifest", MANIFEST),
                ("stacktrace", trace),
                ("coredump", log),
            ],
        ),
        (
            "manifest twice",
            &[
                ("coredump", &core),
                ("manifest", MANIFEST),
                ("manifest", MANIFEST),
            ],
        ),
        (
            "unknown part",
            &[("manifest", MANIFEST), ("coredump", &core), ("extra", b"x")],
        ),
    ];
    for (what, parts) in cases {
        let (s, body) = send(&app, parts).await;
        assert_eq!(s, StatusCode::BAD_REQUEST, "{what}: {body}");
        assert!(body["errorCode"].is_string(), "{what}: {body}");
        for blob in [core.as_slice(), trace, log] {
            assert!(!blob_exists(&st, blob).await, "{what} left a blob");
        }
    }
    assert_eq!(crash_count(&st).await, 0);
}

/// Cleaning up after a rejected upload must not take a blob another report
/// still uses.
#[tokio::test]
async fn a_rejected_upload_keeps_a_blob_already_in_use() {
    let (app, st) = setup_diagnostics(|_| {}).await;
    create_target(&app, "dev-1").await;
    let core = fake_core("shared");
    post_crash(&app, "dev-1", "app", &core, None).await;
    let (s, _) = send(&app, &[("coredump", &core)]).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    assert!(blob_exists(&st, &core).await);

    let trace: &[u8] = br#"{"shared": 1}"#;
    let both = [("coredump", &core[..]), ("stacktrace", trace)];
    let (s, _) = send(&app, &[("manifest", MANIFEST), both[0], both[1]]).await;
    assert_eq!(s, StatusCode::CREATED);
    let (s, _) = send(&app, &both).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    assert!(blob_exists(&st, trace).await, "the second report uses it");
}

#[tokio::test]
async fn hourly_crash_limit_is_per_target_and_slides() {
    let (app, st) = setup_diagnostics(|d| d.max_crashes_per_hour = 2).await;
    create_target(&app, "dev-1").await;
    create_target(&app, "dev-2").await;
    let first = post_crash(&app, "dev-1", "app", &fake_core("1"), None).await;
    post_crash(&app, "dev-1", "app", &fake_core("2"), None).await;

    let third = fake_core("3");
    let parts: [Part; 2] = [("manifest", MANIFEST), ("coredump", &third)];
    let (s, body) = send(&app, &parts).await;
    assert_eq!(s, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(
        body["errorCode"],
        "hawkbit.server.error.quota.tooManyEntries"
    );
    assert!(!blob_exists(&st, &third).await);
    // Other targets, and reboots, are unaffected.
    post_crash(&app, "dev-2", "app", &fake_core("4"), None).await;
    assert_eq!(
        status(&app, reboot(REBOOTS, None, &power_on())).await,
        StatusCode::CREATED
    );

    crash_report::ActiveModel {
        id: Set(first),
        created_at: Set(raptor::util::now_ms() - 61 * 60 * 1000),
        ..Default::default()
    }
    .update(&st.db)
    .await
    .unwrap();
    assert_eq!(send(&app, &parts).await.0, StatusCode::CREATED);
}

/// Uploads that all start under the limit are checked again before they are
/// recorded, so they can't overshoot it together.
#[tokio::test]
async fn recording_rechecks_the_hourly_limit() {
    let (app, st) = setup_diagnostics(|d| d.max_crashes_per_hour = 1).await;
    create_target(&app, "dev-1").await;
    let t = target::Entity::find().one(&st.db).await.unwrap().unwrap();
    post_crash(&app, "dev-1", "app", &fake_core("first"), None).await;
    let late = st
        .store
        .store_bytes_stream(futures::stream::iter([Ok::<_, std::io::Error>(
            bytes::Bytes::from(fake_core("late")),
        )]))
        .await
        .unwrap();
    let manifest = serde_json::from_slice(MANIFEST).unwrap();
    let blobs = CrashBlobs {
        coredump: Some(late),
        ..Default::default()
    };
    let r = record_crash(&st, &t, manifest, &blobs).await;
    assert!(matches!(
        r,
        Err(raptor::error::AppError::RateLimited { .. })
    ));
}

#[tokio::test]
async fn oversized_parts_are_429() {
    let (app, st) = setup_diagnostics(|d| d.max_attachment_size = 1000).await;
    create_target(&app, "dev-1").await;
    let core = |len: usize| {
        let mut c = fake_core("sized");
        c.resize(len, b'x');
        c
    };
    let log = vec![b'l'; 1024 * 1024 + 1];
    let over = core(1001);
    // Far past the request body limit too: still 429, not a 400.
    let huge = core(5 * 1024 * 1024);
    let exact = core(1000);
    for (what, parts) in [
        ("one byte over", vec![("coredump", over.as_slice())]),
        ("huge", vec![("coredump", huge.as_slice())]),
        ("log", vec![("coredump", exact.as_slice()), ("log", &log)]),
    ] {
        let mut all: Vec<Part> = vec![("manifest", MANIFEST)];
        all.extend(parts);
        let (s, body) = send(&app, &all).await;
        assert_eq!(s, StatusCode::TOO_MANY_REQUESTS, "{what}: {body}");
    }
    assert_eq!(crash_count(&st).await, 0);
    for blob in [&over, &huge, &exact, &log] {
        assert!(!blob_exists(&st, blob).await);
    }
    let (s, _) = send(
        &app,
        &[("manifest", MANIFEST), ("coredump", exact.as_slice())],
    )
    .await;
    assert_eq!(s, StatusCode::CREATED, "exactly at the limit");
}

/// The core and the stacktrace each get the whole of `max_attachment_size`.
#[tokio::test]
async fn a_core_and_its_stacktrace_are_limited_separately() {
    const MAX: usize = 200_000; // two of these outgrow the room for the other parts
    let (app, st) = setup_diagnostics(|d| d.max_attachment_size = MAX as u64).await;
    create_target(&app, "dev-1").await;
    let sized = |mut start: Vec<u8>, len: usize| {
        start.resize(len, b' ');
        start
    };
    let core = |len| sized(fake_core("pair"), len);
    let trace = |len| sized(b"{}".to_vec(), len);
    for (c, t, want) in [
        (MAX + 1, 10, StatusCode::TOO_MANY_REQUESTS),
        (MAX, MAX + 1, StatusCode::TOO_MANY_REQUESTS),
        (MAX, 10 * MAX, StatusCode::TOO_MANY_REQUESTS),
        (MAX, MAX, StatusCode::CREATED),
    ] {
        let (core, trace) = (core(c), trace(t));
        for swap in [false, true] {
            let mut pair = [("coredump", &core[..]), ("stacktrace", &trace[..])];
            if swap {
                pair.reverse();
            }
            let (s, body) = send(&app, &[("manifest", MANIFEST), pair[0], pair[1]]).await;
            assert_eq!(s, want, "{c} and {t}: {body}");
            let kept = want == StatusCode::CREATED;
            assert_eq!(blob_exists(&st, &core).await, kept, "{c} and {t}");
            assert_eq!(blob_exists(&st, &trace).await, kept, "{c} and {t}");
        }
    }
}

#[tokio::test]
async fn zero_turns_the_limits_off() {
    let (app, _) = setup_diagnostics(|d| {
        d.max_attachment_size = 0;
        d.max_crashes_per_hour = 0;
    })
    .await;
    create_target(&app, "dev-1").await;
    // Past axum's 2 MiB default body limit.
    let mut big = fake_core("big");
    big.resize(3 * 1024 * 1024, b'x');
    for _ in 0..12 {
        post_crash(&app, "dev-1", "app", &fake_core("small"), None).await;
    }
    post_crash(&app, "dev-1", "app", &big, None).await;
}

#[tokio::test]
async fn reboots_take_every_known_reason_and_no_other() {
    let (app, st) = setup_diagnostics(|_| {}).await;
    create_target(&app, "dev-1").await;
    for reason in REBOOT_REASONS {
        let body = json!({"reason": reason, "boot_id": "b1", "time": 5});
        assert_eq!(
            status(&app, reboot(REBOOTS, None, &body)).await,
            StatusCode::CREATED,
            "{reason}"
        );
    }
    for bad in [
        json!({"reason": "gremlins", "boot_id": "b1", "time": 5}),
        json!({"reason": "power_on", "boot_id": "", "time": 5}),
        json!({"reason": "power_on", "time": 5}),
        json!({"reason": "power_on", "boot_id": "b1"}),
        json!([]),
    ] {
        assert_eq!(
            status(&app, reboot(REBOOTS, None, &bad)).await,
            StatusCode::BAD_REQUEST,
            "{bad}"
        );
    }
    assert_eq!(
        reboot_report::Entity::find().count(&st.db).await.unwrap(),
        REBOOT_REASONS.len() as u64
    );
}

/// A device that disconnects part-way has sent bytes no row accounts for, so
/// neither limits nor retention would ever find them.
#[tokio::test]
async fn a_dropped_connection_leaves_no_blob() {
    use tokio::io::AsyncWriteExt;
    let (app, st) = setup_diagnostics(|_| {}).await;
    create_target(&app, "dev-1").await;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

    let core = fake_core("dropped");
    let part = |name: &str| {
        format!("--b\r\nContent-Disposition: form-data; name=\"{name}\"; filename=\"f\"\r\n\r\n")
    };
    let mut c = tokio::net::TcpStream::connect(addr).await.unwrap();
    c.write_all(
        format!(
            "POST {CRASHES} HTTP/1.1\r\nHost: x\r\nContent-Length: 100000\r\n\
             Content-Type: multipart/form-data; boundary=b\r\n\r\n{}",
            part("coredump")
        )
        .as_bytes(),
    )
    .await
    .unwrap();
    c.write_all(&core).await.unwrap();
    c.write_all(format!("\r\n{}the log stops he", part("log")).as_bytes())
        .await
        .unwrap();

    let gone = async |want: bool| {
        for _ in 0..100 {
            if blob_exists(&st, &core).await != want {
                return true;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        false
    };
    assert!(gone(false).await, "the core was never stored");
    drop(c);
    assert!(gone(true).await, "the core outlived the connection");
    assert_eq!(
        std::fs::read_dir(st.cfg.artifact_dir.join(".tmp"))
            .unwrap()
            .count(),
        0,
        "spool file left behind"
    );
}

/// A device hanging up cancels its request wherever it happens to be. At every
/// such point the report must end up recorded or cleaned up, never as a blob
/// no row accounts for.
#[tokio::test]
async fn a_cancelled_request_never_orphans_a_blob() {
    use futures::future::poll_immediate;
    let pause = || tokio::time::sleep(std::time::Duration::from_millis(1));
    // On disk: a cancelled query drops its connection, and an in-memory
    // database with it.
    let dir = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let url = format!("sqlite://{}/t.db?mode=rwc", dir.path().display());
    let db = sea_orm::Database::connect(url).await.unwrap();
    migration::Migrator::up(&db, None).await.unwrap();
    let (app, st) = common::app_on(db, |c| {
        c.diagnostics.enabled = true;
        c.diagnostics.max_crashes_per_hour = 0;
    });
    create_target(&app, "dev-1").await;

    let mut cores = Vec::new();
    let mut completed = false;
    // Cancel after one poll, then after two, ... until one gets to finish.
    while !completed {
        let core = fake_core(&format!("cancelled {}", cores.len()));
        let parts: [Part; 2] = [("manifest", MANIFEST), ("coredump", &core)];
        let mut request =
            std::pin::pin!(app.clone().oneshot(multipart_parts(CRASHES, None, &parts)));
        for _ in 0..=cores.len() {
            completed = poll_immediate(&mut request).await.is_some();
            if completed {
                break;
            }
            pause().await;
        }
        cores.push(core);
    }

    // What was cancelled may still be finishing in its own task.
    let mut stored = 0;
    let mut recorded = 0;
    for _ in 0..500 {
        stored = 0;
        for core in &cores {
            stored += u64::from(blob_exists(&st, core).await);
        }
        recorded = crash_count(&st).await;
        if stored == recorded {
            break;
        }
        pause().await;
    }
    assert!(cores.len() > 2, "nothing was cancelled part-way");
    assert_eq!(stored, recorded, "blobs without a report");
}

/// Serves `app` on loopback. Its small buffers can't hold what it leaves unread.
fn serve(app: Router) -> std::net::SocketAddr {
    let socket = tokio::net::TcpSocket::new_v4().unwrap();
    socket.set_recv_buffer_size(64 * 1024).unwrap();
    socket.bind(([127, 0, 0, 1], 0).into()).unwrap();
    let listener = socket.listen(16).unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    addr
}

/// Sends `head`, then all of `body`, and only then looks for the answer.
async fn upload(addr: std::net::SocketAddr, head: &str, body: &[u8]) -> std::io::Result<String> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let socket = tokio::net::TcpSocket::new_v4()?;
    socket.set_send_buffer_size(64 * 1024)?;
    let mut c = socket.connect(addr).await?;
    c.write_all(format!("{head}Host: x\r\nConnection: close\r\n\r\n").as_bytes())
        .await?;
    c.write_all(body).await?;
    let mut answer = String::new();
    c.read_to_string(&mut answer).await?;
    Ok(answer)
}

/// What it is, path, parts (or a large JSON body), status and text of the answer.
type Refusal<'a> = (&'a str, &'a str, Option<&'a [Part<'a>]>, u16, &'a str);

/// raptor refuses all of these long before it has read them.
#[tokio::test]
async fn a_client_still_sending_gets_the_refusal() {
    let (app, st) = setup_diagnostics(|d| {
        d.max_attachment_size = 64 * 1024;
        d.max_crashes_per_hour = 1;
    })
    .await;
    create_target(&app, "dev-1").await;
    create_target(&app, "full").await;
    post_crash(&app, "full", "app", &fake_core("first"), None).await;
    let addr = serve(app);

    let mut gzip = vec![0; 8 << 20];
    gzip[..2].copy_from_slice(&[0x1f, 0x8b]);
    let plain = vec![b' '; 8 << 20];
    let core: &[Part] = &[("manifest", MANIFEST), ("coredump", &gzip)];
    let json = "application/json";
    let cases: [Refusal; 11] = [
        (
            "core too large",
            "dev-1/crashes",
            Some(core),
            429,
            "coredump is larger",
        ),
        (
            "log too large",
            "dev-1/crashes",
            Some(&[("log", &plain)]),
            429,
            "log is larger",
        ),
        (
            "not gzip",
            "dev-1/crashes",
            Some(&[("coredump", &plain)]),
            400,
            "gzip",
        ),
        (
            "not JSON",
            "dev-1/crashes",
            Some(&[("stacktrace", &plain)]),
            400,
            "JSON object",
        ),
        (
            "bad manifest",
            "dev-1/crashes",
            Some(&[("manifest", b"{"), ("coredump", &gzip)]),
            400,
            "manifest: ",
        ),
        (
            "large manifest",
            "dev-1/crashes",
            Some(&[("manifest", &plain)]),
            400,
            "manifest is larger",
        ),
        (
            "unknown part",
            "dev-1/crashes",
            Some(&[("else", &plain)]),
            400,
            "unexpected multipart field",
        ),
        ("hourly limit", "full/crashes", Some(core), 429, "hour"),
        (
            "unknown target",
            "nobody/crashes",
            Some(core),
            404,
            "target not found",
        ),
        (
            "reboot too large",
            "dev-1/reboots",
            None,
            413,
            "length limit exceeded",
        ),
        (
            "heartbeat too large",
            "dev-1/heartbeats",
            None,
            413,
            "length limit exceeded",
        ),
    ];
    let mut lost = Vec::new();
    for (what, path, parts, code, message) in cases {
        let (kind, body) = match parts {
            Some(parts) => {
                let request = multipart_parts(CRASHES, None, parts);
                let kind = request.headers()[header::CONTENT_TYPE].to_str().unwrap();
                let kind = kind.to_owned();
                let body = axum::body::to_bytes(request.into_body(), usize::MAX).await;
                (kind, body.unwrap())
            }
            None => (json.to_owned(), plain.clone().into()),
        };
        let head = format!(
            "POST /DEFAULT/diag/v1/{path} HTTP/1.1\r\nContent-Type: {kind}\r\nContent-Length: {}\r\n",
            body.len()
        );
        let answer = upload(addr, &head, &body).await;
        let Ok(answer) = answer else {
            lost.push(what);
            continue;
        };
        assert!(
            answer.starts_with(&format!("HTTP/1.1 {code} ")),
            "{what}: {answer}"
        );
        assert!(answer.contains(message), "{what}: {answer}");
        let later = answer.to_lowercase().contains("\r\nretry-after: ");
        assert_eq!(later, what == "hourly limit", "{what}: {answer}");
    }
    assert!(lost.is_empty(), "lost the answer: {lost:?}");
    assert_eq!(crash_count(&st).await, 1);
    assert_eq!(
        reboot_report::Entity::find().count(&st.db).await.unwrap(),
        0
    );
    assert!(!blob_exists(&st, &gzip).await && !blob_exists(&st, &plain).await);
}

/// Neither is worth reading the upload for, so the answer must not wait for it.
#[tokio::test]
async fn no_upload_is_awaited_from_a_stranger_or_before_100_continue() {
    let (app, _) = common::setup_with(|c| {
        c.diagnostics.enabled = true;
        c.ddi.anonymous = false;
    })
    .await;
    let addr = serve(app);
    for (header, code) in [
        ("Authorization: GatewayToken wrong", 401),
        (
            "Authorization: GatewayToken gw-token\r\nExpect: 100-continue",
            404,
        ),
    ] {
        let head = format!(
            "POST {CRASHES} HTTP/1.1\r\n{header}\r\nContent-Length: 1000\r\n\
             Content-Type: multipart/form-data; boundary=b\r\n"
        );
        let answer = upload(addr, &head, b"");
        let answer = tokio::time::timeout(std::time::Duration::from_secs(20), answer).await;
        let answer = answer.expect(header).unwrap();
        assert!(answer.starts_with(&format!("HTTP/1.1 {code} ")), "{answer}");
    }
}
