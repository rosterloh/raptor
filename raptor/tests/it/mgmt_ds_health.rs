//! `/rest/v1/distributionsets/{id}/health` (#192) and
//! `/rest/v1/targets/{cid}/health` (#294), and what the uptime tracking behind it may and may not do to a device's poll.

use crate::common::{
    self, assign, body_json, create_ds, create_target, ddi_get, fake_core, post_crash, req,
    set_installed, setup_diagnostics, status, stop_clock,
};
use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode};
use migration::{Migrator, MigratorTrait};
use raptor::entity::{crash_report, reboot_report, target_uptime};
use raptor::state::AppState;
use sea_orm::sea_query::{Expr, ExprTrait};
use sea_orm::{ColumnTrait, ConnectionTrait, EntityTrait};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
use tower::ServiceExt;

const MIN_MS: i64 = 60_000;
const HOUR_MS: i64 = 60 * MIN_MS;

async fn poll(app: &Router, cid: &str) -> StatusCode {
    status(app, ddi_get(&format!("/DEFAULT/controller/v1/{cid}"))).await
}

async fn health(app: &Router, ds: i64) -> Value {
    get(app, &format!("/rest/v1/distributionsets/{ds}/health")).await
}

async fn target_health(app: &Router, cid: &str) -> Value {
    get(app, &format!("/rest/v1/targets/{cid}/health")).await
}

async fn get(app: &Router, uri: &str) -> Value {
    let resp = app.clone().oneshot(req("GET", uri, None)).await.unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    body_json(resp).await
}

/// Moves every target's last contact `min` minutes into the past.
async fn rewind(st: &AppState, min: i64) {
    use target_uptime::Column as U;
    target_uptime::Entity::update_many()
        .col_expr(U::LastContact, U::LastContact.into_expr().sub(min * MIN_MS))
        .exec(&st.db)
        .await
        .unwrap();
}

/// `hours` in minutes, within the few seconds a test takes.
fn assert_minutes(v: &Value, hours: &str, want: f64) {
    let got = v[hours].as_f64().unwrap() * 60.0;
    assert!((got - want).abs() < 0.5, "{hours}: {got} min, want {want}");
}

async fn reboot(app: &Router, cid: &str, reason: &str) {
    let body = json!({"reason": reason, "boot_id": "b", "time": 5}).to_string();
    let r = Request::post(format!("/DEFAULT/diag/v1/{cid}/reboots"))
        .body(Body::from(body))
        .unwrap();
    assert_eq!(status(app, r).await, StatusCode::CREATED);
}

/// A target on a new set, polled once so its uptime is running.
async fn running(app: &Router, st: &AppState, cid: &str) -> i64 {
    create_target(app, cid).await;
    let ds = create_ds(app, cid).await;
    set_installed(st, cid, ds).await;
    assert_eq!(poll(app, cid).await, StatusCode::OK);
    ds
}

#[tokio::test]
async fn counts_polled_time_and_no_percentage_before_it() {
    let _stopped = stop_clock();
    let (app, st) = setup_diagnostics(|_| {}).await;
    let ds = create_ds(&app, "idle").await;
    let empty = json!({
        "crashCount": 0, "abnormalReboots": 0, "affectedTargets": 0,
        "operationalHours": 0.0, "crashFreeHours": 0.0,
        "measuredHours": 0.0, "estimatedHours": 0.0
    });
    assert_eq!(health(&app, ds).await, empty);
    let gone = req("GET", "/rest/v1/distributionsets/9999/health", None);
    assert_eq!(status(&app, gone).await, StatusCode::NOT_FOUND);

    let ds = running(&app, &st, "dev-1").await;
    let v = health(&app, ds).await;
    assert!(v["since"].as_i64().unwrap() > 0);
    assert!(v.get("crashFreePercent").is_none(), "{v}");

    // The default interval is 5 minutes: 14 is within three, 16 is not.
    rewind(&st, 14).await;
    poll(&app, "dev-1").await;
    rewind(&st, 16).await;
    poll(&app, "dev-1").await;
    let v = health(&app, ds).await;
    assert_minutes(&v, "operationalHours", 14.0);
    assert_minutes(&v, "crashFreeHours", 14.0);
    assert_eq!(v["crashFreePercent"], 100.0);
}

