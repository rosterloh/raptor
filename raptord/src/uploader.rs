//! Sends spooled reports to raptor, one at a time.

use crate::config::Config;
use crate::spool::{COREDUMP, Entry, Kind, LOG, REPORT, STACKTRACE, Spool};
use crate::status::{Event, Status};
use reqwest::header::{AUTHORIZATION, CONTENT_TYPE, HeaderMap, RETRY_AFTER};
use reqwest::multipart::{Form, Part};
use reqwest::{Client, StatusCode, redirect};
use std::collections::HashMap;
use std::hash::{BuildHasher, RandomState};
use std::io::ErrorKind;
use std::time::Duration;
use tokio::time::Instant;

const BACKOFF_MIN: Duration = Duration::from_secs(30);
const BACKOFF_MAX: Duration = Duration::from_secs(3600);
/// For a core that keeps timing out: each try may cost tens of MB.
const BACKOFF_MAX_SLOW: Duration = Duration::from_secs(86_400);
/// The longest `Retry-After` obeyed, against a broken proxy.
const RETRY_AFTER_MAX: Duration = Duration::from_secs(86_400);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(30);
/// How often the free-space limit is checked with nothing to send.
const IDLE: Duration = Duration::from_secs(3600);

pub struct Uploader {
    cfg: Config,
    spool: Spool,
    client: Client,
    status: Status,
    /// Holds back everything.
    device: Hold,
    /// Holds back the reports of one kind.
    kinds: HashMap<String, Hold>,
    /// By [`Entry::name`].
    reports: HashMap<String, Hold>,
}

/// Failures in a row, and when to try again.
struct Hold {
    failures: u32,
    until: Instant,
}

/// What a failure is about, and so what waits.
#[derive(Debug, PartialEq)]
enum Scope {
    Device,
    Kind,
    Report,
    /// The report, whose core took longer than `upload.timeout_secs`.
    SlowCore,
}

#[derive(Debug, PartialEq)]
enum Outcome {
    Delivered,
    /// It will never be accepted.
    Drop,
    Retry(Scope, Option<Duration>),
}

impl Uploader {
    pub fn new(cfg: Config, spool: Spool) -> reqwest::Result<Self> {
        let client = Client::builder()
            .user_agent(concat!("raptord/", env!("CARGO_PKG_VERSION")))
            .timeout(Duration::from_secs(cfg.upload.timeout_secs))
            .connect_timeout(CONNECT_TIMEOUT)
            // A redirected POST may turn into a GET.
            .redirect(redirect::Policy::none())
            .build()?;
        // So a fleet doesn't arrive at once after a power cut.
        let delay = Duration::from_secs(cfg.upload.initial_delay_secs).mul_f64(random());
        Ok(Self {
            status: Status::load(spool.dir()),
            device: Hold {
                failures: 0,
                until: Instant::now() + delay,
            },
            kinds: HashMap::new(),
            reports: HashMap::new(),
            cfg,
            spool,
            client,
        })
    }

    pub async fn run(mut self) {
        loop {
            let next = self.step(Instant::now()).await;
            tokio::select! {
                () = tokio::time::sleep_until(next) => {}
                () = self.spool.added() => {}
            }
        }
    }

    /// Sends the next report that is due at `now`, if any. Returns when to call
    /// again, unless a report is added before.
    pub async fn step(&mut self, now: Instant) -> Instant {
        // Someone else may have filled the disk. Can't always be helped.
        let _ = self.spool.make_room(0, false);
        let entries = match self.spool.list() {
            Ok(entries) => entries,
            Err(e) => {
                self.failed(format!("reading the spool: {e}"));
                return now + BACKOFF_MAX;
            }
        };
        self.reports
            .retain(|n, _| entries.iter().any(|e| e.name == *n));

        let due = entries
            .iter()
            .map(|e| (self.due(e), self.spool.is_over_age(e), e));
        let Some((at, over_age, e)) = due.min_by_key(|(at, over_age, e)| {
            // Those over the age limit first: they go after one more try, so all get
            // their turn even if everything is held back for months. Then untried and
            // small ones, so nothing waits for a stuck or slow one.
            let failures = self.reports.get(&e.name).map_or(0, |h| h.failures);
            ((*at).max(now), !over_age, failures, e.core)
        }) else {
            return now + IDLE;
        };
        if at > now {
            return at.min(now + IDLE);
        }

        let started = Instant::now();
        let (outcome, detail) = self.send(e).await;
        let what = format!("{} report {}", e.kind, e.id);
        let removed = match &outcome {
            Outcome::Retry(..) => Ok(()),
            Outcome::Delivered | Outcome::Drop => self.spool.remove(e),
        };
        let outcome = match removed {
            Ok(()) => outcome,
            Err(_) => Outcome::Retry(Scope::Report, None),
        };
        match (outcome, removed) {
            (Outcome::Delivered, _) => {
                self.device.failures = 0;
                self.kinds.remove(&e.kind);
                self.status.last_upload = Some(Event::now(what));
            }
            (Outcome::Drop, _) => self.failed(format!("deleted {what} unsent: {detail}")),
            (Outcome::Retry(scope, after), removed) => {
                let fresh = || Hold {
                    failures: 0,
                    until: now,
                };
                let hold = match scope {
                    Scope::Device => &mut self.device,
                    Scope::Kind => self.kinds.entry(e.kind.clone()).or_insert_with(fresh),
                    Scope::Report | Scope::SlowCore => {
                        self.reports.entry(e.name.clone()).or_insert_with(fresh)
                    }
                };
                hold.failures = hold.failures.saturating_add(1);
                let max = match scope {
                    Scope::SlowCore => BACKOFF_MAX_SLOW,
                    _ => BACKOFF_MAX,
                };
                let wait = after.unwrap_or_else(|| backoff(hold.failures, max, random()));
                hold.until = now + started.elapsed() + wait;
                self.failed(match removed {
                    Ok(()) => format!("{what} not sent, next try in {}s: {detail}", wait.as_secs()),
                    Err(err) => format!("deleting {what}: {err}"),
                });
                // Only this one: when the network sets a wrong clock right, new
                // reports look old, and the others had no try since.
                if over_age && let Err(err) = self.spool.expire(e) {
                    self.failed(format!("deleting old {what}: {err}"));
                }
            }
        }
        let _ = self.status.save(self.spool.dir());
        now
    }

