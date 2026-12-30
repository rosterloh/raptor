//! Heartbeats (#269): what is stored, and that no time counts twice between
//! them and the estimate from contacts. Runs on SQLite and Postgres.

use crate::common::{
    assign, body_json, create_ds, create_target, ddi_get, multipart_parts, req, set_installed,
    setup, setup_diagnostics, status,
};
use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use raptor::domain::diagnostics::run_sweep;
use raptor::entity::{
    crash_report, distribution_set, ds_health, heartbeat, reboot_report, target_uptime,
};
use raptor::state::AppState;
use raptor::util::now_ms;
use sea_orm::sea_query::{Expr, ExprTrait};
use sea_orm::{
    ActiveModelTrait, ActiveValue::Set, ColumnTrait, EntityTrait, PaginatorTrait, QueryFilter,
};
use serde_json::{Value, json};
use tower::ServiceExt;

const MIN: i64 = 60_000;
const HOUR: i64 = 60 * MIN;
const DAY: i64 = 24 * HOUR;

fn uuid(n: u32) -> String {
    format!("00000000-0000-4000-8000-{n:012}")
}

/// Heartbeat `n`, for the `min` minutes up to `time`.
fn beat(n: u32, time: i64, min: i64) -> Value {
    json!({
        "report_id": uuid(n), "boot_id": "b1", "time": time, "duration_ms": min * MIN,
        "software_version": "1.0", "crashes": 0
    })
}

fn with(mut beat: Value, key: &str, v: Value) -> Value {
    beat[key] = v;
    beat
}

fn post(cid: &str, kind: &str, body: String) -> Request<Body> {
    Request::post(format!("/DEFAULT/diag/v1/{cid}/{kind}"))
        .body(Body::from(body))
        .unwrap()
}

/// Sends a heartbeat raptor accepts; returns its id.
async fn send(app: &Router, cid: &str, beat: Value) -> i64 {
    let r = post(cid, "heartbeats", beat.to_string());
    let resp = app.clone().oneshot(r).await.unwrap();
    assert_eq!(resp.status(), StatusCode::CREATED, "{beat}");
    body_json(resp).await["id"].as_i64().unwrap()
}

async fn crash(app: &Router, cid: &str, time: i64) {
    let manifest = json!({"boot_id": "b1", "time": time, "program": "app"}).to_string();
    let parts: [(&str, &[u8]); 2] = [("manifest", manifest.as_bytes()), ("stacktrace", b"{}")];
    let r = multipart_parts(&format!("/DEFAULT/diag/v1/{cid}/crashes"), None, &parts);
    assert_eq!(status(app, r).await, StatusCode::CREATED);
}

async fn reboot(app: &Router, cid: &str, reason: &str, time: i64) {
    let body = json!({"reason": reason, "boot_id": "b1", "time": time}).to_string();
    let r = post(cid, "reboots", body);
    assert_eq!(status(app, r).await, StatusCode::CREATED);
}

async fn last_version(st: &AppState) -> i64 {
    let rows = target_uptime::Entity::find().all(&st.db).await.unwrap();
    rows.iter().map(|r| r.version + 1).sum()
}

/// Polls until the contact is tracked: raptor gives up on that, by design, when
/// a loaded test database takes over a quarter of a second.
async fn poll(app: &Router, st: &AppState, cid: &str) {
    let before = last_version(st).await;
    for _ in 0..20 {
        let r = ddi_get(&format!("/DEFAULT/controller/v1/{cid}"));
        assert_eq!(status(app, r).await, StatusCode::OK);
        if last_version(st).await > before {
            return;
        }
    }
    panic!("no poll was tracked");
}