#[tokio::test]
async fn crashes_and_abnormal_reboots_spoil_the_hour() {
    let _stopped = stop_clock();
    let (app, st) = setup_diagnostics(|_| {}).await;
    let ds = running(&app, &st, "dev-1").await;
    rewind(&st, 10).await;
    post_crash(&app, "dev-1", "app", &fake_core("a"), None).await;
    let this_hour = (raptor::util::now_ms() % HOUR_MS) as f64 / MIN_MS as f64;
    let free = 10.0 - this_hour.min(10.0);

    let v = health(&app, ds).await;
    assert_eq!(
        (&v["crashCount"], &v["affectedTargets"]),
        (&json!(1), &json!(1))
    );
    assert_eq!(v["abnormalReboots"], 0);
    assert_minutes(&v, "operationalHours", 10.0);
    assert_minutes(&v, "crashFreeHours", free);

    // Same hour, so no second deduction; an ordinary reboot is no fault.
    reboot(&app, "dev-1", "kernel_panic").await;
    reboot(&app, "dev-1", "power_on").await;
    let v = health(&app, ds).await;
    assert_eq!(
        (&v["crashCount"], &v["abnormalReboots"]),
        (&json!(1), &json!(1))
    );
    assert_eq!(v["affectedTargets"], 1);
    assert_minutes(&v, "crashFreeHours", free);
}

#[tokio::test]
async fn a_targets_health_without_reports_or_an_installed_set() {
    let _stopped = stop_clock();
    let (app, _) = setup_diagnostics(|_| {}).await;
    create_target(&app, "dev-1").await;
    let empty = json!({
        "crashCount": 0, "abnormalReboots": 0,
        "operationalHours": 0.0, "crashFreeHours": 0.0,
        "measuredHours": 0.0, "estimatedHours": 0.0
    });
    assert_eq!(target_health(&app, "dev-1").await, empty);
    let gone = req("GET", "/rest/v1/targets/ghost/health", None);
    assert_eq!(status(&app, gone).await, StatusCode::NOT_FOUND);

    // Reports count for no set, but are still the latest.
    let before = raptor::util::now_ms();
    post_crash(&app, "dev-1", "app", &fake_core("a"), None).await;
    reboot(&app, "dev-1", "kernel_panic").await;
    let mut v = target_health(&app, "dev-1").await;
    let fields = v.as_object_mut().unwrap();
    assert!(fields.remove("lastCrashAt").unwrap().as_i64().unwrap() >= before);
    assert_eq!(
        fields.remove("lastReboot").unwrap()["reason"],
        "kernel_panic"
    );
    assert_eq!(v, empty);
}

/// The counts are one target's on its installed set, the latest reports its
/// own on any set.
#[tokio::test]
async fn a_targets_health_restarts_with_its_set() {
    let _stopped = stop_clock();
    let (app, st) = setup_diagnostics(|_| {}).await;
    let old = running(&app, &st, "dev-1").await;
    create_target(&app, "dev-2").await;
    set_installed(&st, "dev-2", old).await;
    poll(&app, "dev-2").await;
    rewind(&st, 10).await;
    poll(&app, "dev-2").await;
    post_crash(&app, "dev-1", "app", &fake_core("a"), None).await;
    reboot(&app, "dev-1", "kernel_panic").await;
    reboot(&app, "dev-1", "power_on").await;

    let v = target_health(&app, "dev-1").await;
    assert_eq!(
        (&v["crashCount"], &v["abnormalReboots"]),
        (&json!(1), &json!(1))
    );
    assert_minutes(&v, "operationalHours", 10.0);
    assert_minutes(&v, "estimatedHours", 10.0);
    assert!(v["crashFreePercent"].as_f64().unwrap() < 100.0);
    assert!(v["since"].as_i64().unwrap() > 0);
    let reboots = get(&app, "/rest/v1/targets/dev-1/reboots").await;
    assert_eq!(v["lastReboot"], reboots["content"][0]);
    assert_eq!(v["lastReboot"]["reason"], "power_on");
    let crashes = get(&app, "/rest/v1/targets/dev-1/crashes").await;
    assert_eq!(v["lastCrashAt"], crashes["content"][0]["createdAt"]);
    let last = (v["lastReboot"].clone(), v["lastCrashAt"].clone());

    let other = target_health(&app, "dev-2").await;
    assert_eq!(other["crashCount"], 0);
    assert_eq!(other["crashFreePercent"], 100.0);
    assert!(other.get("lastReboot").is_none() && other.get("lastCrashAt").is_none());
    assert_minutes(&health(&app, old).await, "operationalHours", 20.0);

    let new = create_ds(&app, "new").await;
    set_installed(&st, "dev-1", new).await;
    poll(&app, "dev-1").await;
    let v = target_health(&app, "dev-1").await;
    assert_eq!(
        (&v["crashCount"], &v["abnormalReboots"]),
        (&json!(0), &json!(0))
    );
    assert_minutes(&v, "operationalHours", 0.0);
    assert!(v.get("crashFreePercent").is_none(), "{v}");
    assert_eq!((v["lastReboot"].clone(), v["lastCrashAt"].clone()), last);
}

