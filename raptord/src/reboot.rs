//! Reports once per boot why the device restarted.

use crate::config::Config;
use crate::coredump::software_version;
use crate::spool::{Kind, Spool};
use flate2::CrcReader;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::BTreeSet;
use std::ffi::OsString;
use std::fs::{self, File};
use std::io::{self, ErrorKind, Read, Write};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::process::Command;

/// In the spool directory.
const FILE: &str = "reboot.toml";
/// Longer than any reason, and enough of a panic record to know it.
const HEAD: u64 = 64;
/// How many panic records are remembered. EFI can write dozens for one panic. Beyond
/// this, old ones that were out of sight, such as on the other slot, can count again.
const MAX_USED: usize = 1024;
/// `linux/watchdog.h`: the watchdog caused the last reset.
const WDIOF_CARDRESET: u32 = 0x20;
/// Without an answer a clean reboot becomes `unknown`. During a shutdown VMs took up to
/// 465 ms, and a busy device may take longer. The rest of the stop has to fit into the
/// unit's `TimeoutStopSec=10` as well.
const SYSTEMCTL_TIMEOUT: Duration = Duration::from_secs(5);

/// raptor refuses any other.
pub const REASONS: [&str; 23] = [
    "unknown",
    "power_on",
    "user_shutdown",
    "user_reset",
    "software_reset",
    "button_reset",
    "pin_reset",
    "firmware_update",
    "firmware_update_failed",
    "low_power",
    "brown_out",
    "deep_sleep",
    "debugger",
    "self_test",
    "hardware_watchdog",
    "software_watchdog",
    "kernel_panic",
    "assertion",
    "cpu_fault",
    "memory_fault",
    "clock_fault",
    "security_fault",
    "over_temperature",
];

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct State {
    /// The last boot dealt with, and what the device was running at its start.
    boot_id: String,
    software_version: Option<String>,
    /// That boot ended in a shutdown.
    clean: bool,
    /// The [`key`]s of panic records, the last seen at the end. Also of those that are
    /// gone: they come back if the device falls back to the slot that has them.
    used: Vec<String>,
    /// The key of a reason file that couldn't be deleted.
    used_reason: Option<String>,
    /// Replaces all this once the report of its boot is in the spool.
    next: Option<Box<State>>,
}

pub struct Reboot {
    reason_file: PathBuf,
    version_file: Option<PathBuf>,
    spool: Spool,
    boot_id: String,
    /// `/`, except in tests.
    root: PathBuf,
    systemctl: OsString,
}

/// Where a reason is left for the next start of the device.
pub fn reason_file(cfg: &Config) -> PathBuf {
    let default = || cfg.spool.dir.join("reboot-reason");
    cfg.reboot.reason_file.clone().unwrap_or_else(default)
}

/// Replaces the file, and is safe against a power cut once it returns.
pub fn write_synced(path: &Path, text: &str) -> io::Result<()> {
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".new");
    let mut f = File::create(&tmp)?;
    f.write_all(text.as_bytes())?;
    f.sync_all()?;
    fs::rename(&tmp, path)?;
    sync_dir_of(path)
}

fn sync_dir_of(path: &Path) -> io::Result<()> {
    let dir = path.parent().filter(|d| !d.as_os_str().is_empty());
    File::open(dir.unwrap_or_else(|| Path::new(".")))?.sync_all()
}

impl Reboot {
    pub fn new(cfg: &Config, spool: Spool) -> io::Result<Self> {
        let boot_id = fs::read_to_string("/proc/sys/kernel/random/boot_id")?;
        Ok(Self::in_boot(cfg, spool, boot_id.trim(), "/".into()))
    }

    /// `boot_id` is a UUID.
    pub fn in_boot(cfg: &Config, spool: Spool, boot_id: &str, root: PathBuf) -> Self {
        Self {
            reason_file: reason_file(cfg),
            version_file: cfg.software_version_file.clone(),
            spool,
            boot_id: boot_id.to_owned(),
            root,
            systemctl: "systemctl".into(),
        }
    }