/// Lets `min` minutes pass, by moving everything raptor knows into the past.
async fn pass(st: &AppState, min: i64) {
    use {crash_report::Column as C, heartbeat::Column as H};
    use {reboot_report::Column as R, target_uptime::Column as U};
    let ms = min * MIN;
    for r in target_uptime::Entity::find().all(&st.db).await.unwrap() {
        let spans: Vec<(i64, i64)> = serde_json::from_str(&r.counted).unwrap();
        let spans: Vec<_> = spans.iter().map(|(a, b)| (a - ms, b - ms)).collect();
        target_uptime::Entity::update_many()
            .col_expr(U::LastContact, Expr::value(r.last_contact - ms))
            .col_expr(U::MeasuredUntil, Expr::value(r.measured_until - ms))
            .col_expr(U::Counted, Expr::value(json!(spans).to_string()))
            .filter(U::Id.eq(r.id))
            .exec(&st.db)
            .await
            .unwrap();
    }
    heartbeat::Entity::update_many()
        .col_expr(H::OccurredAt, H::OccurredAt.into_expr().sub(ms))
        .col_expr(H::CreatedAt, H::CreatedAt.into_expr().sub(ms))
        .exec(&st.db)
        .await
        .unwrap();
    crash_report::Entity::update_many()
        .col_expr(C::OccurredAt, C::OccurredAt.into_expr().sub(ms))
        .col_expr(C::CreatedAt, C::CreatedAt.into_expr().sub(ms))
        .exec(&st.db)
        .await
        .unwrap();
    reboot_report::Entity::update_many()
        .col_expr(R::OccurredAt, R::OccurredAt.into_expr().sub(ms))
        .col_expr(R::CreatedAt, R::CreatedAt.into_expr().sub(ms))
        .exec(&st.db)
        .await
        .unwrap();
}

/// `min` minutes with a poll every 10.
async fn poll_for(app: &Router, st: &AppState, cid: &str, min: i64) {
    for _ in 0..min / 10 {
        pass(st, 10).await;
        poll(app, st, cid).await;
    }
}

async fn health(app: &Router, ds: i64) -> Value {
    let uri = format!("/rest/v1/distributionsets/{ds}/health");
    let resp = app.clone().oneshot(req("GET", &uri, None)).await.unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    body_json(resp).await
}

/// Checks a set's measured, estimated and crash-free minutes, within the few
/// seconds a test takes.
async fn assert_health(app: &Router, ds: i64, measured: f64, estimated: f64, free: f64) {
    let v = health(app, ds).await;
    for (key, want) in [
        ("measuredHours", measured),
        ("estimatedHours", estimated),
        ("operationalHours", measured + estimated),
        ("crashFreeHours", free),
    ] {
        let got = v[key].as_f64().unwrap() * 60.0;
        assert!((got - want).abs() < 1.0, "{key}: {got} min, want {want}");
    }
}

/// A target with a set installed; returns the set.
async fn device(app: &Router, st: &AppState, cid: &str) -> i64 {
    create_target(app, cid).await;
    let ds = create_ds(app, cid).await;
    set_installed(st, cid, ds).await;
    ds
}

#[tokio::test]
async fn heartbeats_are_stored_and_listed() {
    let (app, st) = setup_diagnostics(|_| {}).await;
    let ds = device(&app, &st, "dev-1").await;
    let now = now_ms();
    let full = json!({
        "report_id": uuid(1), "boot_id": "b1", "time": now, "software_version": "1.0",
        "duration_ms": HOUR, "uptime_ms": DAY, "crashes": 2,
        "metrics": {"memory_used_pct": 41.5, "failed_units": 0}, "added_later": true
    });
    let id = send(&app, "dev-1", full).await;
    let mut least = beat(2, now - HOUR, 30);
    least.as_object_mut().unwrap().remove("software_version");
    send(&app, "dev-1", least).await;

    let list = async |q: &str| {
        let uri = format!("/rest/v1/targets/dev-1/heartbeats{q}");
        let resp = app.clone().oneshot(req("GET", &uri, None)).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK, "{q}");
        body_json(resp).await
    };
    let v = list("?q=crashes=gt=0").await;
    assert_eq!((&v["total"], &v["size"]), (&json!(1), &json!(1)));
    let mut row = v["content"][0].clone();
    assert!(row["createdAt"].as_i64().unwrap() >= now);
    row.as_object_mut().unwrap().remove("createdAt");
    let want = json!({
        "id": id, "bootId": "b1", "time": now, "durationMs": HOUR, "uptimeMs": DAY,
        "softwareVersion": "1.0", "distributionSetId": ds, "crashes": 2,
        "metrics": {"memory_used_pct": 41.5, "failed_units": 0.0}
    });
    assert_eq!(row, want);

    let v = list("?limit=1").await;
    assert_eq!((&v["total"], &v["size"]), (&json!(2), &json!(1)));
    let newest = &v["content"][0];
    assert_eq!(newest["durationMs"], 30 * MIN);
    assert_eq!(newest["metrics"], json!({}));
    assert!(newest.get("softwareVersion").is_none() && newest.get("uptimeMs").is_none());
    let bad = req(
        "GET",
        "/rest/v1/targets/dev-1/heartbeats?q=metrics==1",
        None,
    );
    assert_eq!(status(&app, bad).await, StatusCode::BAD_REQUEST);
    let gone = req("GET", "/rest/v1/targets/nobody/heartbeats", None);
    assert_eq!(status(&app, gone).await, StatusCode::NOT_FOUND);
}

