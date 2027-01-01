//! `/rest/v1/crashgroups` (#192): grouping at ingest and in the sweep, the
//! endpoints, and what retention and deletion do to a group's totals.

use crate::common::{
    self, body_json, create_ds, create_target, fake_core, multipart_parts, post_crash, req,
    set_installed, setup_diagnostics, status,
};
use axum::Router;
use axum::http::StatusCode;
use raptor::domain::diagnostics::run_sweep;
use raptor::entity::{crash_group, crash_group_target, crash_report};
use raptor::state::AppState;
use sea_orm::sea_query::Expr;
use sea_orm::{ColumnTrait, EntityTrait, PaginatorTrait, QueryFilter};
use serde_json::{Value, json};
use tower::ServiceExt;

const DAY_MS: i64 = 24 * 60 * 60 * 1000;
const GROUPS: &str = "/rest/v1/crashgroups";

async fn get(app: &Router, uri: &str) -> (StatusCode, Value) {
    let resp = app.clone().oneshot(req("GET", uri, None)).await.unwrap();
    (resp.status(), body_json(resp).await)
}

/// Posts a SIGSEGV of `/usr/bin/app` at `offset`, the program loaded at `base`.
async fn post_trace(app: &Router, cid: &str, base: u64, offset: u64) -> i64 {
    let manifest = json!({"boot_id": "b", "time": 5, "program": "/usr/bin/app", "signal": 11});
    let trace = json!({
        "threads": [{"crashed": true, "frames": [{"pc": base + offset}, {"pc": base + 16}]}],
        "modules": [{"path": "/usr/bin/app", "base": base, "end": base + 65536}]
    });
    let (manifest, trace) = (manifest.to_string(), trace.to_string());
    let parts = [
        ("manifest", manifest.as_bytes()),
        ("stacktrace", trace.as_bytes()),
    ];
    let r = multipart_parts(&format!("/DEFAULT/diag/v1/{cid}/crashes"), None, &parts);
    let resp = app.clone().oneshot(r).await.unwrap();
    assert_eq!(resp.status(), StatusCode::CREATED);
    body_json(resp).await["id"].as_i64().unwrap()
}

fn ids(v: &Value) -> Vec<i64> {
    let rows = v["content"].as_array().unwrap();
    rows.iter().map(|r| r["id"].as_i64().unwrap()).collect()
}

/// As if raptor had received the crash and its group's rows `days` ago.
async fn age(st: &AppState, crash: i64, group: i64, days: i64) {
    use crash_group::Column as G;
    let then = raptor::util::now_ms() - days * DAY_MS;
    crash_report::Entity::update_many()
        .col_expr(crash_report::Column::CreatedAt, Expr::value(then))
        .filter(crash_report::Column::Id.eq(crash))
        .exec(&st.db)
        .await
        .unwrap();
    crash_group::Entity::update_many()
        .col_expr(G::LastSeen, Expr::value(then))
        .filter(G::Id.eq(group))
        .exec(&st.db)
        .await
        .unwrap();
}

