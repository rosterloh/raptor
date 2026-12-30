//! The device agent's uploader (`raptord/`) against a real server.

use crate::common::{create_target, req, setup_with, status};
use axum::Router;
use axum::body::Body;
use axum::extract::Request;
use axum::http::StatusCode;
use axum::middleware::{self, Next};
use axum::response::IntoResponse;
use raptor::config::Config;
use raptor::entity::{crash_report, reboot_report};
use raptor::state::AppState;
use raptord::config::Config as AgentConfig;
use raptord::spool::{Kind, Spool};
use raptord::status::Status;
use raptord::uploader::Uploader;
use sea_orm::sea_query::{Expr, ExprTrait};
use sea_orm::{EntityTrait, PaginatorTrait};
use serde_json::json;
use std::fs;
use std::io::Read;
use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime};
use tempfile::TempDir;
use tokio::net::TcpSocket;
use tokio::time::Instant;

/// A server that refuses connections until [`Server::start`], and a spool.
struct Rig {
    app: Router,
    st: AppState,
    socket: Option<TcpSocket>,
    addr: SocketAddr,
    dir: TempDir,
    spool: Spool,
}

impl Rig {
    async fn new(edit: impl FnOnce(&mut Config)) -> Self {
        let (app, st) = setup_with(|c| {
            c.diagnostics.enabled = true;
            edit(c);
        })
        .await;
        // Bound but not listening, so the port stays ours while offline.
        let socket = TcpSocket::new_v4().unwrap();
        socket.bind(([127, 0, 0, 1], 0).into()).unwrap();
        let addr = socket.local_addr().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let spool = agent_config(addr, &dir, "").spool;
        let spool = Spool::open(spool).unwrap();
        Self {
            app,
            st,
            socket: Some(socket),
            addr,
            dir,
            spool,
        }
    }

    fn start(&mut self) {
        let app = self.app.clone();
        self.start_with(app);
    }

    fn start_with(&mut self, app: Router) {
        let listener = self.socket.take().unwrap().listen(16).unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    }

    fn uploader(&self, extra: &str) -> Uploader {
        let cfg = agent_config(self.addr, &self.dir, extra);
        Uploader::new(cfg, self.spool.clone()).unwrap()
    }

    fn reboot(&self, boot: &str) {
        let body = json!({"reason": "kernel_panic", "boot_id": boot, "time": 5});
        self.spool
            .draft(Kind::Reboot)
            .unwrap()
            .commit(body)
            .unwrap();
    }

    fn crash(&self, core: impl Read) {
        let mut d = self.spool.draft(Kind::Crash).unwrap();
        d.coredump(core).unwrap();
        d.stacktrace(b"{}").unwrap();
        d.log(b"last words").unwrap();
        d.commit(json!({"boot_id": "b", "time": 5, "program": "app"}))
            .unwrap();
    }

    /// Makes every report look this old.
    fn age(&self, days: u64) {
        let then = SystemTime::now() - Duration::from_secs(days * 86_400);
        for e in self.spool.list().unwrap() {
            let f = fs::File::open(self.spool.path(&e).join("report.json")).unwrap();
            f.set_modified(then).unwrap();
        }
    }

    fn spooled(&self) -> usize {
        self.spool.list().unwrap().len()
    }

    async fn stored(&self) -> (u64, u64) {
        let crashes = crash_report::Entity::find().count(&self.st.db).await;
        let reboots = reboot_report::Entity::find().count(&self.st.db).await;
        (crashes.unwrap(), reboots.unwrap())
    }

    fn last_error(&self) -> String {
        let status = Status::load(self.dir.path());
        status.last_error.map_or(String::new(), |e| e.message)
    }
}

/// `extra` goes before the tables.
fn agent_config(addr: SocketAddr, dir: &TempDir, extra: &str) -> AgentConfig {
    AgentConfig::parse(&format!(
        "url = \"http://{addr}/\"\ncontroller_id = \"dev-1\"\n{extra}\n\
         [spool]\ndir = {:?}\nmin_free_bytes = 0\n\
         [upload]\ninitial_delay_secs = 0\ntimeout_secs = 5\n",
        dir.path()
    ))
    .unwrap()
}