/// From polls to heartbeats, back once they stop, and then the ones that were
/// held up: the total never passes the time that went by.
#[tokio::test]
async fn switching_between_polls_and_heartbeats_counts_time_once() {
    let (app, st) = setup_diagnostics(|_| {}).await;
    let ds = device(&app, &st, "dev-1").await;
    poll(&app, &st, "dev-1").await;
    poll_for(&app, &st, "dev-1", 30).await;
    assert_health(&app, ds, 0.0, 30.0, 30.0).await;

    // The agent starts: an hour, of which polls counted the last 30 minutes.
    send(&app, "dev-1", beat(1, now_ms(), 60)).await;
    assert_health(&app, ds, 30.0, 30.0, 60.0).await;

    // Polls go on and count for nothing.
    poll_for(&app, &st, "dev-1", 60).await;
    assert_health(&app, ds, 30.0, 30.0, 60.0).await;
    send(&app, "dev-1", beat(2, now_ms(), 60)).await;
    assert_health(&app, ds, 90.0, 30.0, 120.0).await;

    // Three hours without a heartbeat, and polls count again.
    poll_for(&app, &st, "dev-1", 170).await;
    assert_health(&app, ds, 90.0, 30.0, 120.0).await;
    poll_for(&app, &st, "dev-1", 70).await;
    assert_health(&app, ds, 90.0, 100.0, 190.0).await;

    // The four that were held up add the 170 minutes nobody counted. That makes
    // six hours, which is what went by.
    let now = now_ms();
    for i in 0..4 {
        send(&app, "dev-1", beat(3 + i, now - i64::from(i) * HOUR, 60)).await;
    }
    assert_health(&app, ds, 260.0, 100.0, 360.0).await;
    // Heartbeats are back, so polls are out again.
    poll_for(&app, &st, "dev-1", 30).await;
    assert_health(&app, ds, 260.0, 100.0, 360.0).await;
}

#[tokio::test]
async fn a_repeated_or_overlapping_heartbeat_adds_nothing() {
    let (app, st) = setup_diagnostics(|_| {}).await;
    let ds = device(&app, &st, "dev-1").await;
    let now = now_ms();
    let first = beat(1, now, 60);
    let id = send(&app, "dev-1", first.clone()).await;
    assert_eq!(send(&app, "dev-1", first.clone()).await, id);
    // An id used again for something else.
    assert_eq!(send(&app, "dev-1", beat(1, now - DAY, 60)).await, id);
    let upper = with(first, "report_id", json!(uuid(1).to_uppercase()));
    assert_eq!(send(&app, "dev-1", upper).await, id);
    assert_health(&app, ds, 60.0, 0.0, 60.0).await;

    // Another id: only the 15 minutes before the first interval are new.
    assert_ne!(send(&app, "dev-1", beat(2, now - 15 * MIN, 60)).await, id);
    assert_health(&app, ds, 75.0, 0.0, 75.0).await;

    // Another target's ids are its own.
    let other = device(&app, &st, "dev-2").await;
    send(&app, "dev-2", beat(1, now, 60)).await;
    assert_health(&app, other, 60.0, 0.0, 60.0).await;
}