#[tokio::test]
async fn groups_crashes_across_load_addresses_targets_and_sets() {
    let (app, st) = setup_diagnostics(|_| {}).await;
    for cid in ["dev-1", "dev-2", "dev-3"] {
        create_target(&app, cid).await;
    }
    let (a, b) = (create_ds(&app, "a").await, create_ds(&app, "b").await);
    set_installed(&st, "dev-1", a).await;
    set_installed(&st, "dev-2", b).await;

    let first = post_trace(&app, "dev-1", 0x10000, 0x40).await;
    post_trace(&app, "dev-1", 0x90000, 0x40).await;
    let last = post_trace(&app, "dev-2", 0x50000, 0x40).await;
    let other = post_trace(&app, "dev-3", 0x10000, 0x48).await;

    let (s, v) = get(&app, &format!("{GROUPS}?sort=count:DESC")).await;
    assert_eq!((s, &v["total"]), (StatusCode::OK, &json!(2)));
    let g = &v["content"][0];
    let id = g["id"].as_i64().unwrap();
    let me = format!("http://localhost:8080{GROUPS}/{id}");
    assert_eq!(g["title"], "app: SIGSEGV in app+0x40");
    assert_eq!((&g["program"], &g["signal"]), (&json!("app"), &json!(11)));
    assert_eq!((&g["count"], &g["affectedTargets"]), (&json!(3), &json!(2)));
    assert!(g["firstSeen"].as_i64() <= g["lastSeen"].as_i64());
    assert_eq!(
        g["distributionSets"],
        json!([
            {"id": a, "name": "a", "version": "1.0", "type": "os"},
            {"id": b, "name": "b", "version": "1.0", "type": "os"}
        ])
    );
    assert_eq!(
        g["_links"],
        json!({"self": {"href": me}, "crashes": {"href": format!("{me}/crashes")}})
    );
    // Nothing was installed on dev-3.
    assert_eq!(v["content"][1]["distributionSets"], json!([]));

    assert_eq!(
        get(&app, &format!("{GROUPS}/{id}")).await,
        (StatusCode::OK, g.clone())
    );
    let (_, v) = get(&app, &format!("{GROUPS}/{id}/crashes")).await;
    assert_eq!(v["total"], 3);
    let newest = &v["content"][0];
    assert_eq!(newest["id"], last);
    assert_eq!(newest["controllerId"], "dev-2");
    assert_eq!(newest["crashGroupId"], id);
    let (_, v) = get(&app, &format!("{GROUPS}/{id}/crashes?sort=id:ASC&limit=1")).await;
    assert_eq!(ids(&v), [first]);

    let (_, v) = get(&app, "/rest/v1/targets/dev-3/crashes").await;
    assert_eq!(ids(&v), [other]);
    assert_eq!(v["content"][0]["controllerId"], "dev-3");
    assert_ne!(v["content"][0]["crashGroupId"], id);
}

#[tokio::test]
async fn filters_sorts_and_rejects() {
    let (app, st) = setup_diagnostics(|_| {}).await;
    create_target(&app, "dev-1").await;
    create_target(&app, "dev-2").await;
    let ds = create_ds(&app, "a").await;
    set_installed(&st, "dev-1", ds).await;
    post_trace(&app, "dev-1", 0, 0x40).await;
    post_trace(&app, "dev-1", 0, 0x40).await;
    post_trace(&app, "dev-2", 0, 0x48).await;
    post_crash(&app, "dev-2", "/sbin/init", &fake_core("x"), None).await;

    let titles = |v: Value| -> Vec<String> {
        let rows = v["content"].as_array().unwrap().clone();
        let title = |g: &Value| g["title"].as_str().unwrap().to_string();
        rows.iter().map(title).collect()
    };
    let (x40, x48, init) = (
        "app: SIGSEGV in app+0x40",
        "app: SIGSEGV in app+0x48",
        "init: crash",
    );
    for (query, want) in [
        ("sort=lastSeen:ASC", vec![x40, x48, init]),
        ("sort=count:DESC&limit=1", vec![x40]),
        ("q=program==init", vec![init]),
        ("q=signal==11&sort=title:DESC", vec![x48, x40]),
        ("q=title==*0x48", vec![x48]),
        ("q=count=gt=1", vec![x40]),
        ("q=affectedTargets==2", vec![]),
        ("q=lastSeen=lt=5", vec![]),
        (&format!("q=distributionSetId=={ds}"), vec![x40]),
        (
            &format!("q=distributionSetId!={ds}&sort=id:ASC"),
            vec![x48, init],
        ),
        ("q=distributionSetId==0", vec![]),
    ] {
        let (s, v) = get(&app, &format!("{GROUPS}?{query}")).await;
        assert_eq!(s, StatusCode::OK, "{query}");
        assert_eq!(titles(v), want, "{query}");
    }
    for bad in ["q=nope==1", "q=distributionSetId==x", "sort=nope:ASC"] {
        let (s, _) = get(&app, &format!("{GROUPS}?{bad}")).await;
        assert_eq!(s, StatusCode::BAD_REQUEST, "{bad}");
    }
    for missing in ["/9999", "/9999/crashes"] {
        let (s, _) = get(&app, &format!("{GROUPS}{missing}")).await;
        assert_eq!(s, StatusCode::NOT_FOUND, "{missing}");
    }
}