/// Sends everything that is due at `now`; returns when the next one is.
async fn drive(up: &mut Uploader, now: Instant) -> Instant {
    loop {
        let next = up.step(now).await;
        if next > now {
            return next;
        }
    }
}

/// Drives until the last error has `text`. raptor refuses a large core while it is
/// still being sent, and then the answer can get lost in the broken connection;
/// a retry finds out. The server needs its own thread for this: on a shared one
/// every retry runs into the same timing.
async fn drive_to_error(rig: &Rig, up: &mut Uploader, mut now: Instant, text: &str) -> Instant {
    for _ in 0..30 {
        let next = drive(up, now).await;
        if rig.last_error().contains(text) {
            break;
        }
        now = next;
    }
    assert!(rig.last_error().contains(text), "{}", rig.last_error());
    now
}

/// Does not compress, so the server answers long before it has all of it.
fn noise(len: u64) -> impl Read {
    fs::File::open("/dev/urandom").unwrap().take(len)
}

#[tokio::test]
async fn reports_written_offline_arrive_once_online() {
    let mut rig = Rig::new(|_| {}).await;
    create_target(&rig.app, "dev-1").await;
    rig.reboot("b1");
    rig.crash(&b"core"[..]);
    let mut up = rig.uploader("");
    let next = drive(&mut up, Instant::now()).await;
    assert_eq!(rig.spooled(), 2);
    assert!(
        rig.last_error().contains("not sent"),
        "{}",
        rig.last_error()
    );

    rig.start();
    rig.reboot("b2");
    drive(&mut up, next).await;
    assert_eq!((rig.spooled(), rig.stored().await), (0, (1, 2)));
    let crash = crash_report::Entity::find().one(&rig.st.db).await.unwrap();
    let crash = crash.unwrap();
    assert!(crash.stacktrace_sha256.is_some() && crash.log_sha256.is_some());
    assert!(Status::load(rig.dir.path()).last_upload.is_some());
}

#[tokio::test]
async fn the_first_upload_waits_a_random_time() {
    let mut rig = Rig::new(|_| {}).await;
    create_target(&rig.app, "dev-1").await;
    rig.start();
    rig.reboot("b1");
    let mut cfg = agent_config(rig.addr, &rig.dir, "");
    cfg.upload.initial_delay_secs = 1_000_000;
    let now = Instant::now();
    let mut up = Uploader::new(cfg, rig.spool.clone()).unwrap();
    // One in 100 million that the delay is too short for this.
    assert!(drive(&mut up, now + Duration::from_millis(10)).await > now);
    assert_eq!(rig.spooled(), 1);
    drive(&mut up, now + Duration::from_secs(1_000_001)).await;
    assert_eq!(rig.spooled(), 0);
}