/// Racing requests: repeats of one heartbeat, overlapping ones, polls and a
/// crash inside the interval.
#[tokio::test]
async fn simultaneous_requests_count_time_once() {
    let (app, st) = setup_diagnostics(|_| {}).await;
    let ds = device(&app, &st, "dev-1").await;
    poll(&app, &st, "dev-1").await;
    for round in 1..=3u32 {
        pass(&st, 60).await;
        let (now, n) = (now_ms(), round * 10);
        let raw_poll = || status(&app, ddi_get("/DEFAULT/controller/v1/dev-1"));
        let (a, b, _, _, _, p, q) = tokio::join!(
            send(&app, "dev-1", beat(n, now, 60)),
            send(&app, "dev-1", beat(n, now, 60)),
            send(&app, "dev-1", beat(n + 1, now, 60)),
            send(&app, "dev-1", beat(n + 2, now - 20 * MIN, 40)),
            crash(&app, "dev-1", now - 30 * MIN),
            raw_poll(),
            raw_poll(),
        );
        assert_eq!(a, b);
        assert_eq!((p, q), (StatusCode::OK, StatusCode::OK));
        let v = health(&app, ds).await;
        assert_eq!(v["crashCount"], round);
        let up = v["measuredHours"].as_f64().unwrap() * 60.0;
        assert!((up - 60.0 * f64::from(round)).abs() < 1.0, "{v}");
        // All of it is in an interval with the crash, in any order of arrival.
        assert!(v["crashFreeHours"].as_f64().unwrap() * 60.0 < 1.0, "{v}");
        assert!(v["estimatedHours"].as_f64().unwrap() * 60.0 < 1.0, "{v}");
    }
}

/// The id is forgotten with the heartbeat, but not the time.
#[tokio::test]
async fn a_repeat_after_retention_adds_nothing() {
    let (app, st) = setup_diagnostics(|d| d.heartbeat_retention_days = 3).await;
    let ds = device(&app, &st, "dev-1").await;
    let time = now_ms();
    send(&app, "dev-1", beat(1, time, 60)).await;
    pass(&st, 4 * 24 * 60).await;
    let recent = send(&app, "dev-1", beat(2, now_ms(), 60)).await;

    assert_eq!(run_sweep(&st).await.unwrap().heartbeats, 1);
    let left = heartbeat::Entity::find().all(&st.db).await.unwrap();
    assert_eq!(left.iter().map(|h| h.id).collect::<Vec<_>>(), [recent]);
    assert_eq!(run_sweep(&st).await.unwrap(), Default::default());
    assert_health(&app, ds, 120.0, 0.0, 120.0).await;

    send(&app, "dev-1", beat(1, time - 4 * DAY, 60)).await;
    assert_eq!(heartbeat::Entity::find().count(&st.db).await.unwrap(), 2);
    assert_health(&app, ds, 120.0, 0.0, 120.0).await;
}

#[tokio::test]
async fn retention_0_keeps_heartbeats() {
    let (app, st) = setup_diagnostics(|d| d.heartbeat_retention_days = 0).await;
    device(&app, &st, "dev-1").await;
    send(&app, "dev-1", beat(1, now_ms(), 60)).await;
    pass(&st, 400 * 24 * 60).await;
    assert_eq!(run_sweep(&st).await.unwrap(), Default::default());
}