    fn due(&self, e: &Entry) -> Instant {
        [self.kinds.get(&e.kind), self.reports.get(&e.name)]
            .into_iter()
            .flatten()
            .fold(self.device.until, |at, h| at.max(h.until))
    }

    fn failed(&mut self, message: String) {
        eprintln!("<4>{message}");
        self.status.last_error = Some(Event::now(message));
    }

    async fn send(&self, e: &Entry) -> (Outcome, String) {
        let identity = match self.cfg.identity() {
            Ok(i) => i,
            Err(err) => return (Outcome::Retry(Scope::Device, None), err),
        };
        let mut url = self.cfg.url.clone();
        // `http` and `https` URLs always have a path to add to.
        if let Ok(mut path) = url.path_segments_mut() {
            path.pop_if_empty().extend([
                &self.cfg.tenant,
                "diag",
                "v1",
                &identity.controller_id,
                &e.kind,
            ]);
        }
        let mut req = self.client.post(url);
        if let Some(auth) = identity.auth {
            req = req.header(AUTHORIZATION, auth);
        }
        let req = match self.body(req, e).await {
            Ok(req) => req,
            // Evicted since it was listed: the next step no longer sees it.
            Err(err) => {
                let detail = format!("reading it: {err}");
                return (Outcome::Retry(Scope::Report, None), detail);
            }
        };
        match req.send().await {
            Ok(resp) => {
                let (status, outcome) = (resp.status(), judge(resp.status(), resp.headers()));
                let mut detail = format!("the server answered {status}");
                if outcome == Outcome::Drop
                    && let Ok(body) = resp.text().await
                {
                    // The reason, on one line.
                    detail.push_str(": ");
                    detail.extend(body.chars().take(300).map(|c| match c {
                        c if c.is_control() => ' ',
                        c => c,
                    }));
                }
                (outcome, detail)
            }
            Err(err) => {
                let scope = if err.is_connect() {
                    Scope::Device
                } else if e.core && err.is_timeout() {
                    Scope::SlowCore
                } else {
                    Scope::Report
                };
                (Outcome::Retry(scope, None), causes(&err))
            }
        }
    }

    async fn body(
        &self,
        req: reqwest::RequestBuilder,
        e: &Entry,
    ) -> std::io::Result<reqwest::RequestBuilder> {
        let dir = self.spool.path(e);
        let json = std::fs::read(dir.join(REPORT))?;
        if e.kind != Kind::Crash.as_str() {
            return Ok(req.header(CONTENT_TYPE, "application/json").body(json));
        }
        // First, so that raptor sees a repeat before it reads the core.
        let mut form = Form::new().part("manifest", Part::bytes(json));
        for part in [STACKTRACE, LOG, COREDUMP] {
            match Part::file(dir.join(part)).await {
                Ok(p) => form = form.part(part, p),
                // No such part, unless the whole report is gone.
                Err(err) if err.kind() == ErrorKind::NotFound && dir.exists() => {}
                Err(err) => return Err(err),
            }
        }
        Ok(req.multipart(form))
    }
}

fn judge(status: StatusCode, headers: &HeaderMap) -> Outcome {
    let after = headers.get(RETRY_AFTER);
    // shortcut: only seconds, which is what raptor sends; a proxy's date gets the
    // normal backoff.
    let wait = after
        .and_then(|v| v.to_str().ok()?.trim().parse().ok())
        .map(|s| Duration::from_secs(s).min(RETRY_AFTER_MAX));
    match status {
        // Nothing else: a captive portal says 200.
        StatusCode::CREATED => Outcome::Delivered,
        StatusCode::BAD_REQUEST | StatusCode::PAYLOAD_TOO_LARGE => Outcome::Drop,
        StatusCode::TOO_MANY_REQUESTS if after.is_none() => Outcome::Drop,
        StatusCode::TOO_MANY_REQUESTS | StatusCode::NOT_FOUND => Outcome::Retry(Scope::Kind, wait),
        StatusCode::UNAUTHORIZED
        | StatusCode::BAD_GATEWAY
        | StatusCode::SERVICE_UNAVAILABLE
        | StatusCode::GATEWAY_TIMEOUT => Outcome::Retry(Scope::Device, wait),
        _ => Outcome::Retry(Scope::Report, wait),
    }
}