#[tokio::test]
async fn a_targets_counts_outlive_its_reports() {
    let _stopped = stop_clock();
    let (app, st) = setup_diagnostics(|_| {}).await;
    running(&app, &st, "dev-1").await;
    post_crash(&app, "dev-1", "app", &fake_core("a"), None).await;
    reboot(&app, "dev-1", "kernel_panic").await;
    crash_report::Entity::update_many()
        .col_expr(crash_report::Column::CreatedAt, Expr::value(1_i64))
        .exec(&st.db)
        .await
        .unwrap();
    reboot_report::Entity::update_many()
        .col_expr(reboot_report::Column::CreatedAt, Expr::value(1_i64))
        .exec(&st.db)
        .await
        .unwrap();
    raptor::domain::diagnostics::run_sweep(&st).await.unwrap();
    let v = target_health(&app, "dev-1").await;
    assert_eq!(
        (&v["crashCount"], &v["abnormalReboots"]),
        (&json!(1), &json!(1))
    );
    assert!(v.get("lastReboot").is_none() && v.get("lastCrashAt").is_none());
}

/// The success report ends the old set's uptime, not the poll after it.
#[tokio::test]
async fn installing_a_set_splits_the_interval() {
    let _stopped = stop_clock();
    let (app, st) = setup_diagnostics(|_| {}).await;
    let old = running(&app, &st, "dev-1").await;
    let new = create_ds(&app, "new").await;
    let action = assign(&app, "dev-1", new).await;
    rewind(&st, 10).await;
    let done = json!({"status": {"execution": "closed", "result": {"finished": "success"}}});
    let r = req(
        "POST",
        &format!("/DEFAULT/controller/v1/dev-1/deploymentBase/{action}/feedback"),
        Some(done),
    );
    assert_eq!(status(&app, r).await, StatusCode::OK);
    rewind(&st, 4).await;
    poll(&app, "dev-1").await;
    assert_minutes(&health(&app, old).await, "operationalHours", 10.0);
    assert_minutes(&health(&app, new).await, "operationalHours", 4.0);
}

#[tokio::test]
async fn deleting_a_target_or_set_deletes_its_health() {
    let _stopped = stop_clock();
    let (app, st) = setup_diagnostics(|_| {}).await;
    let ds = running(&app, &st, "dev-1").await;
    rewind(&st, 10).await;
    let del = req("DELETE", &format!("/rest/v1/distributionsets/{ds}"), None);
    assert!(status(&app, del).await.is_success());
    // The interval running on the deleted set is nobody's.
    assert_eq!(poll(&app, "dev-1").await, StatusCode::OK);
    let rows = raptor::entity::ds_health::Entity::find().all(&st.db).await;
    assert_eq!(rows.unwrap(), []);

    let ds = running(&app, &st, "dev-2").await;
    rewind(&st, 10).await;
    poll(&app, "dev-2").await;
    let del = req("DELETE", "/rest/v1/targets/dev-2", None);
    assert_eq!(status(&app, del).await, StatusCode::OK);
    assert_minutes(&health(&app, ds).await, "operationalHours", 0.0);
}