/// A device offline for a day sends 24 heartbeats, from before it was updated.
#[tokio::test]
async fn heartbeats_a_day_late_count_for_the_set_they_ran() {
    let (app, st) = setup_diagnostics(|_| {}).await;
    let old = device(&app, &st, "dev-1").await;
    send(&app, "dev-1", beat(1, now_ms(), 60)).await;
    pass(&st, 25 * 60).await;
    let new = create_ds(&app, "new").await;
    distribution_set::ActiveModel {
        id: Set(new),
        version: Set("2.0".into()),
        ..Default::default()
    }
    .update(&st.db)
    .await
    .unwrap();

    // The update is running but not reported yet.
    assign(&app, "dev-1", new).await;
    let now = now_ms();
    let v2 = |b| with(b, "software_version", json!("2.0"));
    send(&app, "dev-1", v2(beat(2, now, 60))).await;
    assert_health(&app, new, 60.0, 0.0, 60.0).await;

    set_installed(&st, "dev-1", new).await;
    // A poll or two gets in first.
    poll(&app, &st, "dev-1").await;
    for i in (0..24).rev() {
        let end = now - HOUR - i64::from(i) * HOUR;
        send(&app, "dev-1", beat(10 + i, end, 60)).await;
    }
    assert_health(&app, old, 25.0 * 60.0, 0.0, 25.0 * 60.0).await;
    assert_health(&app, new, 60.0, 0.0, 60.0).await;
    // A version nobody knows goes to the installed set.
    pass(&st, 60).await;
    let odd = with(beat(3, now_ms(), 60), "software_version", json!("?"));
    send(&app, "dev-1", odd).await;
    assert_health(&app, new, 120.0, 0.0, 120.0).await;
}

#[tokio::test]
async fn a_mixed_fleet_reports_both_shares() {
    let (app, st) = setup_diagnostics(|_| {}).await;
    let ds = device(&app, &st, "agent").await;
    create_target(&app, "plain").await;
    set_installed(&st, "plain", ds).await;
    for cid in ["agent", "plain"] {
        poll(&app, &st, cid).await;
    }
    send(&app, "agent", beat(1, now_ms(), 60)).await;
    for _ in 0..6 {
        pass(&st, 10).await;
        for cid in ["agent", "plain"] {
            poll(&app, &st, cid).await;
        }
    }
    send(
        &app,
        "agent",
        with(beat(2, now_ms(), 60), "crashes", json!(3)),
    )
    .await;
    assert_health(&app, ds, 120.0, 60.0, 120.0).await;
    let v = health(&app, ds).await;
    // Crashes are counted from reports alone.
    assert_eq!(
        (&v["crashCount"], &v["affectedTargets"]),
        (&json!(0), &json!(0))
    );
}

#[tokio::test]
async fn a_failure_spoils_the_interval_it_happened_in() {
    let (app, st) = setup_diagnostics(|_| {}).await;
    let ds = device(&app, &st, "dev-1").await;
    let now = now_ms();
    for i in 0..4 {
        send(&app, "dev-1", beat(i, now - i64::from(i) * HOUR, 60)).await;
    }
    // Both arrive late, for the interval from three to two hours ago.
    crash(&app, "dev-1", now - 150 * MIN).await;
    assert_health(&app, ds, 240.0, 0.0, 180.0).await;
    reboot(&app, "dev-1", "kernel_panic", now - 140 * MIN).await;
    assert_health(&app, ds, 240.0, 0.0, 180.0).await;
    // Where two intervals meet, it is in the later one.
    reboot(&app, "dev-1", "hardware_watchdog", now - HOUR).await;
    assert_health(&app, ds, 240.0, 0.0, 120.0).await;
    reboot(&app, "dev-1", "firmware_update", now - 200 * MIN).await;
    assert_health(&app, ds, 240.0, 0.0, 120.0).await;

    // The report first, then the heartbeat.
    reboot(&app, "dev-1", "kernel_panic", now - 270 * MIN).await;
    send(&app, "dev-1", beat(4, now - 4 * HOUR, 60)).await;
    assert_health(&app, ds, 300.0, 0.0, 120.0).await;
    let v = health(&app, ds).await;
    assert_eq!(
        (&v["crashCount"], &v["abnormalReboots"]),
        (&json!(1), &json!(3))
    );
}