/// Doubles from [`BACKOFF_MIN`] to `max`, less up to half of it by `r`, so a fleet
/// spreads out after an outage.
fn backoff(failures: u32, max: Duration, r: f64) -> Duration {
    let full = BACKOFF_MIN * 2u32.pow(failures.clamp(1, 13) - 1);
    full.min(max).mul_f64(1.0 - r / 2.0)
}

/// From 0 to 1. The standard library seeds each `RandomState` from the system.
fn random() -> f64 {
    RandomState::new().hash_one(0) as f64 / u64::MAX as f64
}

/// reqwest's own message leaves out why.
fn causes(err: &reqwest::Error) -> String {
    let mut out = err.to_string();
    let mut source = std::error::Error::source(err);
    while let Some(s) = source {
        out = format!("{out}: {s}");
        source = s.source();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backoff_doubles_up_to_an_hour_and_keeps_at_least_half() {
        let secs = |n, r| backoff(n, BACKOFF_MAX, r).as_secs();
        assert_eq!(
            [1, 2, 3, 7, 8, 9, u32::MAX].map(|n| secs(n, 0.0)),
            [30, 60, 120, 1920, 3600, 3600, 3600]
        );
        assert_eq!(secs(1, 1.0), 15);
        let slow = |n| backoff(n, BACKOFF_MAX_SLOW, 0.0).as_secs();
        assert_eq!([1, 8, 12, 13].map(slow), [30, 3840, 61_440, 86_400]);
        assert!((0.0..=1.0).contains(&random()) && random() != random());
    }

    #[tokio::test]
    async fn only_a_core_that_keeps_timing_out_waits_up_to_a_day() {
        let dir = tempfile::tempdir().unwrap();
        // Connects, but never answers.
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let cfg = Config::parse(&format!(
            "url = \"http://{}\"\ncontroller_id = \"dev-1\"\n[spool]\ndir = {:?}\n\
             min_free_bytes = 0\n[upload]\ntimeout_secs = 1\ninitial_delay_secs = 0\n",
            server.local_addr().unwrap(),
            dir.path()
        ))
        .unwrap();
        let spool = Spool::open(cfg.spool.clone()).unwrap();
        let mut up = Uploader::new(cfg, spool.clone()).unwrap();
        for core in [true, false] {
            let mut d = spool.draft(Kind::Crash).unwrap();
            if core {
                d.coredump(&b"core"[..]).unwrap();
            }
            d.stacktrace(b"{}").unwrap();
            d.commit(serde_json::json!({})).unwrap();
        }
        let entries = spool.list().unwrap();
        let now = Instant::now();
        for e in &entries {
            let hold = Hold {
                failures: 20,
                until: now,
            };
            up.reports.insert(e.name.clone(), hold);
        }
        up.step(now).await;
        up.step(now).await;
        let wait = |e: &Entry| (up.reports[&e.name].until - now).as_secs();
        assert!(entries[0].core && wait(&entries[0]) >= 43_200);
        assert!(!entries[1].core && wait(&entries[1]) <= 3610);
        assert_eq!(spool.list().unwrap().len(), 2);
    }

    #[test]
    fn every_answer_has_its_consequence() {
        let judge = |code: u16, after: Option<&str>| {
            let headers = after.map(|a| (RETRY_AFTER, a.parse().unwrap()));
            judge(
                StatusCode::from_u16(code).unwrap(),
                &headers.into_iter().collect(),
            )
        };
        let min = Some(Duration::from_secs(60));
        assert_eq!(judge(201, None), Outcome::Delivered);
        for code in [400, 413, 429] {
            assert_eq!(judge(code, None), Outcome::Drop, "{code}");
        }
        assert_eq!(judge(429, Some("60")), Outcome::Retry(Scope::Kind, min));
        // Unreadable is not absent.
        let date = Some("Wed, 21 Oct 2026 07:28:00 GMT");
        assert_eq!(judge(429, date), Outcome::Retry(Scope::Kind, None));
        assert_eq!(judge(404, None), Outcome::Retry(Scope::Kind, None));
        for code in [401, 502, 503, 504] {
            assert_eq!(judge(code, None), Outcome::Retry(Scope::Device, None));
        }
        assert_eq!(judge(503, Some("60")), Outcome::Retry(Scope::Device, min));
        for code in [200, 301, 403, 500] {
            assert_eq!(judge(code, None), Outcome::Retry(Scope::Report, None));
        }
    }
}