/// Contacts arriving together must not each credit the same interval.
#[tokio::test]
async fn simultaneous_contacts_credit_an_interval_once() {
    let _stopped = stop_clock();
    let (app, st) = setup_diagnostics(|_| {}).await;
    let ds = running(&app, &st, "dev-1").await;
    for round in 1..=5 {
        rewind(&st, 10).await;
        let (a, b) = tokio::join!(poll(&app, "dev-1"), poll(&app, "dev-1"));
        assert_eq!((a, b), (StatusCode::OK, StatusCode::OK));
        let v = health(&app, ds).await;
        assert_minutes(&v, "operationalHours", 10.0 * f64::from(round));
    }
    // A crash that loses the race is still counted.
    rewind(&st, 10).await;
    let core = fake_core("x");
    tokio::join!(
        poll(&app, "dev-1"),
        post_crash(&app, "dev-1", "app", &core, None)
    );
    let v = health(&app, ds).await;
    assert_minutes(&v, "operationalHours", 60.0);
    assert_eq!(v["crashCount"], 1);
}

/// The SQL one poll runs, with `[diagnostics]` on or off.
async fn poll_sql(enabled: bool) -> Vec<String> {
    let mut db = common::fresh_db().await;
    Migrator::up(&db, None).await.unwrap();
    let log = Arc::new(Mutex::new(Vec::new()));
    let sink = log.clone();
    db.set_metric_callback(move |i| sink.lock().unwrap().push(i.statement.sql.clone()));
    let (app, _) = common::app_on(db, |c| c.diagnostics.enabled = enabled);
    create_target(&app, "dev-1").await;
    poll(&app, "dev-1").await;
    log.lock().unwrap().clear();
    assert_eq!(poll(&app, "dev-1").await, StatusCode::OK);
    std::mem::take(&mut *log.lock().unwrap())
}

#[tokio::test]
async fn polling_does_no_extra_work_while_diagnostics_is_off() {
    let _stopped = stop_clock();
    let tracking = |s: &String| s.contains("target_uptime") || s.contains("ds_health");
    let off = poll_sql(false).await;
    assert!(!off.is_empty(), "the callback sees the poll's own queries");
    assert!(!off.iter().any(tracking), "{off:#?}");
    // Tracking is all that turning it on adds.
    let mut on = poll_sql(true).await;
    assert!(on.iter().any(tracking));
    on.retain(|s| !tracking(s));
    assert_eq!(on, off);
}

#[tokio::test]
async fn a_failing_tracking_write_fails_no_request() {
    let (app, st) = setup_diagnostics(|_| {}).await;
    running(&app, &st, "dev-1").await;
    st.db
        .execute_unprepared("DROP TABLE target_uptime")
        .await
        .unwrap();
    let resp = app
        .clone()
        .oneshot(ddi_get("/DEFAULT/controller/v1/dev-1"))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    assert!(body_json(resp).await["config"]["polling"]["sleep"].is_string());
    let r = req(
        "PUT",
        "/DEFAULT/controller/v1/dev-1/configData",
        Some(json!({"data": {"a": "b"}})),
    );
    assert_eq!(status(&app, r).await, StatusCode::OK);
    post_crash(&app, "dev-1", "app", &fake_core("a"), None).await;
    reboot(&app, "dev-1", "kernel_panic").await;
}

/// Postgres only: SQLite has no table lock that spares the poll's own update.
#[tokio::test]
async fn a_blocked_tracking_write_does_not_hold_up_the_poll() {
    use sea_orm::TransactionTrait;
    let (app, st) = setup_diagnostics(|_| {}).await;
    if st.db.get_database_backend() != sea_orm::DatabaseBackend::Postgres {
        return;
    }
    running(&app, &st, "dev-1").await;
    let lock = st.db.begin().await.unwrap();
    lock.execute_unprepared("LOCK TABLE target_uptime IN ACCESS EXCLUSIVE MODE")
        .await
        .unwrap();
    let started = std::time::Instant::now();
    assert_eq!(poll(&app, "dev-1").await, StatusCode::OK);
    assert!(started.elapsed() < std::time::Duration::from_secs(2));
    lock.rollback().await.unwrap();
}