/// Before NTP sync, a board without an RTC reports 1970 or the time it saved
/// last. The failure then counts where its report arrived, and only there.
#[tokio::test]
async fn a_failure_with_an_unusable_time_spoils_the_interval_it_arrived_in() {
    let (app, st) = setup_diagnostics(|_| {}).await;
    for (i, (kind, unset, wait)) in [
        // The report comes half an hour before the next heartbeat...
        ("crash", true, 30),
        ("crash", false, 30),
        ("reboot", true, 30),
        ("reboot", false, 30),
        // ...or right after one.
        ("crash", true, 0),
        ("crash", false, 0),
        ("reboot", true, 0),
        ("reboot", false, 0),
    ]
    .into_iter()
    .enumerate()
    {
        let cid = &format!("dev-{i}");
        let case = format!("{kind}, unset: {unset}, after {wait} min");
        let ds = device(&app, &st, cid).await;
        send(&app, cid, beat(1, now_ms(), 60)).await;
        pass(&st, wait).await;
        let time = if unset { HOUR } else { now_ms() - 2 * DAY };
        match kind {
            "crash" => crash(&app, cid, time).await,
            _ => reboot(&app, cid, "hardware_watchdog", time).await,
        }
        pass(&st, 60 - wait).await;
        send(&app, cid, beat(2, now_ms(), 60)).await;
        println!("{case}");
        assert_health(&app, ds, 120.0, 0.0, 60.0).await;
        pass(&st, 60).await;
        send(&app, cid, beat(3, now_ms(), 60)).await;
        assert_health(&app, ds, 180.0, 0.0, 120.0).await;
    }
}

/// The heartbeat can be recorded between a report's arrival and its turn.
#[tokio::test]
async fn a_failure_finds_the_interval_it_arrived_in_already_there() {
    let (app, st) = setup_diagnostics(|_| {}).await;
    let ds = device(&app, &st, "dev-1").await;
    send(&app, "dev-1", beat(1, now_ms(), 60)).await;
    // As if the report had arrived 10 minutes before the heartbeat.
    pass(&st, -10).await;
    crash(&app, "dev-1", HOUR).await;
    assert_health(&app, ds, 60.0, 0.0, 0.0).await;
    reboot(&app, "dev-1", "kernel_panic", HOUR).await;
    assert_health(&app, ds, 60.0, 0.0, 0.0).await;
}

/// Until the heartbeat it belongs to is there, a late crash looks like one with
/// a wrong time.
#[tokio::test]
async fn a_late_crash_moves_to_its_own_interval() {
    let (app, st) = setup_diagnostics(|_| {}).await;
    let ds = device(&app, &st, "dev-1").await;
    crash(&app, "dev-1", now_ms() - 10 * HOUR).await;
    pass(&st, 60).await;
    let now = now_ms();
    send(&app, "dev-1", beat(1, now, 90)).await;
    assert_health(&app, ds, 90.0, 0.0, 0.0).await;
    // Not this one,
    send(&app, "dev-1", beat(2, now - 5 * HOUR, 30)).await;
    assert_health(&app, ds, 120.0, 0.0, 30.0).await;
    // but this one.
    send(&app, "dev-1", beat(3, now - 11 * HOUR + 10 * MIN, 20)).await;
    assert_health(&app, ds, 140.0, 0.0, 120.0).await;

    // An interval with another failure stays spoiled.
    let ds = device(&app, &st, "dev-2").await;
    crash(&app, "dev-2", now_ms() - 10 * HOUR).await;
    reboot(&app, "dev-2", "kernel_panic", HOUR).await;
    pass(&st, 60).await;
    let now = now_ms();
    send(&app, "dev-2", beat(1, now, 90)).await;
    send(&app, "dev-2", beat(3, now - 11 * HOUR + 10 * MIN, 20)).await;
    assert_health(&app, ds, 110.0, 0.0, 0.0).await;
}