#[tokio::test]
async fn a_report_whose_answer_was_lost_is_stored_once() {
    let mut rig = Rig::new(|_| {}).await;
    create_target(&rig.app, "dev-1").await;
    let lost = Arc::new(AtomicBool::new(false));
    let app = rig
        .app
        .clone()
        .layer(middleware::from_fn(move |request: Request, next: Next| {
            let lost = lost.clone();
            async move {
                let response = next.run(request).await;
                if !lost.swap(true, Ordering::SeqCst) {
                    std::future::pending::<()>().await;
                }
                response
            }
        }));
    rig.start_with(app);
    rig.crash(&b"core"[..]);
    let mut cfg = agent_config(rig.addr, &rig.dir, "");
    cfg.upload.timeout_secs = 1;
    let mut up = Uploader::new(cfg, rig.spool.clone()).unwrap();
    drive(&mut up, Instant::now()).await;
    assert_eq!((rig.spooled(), rig.stored().await.0), (1, 1));

    // Also when raptord restarted in between.
    drive(&mut rig.uploader(""), Instant::now()).await;
    assert_eq!((rig.spooled(), rig.stored().await.0), (0, 1));
    assert!(rig.last_error().contains("not sent"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_hourly_limit_holds_back_crashes_only() {
    let mut rig = Rig::new(|c| c.diagnostics.max_crashes_per_hour = 1).await;
    create_target(&rig.app, "dev-1").await;
    rig.start();
    rig.crash(&b"first"[..]);
    let mut up = rig.uploader("");
    let now = Instant::now();
    drive(&mut up, now).await;
    assert_eq!(rig.stored().await, (1, 0));

    // Large, so that raptor refuses it without reading it all.
    rig.crash(noise(2 << 20));
    let now = drive_to_error(&rig, &mut up, now, "429").await;
    rig.crash(&b"third"[..]);
    rig.reboot("b1");
    let next = drive(&mut up, now).await;
    assert_eq!((rig.spooled(), rig.stored().await), (2, (1, 1)));
    let wait = (next - now).as_secs();
    assert!(
        (3500..=3610).contains(&wait),
        "{wait}: {}",
        rig.last_error()
    );

    let past = Expr::col(crash_report::Column::CreatedAt).sub(3_600_000);
    crash_report::Entity::update_many()
        .col_expr(crash_report::Column::CreatedAt, past)
        .exec(&rig.st.db)
        .await
        .unwrap();
    drive(&mut up, next - Duration::from_secs(60)).await;
    assert_eq!(rig.stored().await.0, 1, "sent before Retry-After");
    // `next` can be a moment early: it is never more than an hour ahead.
    drive(&mut up, next + Duration::from_secs(5)).await;
    assert_eq!((rig.spooled(), rig.stored().await.0), (1, 2));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn reports_raptor_will_never_take_are_dropped() {
    let mut rig = Rig::new(|c| c.diagnostics.max_attachment_size = 64 * 1024).await;
    create_target(&rig.app, "dev-1").await;
    rig.start();
    rig.crash(noise(2 << 20));
    let mut up = rig.uploader("");
    let now = drive_to_error(&rig, &mut up, Instant::now(), "429").await;
    assert_eq!((rig.spooled(), rig.stored().await), (0, (0, 0)));

    let body = json!({"reason": "no such reason", "boot_id": "b", "time": 5});
    rig.spool.draft(Kind::Reboot).unwrap().commit(body).unwrap();
    rig.reboot("good");
    drive(&mut up, now).await;
    assert_eq!((rig.spooled(), rig.stored().await), (0, (0, 1)));
    assert!(rig.last_error().contains("400"), "{}", rig.last_error());
}

#[tokio::test]
async fn wrong_credentials_and_an_unknown_target_keep_the_reports() {
    let mut rig = Rig::new(|c| c.ddi.anonymous = false).await;
    rig.start();
    rig.reboot("b1");
    rig.reboot("b2");

    // The gateway token is right, but nobody registered the device yet.
    let mut gateway = rig.uploader("gateway_token = \"gw-token\"");
    let next = drive(&mut gateway, Instant::now()).await;
    assert!(rig.last_error().contains("404"), "{}", rig.last_error());
    let target = json!([{"controllerId": "dev-1", "securityToken": "right"}]);
    let created = status(&rig.app, req("POST", "/rest/v1/targets", Some(target))).await;
    assert_eq!(created, StatusCode::CREATED);

    let file = rig.dir.path().join("token");
    let mut up = rig.uploader(&format!("target_token_file = {file:?}"));
    let now = Instant::now();
    let after_missing = drive(&mut up, now).await;
    assert!(rig.last_error().contains("reading"), "{}", rig.last_error());
    fs::write(&file, "wrong\n").unwrap();
    let after_wrong = drive(&mut up, after_missing).await;
    assert!(rig.last_error().contains("401"), "{}", rig.last_error());
    assert_eq!((rig.spooled(), rig.stored().await.1), (2, 0));
    fs::write(&file, "right\n").unwrap();
    drive(&mut up, after_wrong).await;
    assert_eq!((rig.spooled(), rig.stored().await.1), (0, 2));

    rig.reboot("b3");
    drive(&mut gateway, next).await;
    assert_eq!((rig.spooled(), rig.stored().await.1), (0, 3));
}

#[tokio::test]
async fn a_clock_jump_costs_no_report_its_first_try() {
    let mut rig = Rig::new(|c| c.ddi.anonymous = false).await;
    let target = json!([{"controllerId": "dev-1", "securityToken": "right"}]);
    status(&rig.app, req("POST", "/rest/v1/targets", Some(target))).await;
    let token = rig.dir.path().join("token");
    let mut up = rig.uploader(&format!("target_token_file = {token:?}"));
    for i in 0..5 {
        rig.reboot(&format!("b{i}"));
    }
    let mut now = drive(&mut up, Instant::now()).await;
    assert_eq!(rig.spooled(), 5);

    rig.age(60);
    // No token file, no connection, then a wrong token: each costs the one tried.
    now = drive(&mut up, now).await;
    assert!(rig.last_error().contains("reading"), "{}", rig.last_error());
    assert_eq!(rig.spooled(), 4);
    fs::write(&token, "wrong").unwrap();
    now = drive(&mut up, now).await;
    assert_eq!(rig.spooled(), 3);
    rig.start();
    now = drive(&mut up, now).await;
    assert!(rig.last_error().contains("401"), "{}", rig.last_error());
    assert_eq!(rig.spooled(), 2);
    fs::write(&token, "right").unwrap();
    drive(&mut up, now).await;
    assert_eq!((rig.spooled(), rig.stored().await.1), (0, 2));
}

#[tokio::test]
async fn old_reports_expire_while_the_device_stays_offline() {
    let rig = Rig::new(|_| {}).await;
    rig.crash(&b"core"[..]);
    rig.reboot("old");
    rig.age(31);
    rig.reboot("new");
    let mut up = rig.uploader("");
    let mut now = Instant::now();
    for _ in 0..4 {
        now = drive(&mut up, now).await;
    }
    let left = rig.spool.list().unwrap();
    assert_eq!(left.len(), 1);
    assert!(!rig.spool.is_over_age(&left[0]));
}

#[tokio::test]
async fn a_stuck_report_does_not_block_the_others() {
    let mut rig = Rig::new(|_| {}).await;
    create_target(&rig.app, "dev-1").await;
    let app = rig
        .app
        .clone()
        .layer(middleware::from_fn(|request: Request, next: Next| async {
            let (head, body) = request.into_parts();
            let body = axum::body::to_bytes(body, usize::MAX).await.unwrap();
            if body.windows(5).any(|w| w == b"stuck") {
                return StatusCode::INTERNAL_SERVER_ERROR.into_response();
            }
            next.run(Request::from_parts(head, Body::from(body))).await
        }));
    rig.start_with(app);
    rig.reboot("stuck");
    rig.reboot("b1");
    let mut up = rig.uploader("");
    let next = drive(&mut up, Instant::now()).await;
    assert_eq!((rig.spooled(), rig.stored().await.1), (1, 1));
    // Without waiting for the stuck one's next turn.
    rig.reboot("b2");
    drive(&mut up, next - Duration::from_secs(1)).await;
    assert_eq!((rig.spooled(), rig.stored().await.1), (1, 2));
}

#[tokio::test]
async fn an_oversized_report_is_dropped_on_the_first_try() {
    let mut rig = Rig::new(|c| c.diagnostics.max_attachment_size = 64 * 1024).await;
    create_target(&rig.app, "dev-1").await;
    rig.start();
    rig.crash(noise(8 << 20));
    drive(&mut rig.uploader(""), Instant::now()).await;
    let error = rig.last_error();
    assert!(error.contains("the server answered 429"), "{error}");
    assert_eq!((rig.spooled(), rig.stored().await), (0, (0, 0)));
}