    /// Spools this boot's report, unless it was before. To be called before anything
    /// is uploaded, as an interrupted call is told by the report in the spool.
    pub fn report(&self) -> io::Result<()> {
        let mut last = self.load()?;
        if let Some(next) = last.next.take()
            && self.is_spooled(&next.boot_id)?
        {
            last = *next;
        }
        if last.boot_id == self.boot_id {
            // After a soft reboot the boot goes on.
            last.clean = false;
            return self.save(&last);
        }

        let mut found = BTreeSet::new();
        // In this order, or one that is moved meanwhile is missed.
        for dir in ["sys/fs/pstore", "var/lib/systemd/pstore"] {
            let dir = self.root.join(dir);
            if let Err(e) = panics(&dir, &mut found) {
                eprintln!("<4>looking for kernel panics in {}: {e}", dir.display());
            }
        }
        let panicked = found.iter().any(|key| !last.used.contains(key));
        let mut used = last.used.clone();
        used.retain(|key| !found.contains(key));
        let room = MAX_USED.saturating_sub(found.len());
        used.drain(..used.len().saturating_sub(room));
        used.extend(found);
        let left = self
            .left_reason(last.used_reason.as_deref())
            .unwrap_or_else(|e| {
                eprintln!("<4>reading {}: {e}", self.reason_file.display());
                None
            });
        let (left_key, left) = left.unzip();

        let software_version = software_version(self.version_file.as_deref());
        let reason = if panicked {
            "kernel_panic"
        } else if let Some(reason) = left.flatten() {
            reason
        } else if self.watchdog_fired() {
            "hardware_watchdog"
        } else if last.clean {
            after_shutdown(
                last.software_version.as_deref(),
                software_version.as_deref(),
            )
        } else {
            "unknown"
        };
        let mut next = State {
            boot_id: self.boot_id.clone(),
            software_version,
            used,
            used_reason: left_key.clone(),
            ..State::default()
        };
        // At the very first start there is nothing to compare with.
        if !last.boot_id.is_empty() {
            let draft = self.spool.draft_as(Kind::Reboot, self.boot_id.clone())?;
            let time = SystemTime::now().duration_since(UNIX_EPOCH);
            let body = json!({
                "reason": reason,
                // As in a crash report.
                "boot_id": self.boot_id.replace('-', ""),
                "time": u64::try_from(time.unwrap_or_default().as_millis()).unwrap_or(u64::MAX),
                // What went down, so that a panic counts against the right release.
                "software_version": last.software_version,
            });
            last.next = Some(Box::new(next));
            self.save(&last)?;
            draft.commit(body)?;
            next = *last.next.take().expect("set above");
            eprintln!("<6>the device restarted: {reason}");
        }
        if left_key.is_some() {
            match self.delete_reason() {
                // The next one may look the same, if the clock is not set.
                Ok(()) => next.used_reason = None,
                Err(e) => eprintln!("<4>deleting {}: {e}", self.reason_file.display()),
            }
        }
        self.save(&next)
    }

    /// Remembers that the boot ended in a shutdown, if it is one and not only
    /// `raptord` that stops.
    pub async fn stopping(&self) {
        let clean = match self.shutting_down().await {
            Ok(clean) => clean,
            Err(e) => return eprintln!("<4>asking systemd whether this is a shutdown: {e}"),
        };
        let mark = || {
            let mut state = self.load()?;
            if clean && state.boot_id == self.boot_id {
                state.clean = true;
                self.save(&state)?;
            }
            Ok::<_, io::Error>(())
        };
        if let Err(e) = mark() {
            eprintln!("<4>writing {FILE}: {e}");
        }
    }

    /// Also for a poweroff, a kexec and a soft reboot: all of them queue
    /// `shutdown.target` together with our stop.
    async fn shutting_down(&self) -> io::Result<bool> {
        let systemctl = Command::new(&self.systemctl)
            .arg("is-system-running")
            .stdin(Stdio::null())
            .kill_on_drop(true)
            .output();
        // The exit code is an error for anything but `running`.
        let out = tokio::time::timeout(SYSTEMCTL_TIMEOUT, systemctl).await??;
        Ok(out.stdout.trim_ascii() == b"stopping")
    }