/// The longest interval, as an agent may send first on a device that has been up
/// for long, must not hold up the estimate for days.
#[tokio::test]
async fn polls_count_again_hours_after_a_day_long_heartbeat() {
    let (app, st) = setup_diagnostics(|_| {}).await;
    let ds = device(&app, &st, "dev-1").await;
    let day = 24.0 * 60.0;
    send(&app, "dev-1", beat(1, now_ms(), 24 * 60)).await;
    pass(&st, 11 * 60).await;
    poll(&app, &st, "dev-1").await;
    poll_for(&app, &st, "dev-1", 50).await;
    assert_health(&app, ds, day, 0.0, day).await;
    poll_for(&app, &st, "dev-1", 70).await;
    // Including the 10 minutes before the first poll that counts.
    assert_health(&app, ds, day, 70.0, day + 70.0).await;
}

#[tokio::test]
async fn since_is_the_start_of_the_earliest_counted_heartbeat() {
    let (app, st) = setup_diagnostics(|_| {}).await;
    let ds = device(&app, &st, "dev-1").await;
    let since = async || health(&app, ds).await["since"].as_i64().unwrap();
    let now = now_ms();
    poll(&app, &st, "dev-1").await;
    assert!(since().await >= now);
    for i in 0..7 * 24 {
        send(&app, "dev-1", beat(i, now - i64::from(i) * HOUR, 60)).await;
    }
    assert_eq!(since().await, now - 7 * DAY);
    // Neither a later one, nor time that isn't counted.
    pass(&st, 60).await;
    send(&app, "dev-1", beat(200, now_ms(), 60)).await;
    send(&app, "dev-1", beat(201, HOUR, 60)).await;
    crash(&app, "dev-1", now - 20 * DAY).await;
    assert_eq!(since().await, now - 7 * DAY);
}

/// Without a usable time raptor can't tell what the interval overlaps.
#[tokio::test]
async fn a_heartbeat_from_an_unset_clock_leaves_the_estimate_alone() {
    let (app, st) = setup_diagnostics(|_| {}).await;
    let ds = device(&app, &st, "dev-1").await;
    // As the first thing raptor hears from the device.
    send(&app, "dev-1", beat(1, HOUR, 60)).await;
    poll(&app, &st, "dev-1").await;
    pass(&st, 10).await;
    send(&app, "dev-1", beat(2, 2 * HOUR, 60)).await;
    poll(&app, &st, "dev-1").await;
    assert_health(&app, ds, 0.0, 10.0, 10.0).await;
    assert_eq!(heartbeat::Entity::find().count(&st.db).await.unwrap(), 2);
    // A clock that is ahead can't count time that hasn't been.
    for i in 0..3 {
        send(&app, "dev-1", beat(3 + i, now_ms() + 365 * DAY, 60)).await;
    }
    assert_health(&app, ds, 50.0, 10.0, 60.0).await;
}

#[tokio::test]
async fn the_hourly_limit_asks_to_wait_and_lets_repeats_through() {
    let (app, st) = setup_diagnostics(|d| d.max_heartbeats_per_hour = 2).await;
    let ds = device(&app, &st, "dev-1").await;
    device(&app, &st, "dev-2").await;
    let now = now_ms();
    let id = send(&app, "dev-1", beat(1, now, 60)).await;
    pass(&st, 50).await;
    let now = now_ms();
    send(&app, "dev-1", beat(2, now, 10)).await;
    let third = beat(3, now - 2 * HOUR, 60);
    let over = post("dev-1", "heartbeats", third.to_string());
    let resp = app.clone().oneshot(over).await.unwrap();
    assert_eq!(resp.status(), StatusCode::TOO_MANY_REQUESTS);
    let wait = resp.headers()[header::RETRY_AFTER].to_str().unwrap();
    let wait: i64 = wait.parse().unwrap();
    assert!((570..=600).contains(&wait), "{wait}");
    let v = body_json(resp).await;
    assert_eq!(v["errorCode"], "hawkbit.server.error.quota.tooManyEntries");
    assert_health(&app, ds, 70.0, 0.0, 70.0).await;

    assert_eq!(send(&app, "dev-1", beat(1, now, 60)).await, id);
    send(&app, "dev-2", beat(1, now, 60)).await;
    pass(&st, 11).await;
    send(&app, "dev-1", third).await;
}