#[tokio::test]
async fn cores_group_by_program_and_signal() {
    let (app, _) = setup_diagnostics(|_| {}).await;
    create_target(&app, "dev-1").await;
    for (program, core) in [("/bin/a", "1"), ("/usr/bin/a", "2"), ("/bin/b", "3")] {
        post_crash(&app, "dev-1", program, &fake_core(core), None).await;
    }
    let (_, v) = get(&app, &format!("{GROUPS}?sort=count:DESC")).await;
    assert_eq!(v["total"], 2);
    assert_eq!(v["content"][0]["title"], "a: crash");
    assert_eq!(v["content"][0]["count"], 2);
}

/// A core next to the stacktrace changes nothing, and an unusable stacktrace
/// falls back as it does alone.
#[tokio::test]
async fn a_core_with_a_stacktrace_groups_by_its_frames() {
    let (app, _) = setup_diagnostics(|_| {}).await;
    create_target(&app, "dev-1").await;
    let manifest = br#"{"boot_id": "b", "time": 5, "program": "/usr/bin/app", "signal": 11}"#;
    let frame = |offset: u64| {
        json!({"threads": [{"frames": [{"module": "app", "offset": offset}, {"module": "app", "offset": 16}]}]})
            .to_string()
    };
    for (seed, trace) in [("1", frame(0x40)), ("2", frame(0x48)), ("3", "{}".into())] {
        let core = fake_core(seed);
        let parts = [
            ("manifest", &manifest[..]),
            ("coredump", &core[..]),
            ("stacktrace", trace.as_bytes()),
        ];
        let r = multipart_parts("/DEFAULT/diag/v1/dev-1/crashes", None, &parts);
        assert_eq!(status(&app, r).await, StatusCode::CREATED);
    }
    post_trace(&app, "dev-1", 0, 0x40).await;
    let (_, v) = get(&app, &format!("{GROUPS}?sort=id:ASC")).await;
    let got: Vec<_> = v["content"]
        .as_array()
        .unwrap()
        .iter()
        .map(|g| (g["title"].as_str().unwrap(), g["count"].as_i64().unwrap()))
        .collect();
    let want = [
        ("app: SIGSEGV in app+0x40", 2),
        ("app: SIGSEGV in app+0x48", 1),
        ("app: SIGSEGV", 1),
    ];
    assert_eq!(got, want);
}

/// Everything here is readable by `read_only`, on or off.
#[tokio::test]
async fn read_only_users_and_a_disabled_server_can_read() {
    let (app, st) = common::setup().await;
    common::insert_user(&st, "viewer", "read_only", "local").await;
    let ds = create_ds(&app, "a").await;
    create_target(&app, "dev-1").await;
    for uri in [
        GROUPS,
        &format!("/rest/v1/distributionsets/{ds}/health"),
        "/rest/v1/targets/dev-1/health",
        "/DEFAULT/rest/v1/targets/dev-1/health",
    ] {
        let r = common::req_as("viewer", "GET", uri, None);
        assert_eq!(status(&app, r).await, StatusCode::OK, "{uri}");
        let r = axum::http::Request::get(uri)
            .body(axum::body::Body::empty())
            .unwrap();
        assert_eq!(status(&app, r).await, StatusCode::UNAUTHORIZED, "{uri}");
    }
}

/// Reports stored before grouping existed, or whose grouping failed.
#[tokio::test]
async fn the_sweep_groups_what_has_no_group() {
    let (app, st) = setup_diagnostics(|_| {}).await;
    create_target(&app, "dev-1").await;
    post_trace(&app, "dev-1", 0, 0x40).await;
    let lost = post_trace(&app, "dev-1", 0, 0x40).await;
    crash_group_target::Entity::delete_many()
        .exec(&st.db)
        .await
        .unwrap();
    crash_group::Entity::delete_many()
        .exec(&st.db)
        .await
        .unwrap();
    crash_report::Entity::update_many()
        .col_expr(crash_report::Column::GroupId, Expr::value(None::<i64>))
        .exec(&st.db)
        .await
        .unwrap();
    // One attachment is gone; the other report is still grouped.
    crash_report::Entity::update_many()
        .col_expr(
            crash_report::Column::AttachmentSha256,
            Expr::value("00".repeat(32)),
        )
        .filter(crash_report::Column::Id.eq(lost))
        .exec(&st.db)
        .await
        .unwrap();
    for _ in 0..2 {
        run_sweep(&st).await.unwrap();
        let (_, v) = get(&app, GROUPS).await;
        assert_eq!(v["total"], 1);
        assert_eq!(v["content"][0]["count"], 1);
    }
}

