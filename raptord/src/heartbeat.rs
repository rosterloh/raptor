//! Spools a heartbeat every hour, and one when `raptord` stops.

mod metrics;

use crate::config::{Config, HeartbeatConfig};
use crate::coredump::software_version;
use crate::spool::{Kind, Spool};
use metrics::Cpu;
use rustix::time::{ClockId, clock_gettime};
use serde::{Deserialize, Serialize};
use serde_json::{Map, json};
use std::collections::HashSet;
use std::ffi::OsString;
use std::fs;
use std::io;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::process::Command;

/// In the spool directory.
const FILE: &str = "heartbeat.toml";
/// How often memory and temperature are looked at, for the highest value. The
/// timer stands still in a suspend, so this is also how late a heartbeat can be
/// after one.
const SAMPLE_EVERY: Duration = Duration::from_secs(60);
/// The longest interval raptor takes.
const DURATION_MAX_MS: u64 = 86_400_000;
const SYSTEMCTL_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Clone, Copy)]
pub struct Now {
    /// Since boot, suspends included; setting the clock doesn't change it.
    pub uptime_ms: u64,
    /// The wall clock, in Unix milliseconds.
    pub time_ms: u64,
}

impl Now {
    fn read() -> Self {
        let up = clock_gettime(ClockId::Boottime);
        let time = SystemTime::now().duration_since(UNIX_EPOCH);
        Self {
            uptime_ms: (up.tv_sec * 1000 + up.tv_nsec / 1_000_000).unsigned_abs(),
            time_ms: millis(time.unwrap_or_default()),
        }
    }
}

fn millis(d: Duration) -> u64 {
    u64::try_from(d.as_millis()).unwrap_or(u64::MAX)
}

/// Where the last heartbeat ended, for a restart within the same boot.
#[derive(Default, Serialize, Deserialize)]
struct Last {
    boot_id: String,
    uptime_ms: u64,
    /// Of this boot's crashes, those in heartbeats already.
    crashes: u64,
}

pub struct Heartbeat {
    cfg: HeartbeatConfig,
    version_file: Option<PathBuf>,
    spool: Spool,
    /// This boot's crashes.
    crashes: Arc<AtomicU64>,
    last: Last,
    /// The uptime at which the next one is due.
    due_ms: u64,
    /// At the start of the interval.
    cpu: Option<Cpu>,
    /// The highest in the interval.
    memory: Option<f64>,
    temperature: Option<f64>,
    /// The missing metrics that are in the journal already.
    logged: HashSet<String>,
    /// `/`, except in tests.
    root: PathBuf,
    systemctl: OsString,
}

impl Heartbeat {
    /// `crashes` counts the crashes in this boot.
    pub fn new(cfg: &Config, spool: Spool, crashes: Arc<AtomicU64>) -> io::Result<Self> {
        let boot_id = fs::read_to_string("/proc/sys/kernel/random/boot_id")?;
        // As in a crash report.
        let boot_id = boot_id.trim().replace('-', "");
        Ok(Self::in_boot(cfg, spool, crashes, boot_id, "/".into()))
    }

    fn in_boot(
        cfg: &Config,
        spool: Spool,
        crashes: Arc<AtomicU64>,
        boot_id: String,
        root: PathBuf,
    ) -> Self {
        // Without it, or in a new boot, the interval starts at boot.
        let last = fs::read_to_string(spool.dir().join(FILE))
            .ok()
            .and_then(|raw| toml::from_str(&raw).ok())
            .filter(|l: &Last| l.boot_id == boot_id)
            .unwrap_or_else(|| Last {
                boot_id,
                ..Last::default()
            });
        let version_file = cfg.software_version_file.clone();
        let cfg = cfg.heartbeat.clone();
        Self {
            due_ms: last.uptime_ms + cfg.interval_secs * 1000,
            cpu: match last.uptime_ms {
                0 => Some(Cpu::default()),
                _ => metrics::cpu(&root).ok(),
            },
            cfg,
            version_file,
            spool,
            crashes,
            last,
            memory: None,
            temperature: None,
            logged: HashSet::new(),
            root,
            systemctl: "systemctl".into(),
        }
    }

    pub async fn run(&mut self) {
        loop {
            let now = Now::read();
            self.step(now).await;
            let due = Duration::from_millis(self.due_ms.saturating_sub(now.uptime_ms));
            tokio::time::sleep(due.min(SAMPLE_EVERY)).await;
        }
    }