/// The default lets a device catch up on days, and `0` is no limit.
#[tokio::test]
async fn a_long_offline_device_catches_up() {
    let (app, st) = setup_diagnostics(|_| {}).await;
    let ds = device(&app, &st, "dev-1").await;
    let now = now_ms();
    for i in 0..7 * 24 {
        send(&app, "dev-1", beat(i, now - i64::from(i) * HOUR, 60)).await;
    }
    let week = 7.0 * 24.0 * 60.0;
    assert_health(&app, ds, week, 0.0, week).await;
}

#[tokio::test]
async fn a_bad_heartbeat_is_400_and_stores_nothing() {
    let (app, st) = setup_diagnostics(|_| {}).await;
    device(&app, &st, "dev-1").await;
    let good = beat(1, now_ms(), 60);
    let many: serde_json::Map<_, _> = (0..33).map(|i| (format!("m{i}"), json!(i))).collect();
    let mut bodies = vec!["".to_string(), "[]".into(), "{".into()];
    for (key, v) in [
        ("report_id", json!("7")),
        ("duration_ms", json!(-1)),
        ("duration_ms", json!(DAY + 1)),
        ("metrics", json!(many)),
        ("metrics", json!({"x".repeat(65): 1})),
        ("metrics", json!({"a": "NaN"})),
    ] {
        bodies.push(with(good.clone(), key, v).to_string());
    }
    for key in ["report_id", "boot_id", "time", "duration_ms", "crashes"] {
        let mut b = good.clone();
        b.as_object_mut().unwrap().remove(key);
        bodies.push(b.to_string());
    }
    for number in ["NaN", "Infinity", "1e999"] {
        let b = with(good.clone(), "metrics", json!({"a": 7})).to_string();
        bodies.push(b.replace("\"a\":7", &format!("\"a\":{number}")));
    }
    for b in bodies {
        let r = post("dev-1", "heartbeats", b.clone());
        assert_eq!(status(&app, r).await, StatusCode::BAD_REQUEST, "{b}");
    }
    let r = post("nobody", "heartbeats", good.to_string());
    assert_eq!(status(&app, r).await, StatusCode::NOT_FOUND);
    assert_eq!(heartbeat::Entity::find().count(&st.db).await.unwrap(), 0);
    assert_eq!(ds_health::Entity::find().count(&st.db).await.unwrap(), 0);
}

#[tokio::test]
async fn without_diagnostics_there_is_no_route_but_still_a_list() {
    let (app, st) = setup().await;
    device(&app, &st, "dev-1").await;
    let r = post("dev-1", "heartbeats", beat(1, now_ms(), 60).to_string());
    assert_eq!(status(&app, r).await, StatusCode::NOT_FOUND);
    let list = req("GET", "/rest/v1/targets/dev-1/heartbeats", None);
    let resp = app.clone().oneshot(list).await.unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(body_json(resp).await["total"], 0);
}

#[tokio::test]
async fn deleting_a_set_or_target_takes_its_heartbeats_along() {
    let (app, st) = setup_diagnostics(|_| {}).await;
    let ds = device(&app, &st, "dev-1").await;
    let now = now_ms();
    send(&app, "dev-1", beat(1, now, 60)).await;
    let del = req("DELETE", &format!("/rest/v1/distributionsets/{ds}"), None);
    assert!(status(&app, del).await.is_success());
    let rows = heartbeat::Entity::find().all(&st.db).await.unwrap();
    assert_eq!((rows.len(), rows[0].ds_id), (1, None));
    // Nor does a late crash bring the set's health back.
    crash(&app, "dev-1", now - MIN).await;
    assert_eq!(ds_health::Entity::find().all(&st.db).await.unwrap(), []);

    let del = req("DELETE", "/rest/v1/targets/dev-1", None);
    assert_eq!(status(&app, del).await, StatusCode::OK);
    assert_eq!(heartbeat::Entity::find().count(&st.db).await.unwrap(), 0);
}