    /// The reason left for this start, `None` if raptor doesn't know it, with the key
    /// of the file.
    fn left_reason(
        &self,
        used: Option<&str>,
    ) -> io::Result<Option<(String, Option<&'static str>)>> {
        let file = match File::open(&self.reason_file) {
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
            file => file?,
        };
        let written = file.metadata()?.modified()?;
        let written = written.duration_since(UNIX_EPOCH).unwrap_or_default();
        let (head, key) = key(file)?;
        let key = format!("{key}-{}", written.as_nanos());
        // A bootloader may end it with a NUL.
        let text = String::from_utf8_lossy(&head);
        let text = text.trim_matches(|c: char| c.is_whitespace() || c == '\0');
        let reason = REASONS.into_iter().find(|r| *r == text);
        let path = self.reason_file.display();
        if used == Some(key.as_str()) {
            eprintln!("<4>{path} is from an earlier boot and is ignored");
            return Ok(Some((key, None)));
        }
        if reason.is_none() {
            eprintln!("<4>{path} has no reason that raptor knows: {text:?}");
        }
        Ok(Some((key, reason)))
    }

    fn delete_reason(&self) -> io::Result<()> {
        match fs::remove_file(&self.reason_file) {
            Err(e) if e.kind() != ErrorKind::NotFound => Err(e),
            // Or it could be back after a power cut.
            _ => sync_dir_of(&self.reason_file),
        }
    }

    /// From sysfs: opening `/dev/watchdog` would start it.
    fn watchdog_fired(&self) -> bool {
        let dogs = fs::read_dir(self.root.join("sys/class/watchdog"));
        dogs.into_iter().flatten().flatten().any(|dog| {
            let status = fs::read_to_string(dog.path().join("bootstatus"));
            status.is_ok_and(|s| {
                let status: u32 = s.trim().parse().unwrap_or(0);
                status & WDIOF_CARDRESET != 0
            })
        })
    }

    fn is_spooled(&self, boot_id: &str) -> io::Result<bool> {
        let entries = self.spool.list()?;
        let kind = Kind::Reboot.as_str();
        Ok(entries.iter().any(|e| e.kind == kind && e.id == boot_id))
    }

    fn load(&self) -> io::Result<State> {
        match fs::read_to_string(self.spool.dir().join(FILE)) {
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(State::default()),
            raw => Ok(toml::from_str(&raw?).unwrap_or_else(|e| {
                eprintln!("<4>{FILE} is damaged, this counts as the first boot: {e}");
                State::default()
            })),
        }
    }

    fn save(&self, state: &State) -> io::Result<()> {
        let raw = toml::to_string(state).map_err(io::Error::other)?;
        write_synced(&self.spool.dir().join(FILE), &raw)
    }
}

/// The reason for a restart after a shutdown. This can't tell an update from a
/// fallback to the old version, nor see one from an image that never started
/// `raptord`. Neither SWUpdate nor RAUC has a flag for it that holds in general, so
/// that is left to the reason file.
fn after_shutdown(before: Option<&str>, now: Option<&str>) -> &'static str {
    match (before, now) {
        (Some(before), Some(now)) if before != now => "firmware_update",
        _ => "software_reset",
    }
}

/// Adds the [`key`] of each panic record below `dir`.
fn panics(dir: &Path, found: &mut BTreeSet<String>) -> io::Result<()> {
    let gone = |e: &io::Error| e.kind() == ErrorKind::NotFound;
    let entries = match fs::read_dir(dir) {
        Err(e) if gone(&e) => return Ok(()),
        entries => entries?,
    };
    for entry in entries {
        let entry = entry?;
        if entry.file_type()?.is_dir() {
            // systemd-pstore makes some for EFI and ERST.
            panics(&entry.path(), found)?;
        } else if entry.file_name().as_encoded_bytes().starts_with(b"dmesg-") {
            match File::open(entry.path()).and_then(key) {
                // There are also those of an oops, which the kernel may survive, and
                // with `printk.always_kmsg_dump` of every shutdown.
                Ok((head, key)) if head.starts_with(b"Panic#") => _ = found.insert(key),
                Err(e) if !gone(&e) => return Err(e),
                _ => {}
            }
        }
    }
    Ok(())
}

/// The start of a file, and what tells it from others. Not its name: ramoops uses the
/// same ones again, and systemd-pstore moves the files.
fn key(file: File) -> io::Result<(Vec<u8>, String)> {
    let mut file = CrcReader::new(file);
    let mut head = Vec::new();
    file.by_ref().take(HEAD).read_to_end(&mut head)?;
    io::copy(&mut file, &mut io::sink())?;
    let crc = file.crc();
    // `amount` is modulo 2^32, which is more than any of these.
    Ok((head, format!("{:08x}-{}", crc.sum(), crc.amount())))
}

#[cfg(test)]
mod tests;