    /// Samples, and writes a heartbeat if one is due at `now`. May be cancelled.
    pub async fn step(&mut self, now: Now) {
        self.sample();
        if now.uptime_ms >= self.due_ms {
            // Also if it fails: a full disk is not tried again every minute.
            self.due_ms = now.uptime_ms + self.cfg.interval_secs * 1000;
            let failed_units = self.failed_units(SYSTEMCTL_TIMEOUT).await;
            self.beat(now, Some(failed_units));
        }
    }

    /// The one at shutdown. Without `failed_units`: systemd is busy, and nothing may
    /// hold up a shutdown.
    pub fn last(&mut self) {
        self.sample();
        self.beat(Now::read(), None);
    }

    fn sample(&mut self) {
        let max = |a: Option<f64>, b: io::Result<f64>| match (a, b.ok()) {
            (Some(a), Some(b)) => Some(a.max(b)),
            (a, b) => a.or(b),
        };
        self.memory = max(self.memory, metrics::memory(&self.root));
        self.temperature = max(self.temperature, metrics::temperature(&self.root));
    }

    fn beat(&mut self, now: Now, failed_units: Option<io::Result<f64>>) {
        let unread = || io::Error::other("it can't be read");
        let cpu = metrics::cpu(&self.root);
        let used = match (&self.cpu, &cpu) {
            (Some(since), Ok(cpu)) => cpu.used_pct(since).ok_or_else(unread),
            _ => Err(unread()),
        };
        let mut found = vec![
            ("cpu_used_pct".to_owned(), used),
            ("memory_used_pct".into(), self.memory.ok_or_else(unread)),
            (
                "temperature_max_c".into(),
                self.temperature.ok_or_else(unread),
            ),
        ];
        for (name, path) in &self.cfg.disks {
            found.push((format!("disk_used_pct_{name}"), metrics::disk(path)));
        }
        found.extend(failed_units.map(|n| ("failed_units".into(), n)));
        let mut metrics = Map::new();
        for (name, value) in found {
            match value {
                Ok(v) => {
                    self.logged.remove(&name);
                    metrics.insert(name, json!((v * 10.0).round() / 10.0));
                }
                Err(e) if !self.logged.contains(&name) => {
                    eprintln!("<5>heartbeats go without {name}: {e}");
                    self.logged.insert(name);
                }
                Err(_) => {}
            }
        }

        // Never less than before: after a crash of ours, the collector may still have
        // to read again what the last heartbeat counted.
        let crashes = self.crashes.load(Ordering::Relaxed).max(self.last.crashes);
        let body = json!({
            "boot_id": self.last.boot_id,
            "time": now.time_ms,
            "duration_ms": now.uptime_ms.saturating_sub(self.last.uptime_ms).min(DURATION_MAX_MS),
            "uptime_ms": now.uptime_ms,
            "crashes": u32::try_from(crashes - self.last.crashes).unwrap_or(u32::MAX),
            "software_version": software_version(self.version_file.as_deref()),
            "metrics": metrics,
        });
        let draft = self.spool.draft(Kind::Heartbeat);
        if let Err(e) = draft.and_then(|d| d.commit(body)) {
            // It goes on with the same start.
            eprintln!("<4>no heartbeat written, the next one covers its time: {e}");
            return;
        }
        self.last.uptime_ms = now.uptime_ms;
        self.last.crashes = crashes;
        (self.cpu, self.memory, self.temperature) = (cpu.ok(), None, None);
        if let Err(e) = self.save() {
            eprintln!("<4>writing {FILE}: {e}");
        }
    }

    /// Not synced: after a power cut it is another boot, and this counts for nothing.
    fn save(&self) -> io::Result<()> {
        let raw = toml::to_string(&self.last).map_err(io::Error::other)?;
        let tmp = self.spool.dir().join("heartbeat.toml.new");
        fs::write(&tmp, raw)?;
        fs::rename(tmp, self.spool.dir().join(FILE))
    }

    async fn failed_units(&self, timeout: Duration) -> io::Result<f64> {
        let systemctl = Command::new(&self.systemctl)
            .args(["show", "--property=NFailedUnits"])
            .stdin(Stdio::null())
            .kill_on_drop(true)
            .output();
        let out = tokio::time::timeout(timeout, systemctl).await??;
        let out = String::from_utf8_lossy(&out.stdout);
        out.trim()
            .strip_prefix("NFailedUnits=")
            .and_then(|n| n.parse::<u32>().ok())
            .map(f64::from)
            .ok_or_else(|| io::Error::other("systemctl didn't say"))
    }
}

#[cfg(test)]
mod tests;