#[tokio::test]
async fn totals_outlive_reports_until_the_group_expires() {
    let (app, st) = setup_diagnostics(|_| {}).await;
    create_target(&app, "dev-1").await;
    let old = post_trace(&app, "dev-1", 0, 0x40).await;
    let new = post_trace(&app, "dev-1", 0, 0x40).await;
    let id = ids(&get(&app, GROUPS).await.1)[0];
    let uri = format!("{GROUPS}/{id}");

    age(&st, old, id, 31).await;
    age(&st, new, id, 29).await;
    run_sweep(&st).await.unwrap();
    assert_eq!(get(&app, &uri).await.1["count"], 2);
    let (_, v) = get(&app, &format!("{uri}/crashes")).await;
    assert_eq!(ids(&v), [new]);

    age(&st, new, id, 31).await;
    run_sweep(&st).await.unwrap();
    assert_eq!(get(&app, &uri).await.0, StatusCode::NOT_FOUND);
    let left = crash_group_target::Entity::find().count(&st.db).await;
    assert_eq!(left.unwrap(), 0);

    // The crash is back: a new group, counted from one.
    post_trace(&app, "dev-1", 0, 0x40).await;
    let (_, v) = get(&app, GROUPS).await;
    assert_eq!(
        (&v["total"], &v["content"][0]["count"]),
        (&json!(1), &json!(1))
    );
}

#[tokio::test]
async fn deleting_a_target_or_set_takes_its_share() {
    let (app, st) = setup_diagnostics(|_| {}).await;
    create_target(&app, "dev-1").await;
    create_target(&app, "dev-2").await;
    let ds = create_ds(&app, "a").await;
    set_installed(&st, "dev-2", ds).await;
    post_trace(&app, "dev-1", 0, 0x40).await;
    post_trace(&app, "dev-1", 0, 0x48).await;
    post_trace(&app, "dev-2", 0, 0x40).await;

    let del = req("DELETE", "/rest/v1/targets/dev-1", None);
    assert_eq!(status(&app, del).await, StatusCode::OK);
    let (_, v) = get(&app, GROUPS).await;
    assert_eq!(v["total"], 1, "a group with no crash left goes");
    let g = &v["content"][0];
    assert_eq!((&g["count"], &g["affectedTargets"]), (&json!(1), &json!(1)));
    assert_eq!(g["distributionSets"][0]["id"], ds);

    let del = req("DELETE", &format!("/rest/v1/distributionsets/{ds}"), None);
    assert!(status(&app, del).await.is_success());
    let (_, v) = get(&app, GROUPS).await;
    assert_eq!(v["content"][0]["count"], 1);
    assert_eq!(v["content"][0]["distributionSets"], json!([]));
}

/// Parallel reports of one crash must not lose a count.
#[tokio::test]
async fn concurrent_crashes_are_all_counted() {
    let (app, _) = setup_diagnostics(|d| d.max_crashes_per_hour = 0).await;
    for i in 0..8 {
        create_target(&app, &format!("dev-{i}")).await;
    }
    let posts = (0..8).map(|i| {
        let app = app.clone();
        async move { post_trace(&app, &format!("dev-{i}"), 0, 0x40).await }
    });
    futures::future::join_all(posts).await;
    let (_, v) = get(&app, GROUPS).await;
    assert_eq!(v["total"], 1);
    assert_eq!(v["content"][0]["count"], 8);
    assert_eq!(v["content"][0]["affectedTargets"], 8);
}
