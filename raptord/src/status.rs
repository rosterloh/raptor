//! What `raptord status` prints, and the file it takes the history from.

use crate::spool::Spool;
use serde::{Deserialize, Serialize};
use std::fmt::Write;
use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Kept in the spool directory, so it survives a reboot.
#[derive(Default, Serialize, Deserialize)]
pub struct Status {
    pub last_upload: Option<Event>,
    pub last_error: Option<Event>,
}

#[derive(Serialize, Deserialize)]
pub struct Event {
    /// Unix seconds.
    pub time: u64,
    pub message: String,
}

impl Event {
    pub fn now(message: String) -> Self {
        let time = SystemTime::now().duration_since(UNIX_EPOCH);
        Self {
            time: time.unwrap_or_default().as_secs(),
            message,
        }
    }
}

const FILE: &str = "status.toml";

impl Status {
    /// Empty if there is none, or a power cut left it damaged: it is only
    /// history, and not synced to spare the flash.
    pub fn load(dir: &Path) -> Self {
        std::fs::read_to_string(dir.join(FILE))
            .ok()
            .and_then(|raw| toml::from_str(&raw).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, dir: &Path) -> std::io::Result<()> {
        let raw = toml::to_string(self).map_err(std::io::Error::other)?;
        let tmp = dir.join("status.toml.new");
        std::fs::write(&tmp, raw)?;
        std::fs::rename(tmp, dir.join(FILE))
    }
}

/// The text of `raptord status`.
pub fn render(spool: &Spool) -> std::io::Result<String> {
    let entries = spool.list()?;
    let bytes: u64 = entries.iter().map(|e| e.bytes).sum();
    let mut out = format!(
        "Spool:       {} reports, {} KiB in {}\n",
        entries.len(),
        bytes / 1024,
        spool.dir().display()
    );
    for e in &entries {
        let core = if e.core { " with core" } else { "" };
        let (kind, id, kib) = (&e.kind, &e.id, e.bytes / 1024);
        let _ = writeln!(out, "  {kind:<10} {id}  {kib} KiB{core}, {}", ago(e.age()));
    }
    let status = Status::load(spool.dir());
    for (label, event) in [
        ("Last upload:", status.last_upload),
        ("Last error: ", status.last_error),
    ] {
        let _ = match event {
            None => writeln!(out, "{label} none"),
            Some(e) => {
                let age = SystemTime::now()
                    .duration_since(UNIX_EPOCH + Duration::from_secs(e.time))
                    .unwrap_or_default();
                writeln!(out, "{label} {}: {}", ago(age), e.message)
            }
        };
    }
    Ok(out)
}

fn ago(d: Duration) -> String {
    let mins = d.as_secs() / 60;
    match (mins / 1440, mins / 60 % 24, mins % 60) {
        (0, 0, 0) => "just now".into(),
        (0, 0, m) => format!("{m}m ago"),
        (0, h, m) => format!("{h}h {m}m ago"),
        (d, h, _) => format!("{d}d {h}h ago"),
    }
}
