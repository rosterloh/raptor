//! Turns the crashes `systemd-coredump` logs into reports.

mod entry;

use crate::config::{Config, CoredumpConfig};
use crate::spool::{Kind, Spool};
use entry::{Entry, FIELDS};
use serde::{Deserialize, Serialize};
use std::fs::{self, File};
use std::io::{self, BufRead, BufReader, Cursor, ErrorKind, Read, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdout, Command, ExitStatus, Stdio};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// `systemd-coredump` logs every crash under it.
const MESSAGE_ID: &str = "MESSAGE_ID=fc2e22bc6ee647b6b90729ab34a250b1";
/// In the spool directory.
const FILE: &str = "coredump.toml";
const HOUR: u64 = 3600;
/// How often `journalctl` is started again if it ends.
const RETRY: Duration = Duration::from_secs(60);
/// How often a crash loop writes the position to flash while over the limit.
const SAVE_EVERY: Duration = Duration::from_secs(60);
/// For one core. A forged entry can name a FIFO, which would never end.
const DUMP_TIMEOUT: Duration = Duration::from_secs(300);
/// raptor takes at most this many characters.
const VERSION_MAX: usize = 128;

/// Where we are, across restarts and reboots.
#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct State {
    /// The boot raptord last ran in, and what the device was running then.
    boot_id: String,
    software_version: Option<String>,
    /// The last journal entry dealt with.
    cursor: Option<String>,
    /// When the crashes of the last hour were forwarded, in Unix seconds.
    forwarded: Vec<u64>,
}

impl State {
    /// Whether one more crash is within the limit. Counts it if so.
    fn admit(&mut self, now: u64, max_per_hour: usize) -> bool {
        if max_per_hour == 0 {
            return true;
        }
        for t in &mut self.forwarded {
            // The clock went back.
            *t = now.min(*t);
        }
        self.forwarded.retain(|t| now - t < HOUR);
        let admitted = self.forwarded.len() < max_per_hour;
        if admitted {
            self.forwarded.push(now);
        }
        admitted
    }
}

pub struct Collector {
    cfg: CoredumpConfig,
    version_file: Option<PathBuf>,
    spool: Spool,
    /// The current boot, as the journal writes it.
    boot_id: String,
    state: State,
    saved: Instant,
    /// Crashes over the limit since the last one within it.
    dropped: u64,
}

impl Collector {
    pub fn new(cfg: &Config, spool: Spool) -> io::Result<Self> {
        let boot_id = fs::read_to_string("/proc/sys/kernel/random/boot_id")?;
        let state = match fs::read_to_string(spool.dir().join(FILE)) {
            Ok(raw) => toml::from_str(&raw).unwrap_or_else(|e| {
                eprintln!("<4>{FILE} is damaged, starting from this boot: {e}");
                State::default()
            }),
            Err(_) => State::default(),
        };
        Ok(Self {
            cfg: cfg.coredump.clone(),
            version_file: cfg.software_version_file.clone(),
            spool,
            boot_id: boot_id.trim().replace('-', ""),
            state,
            saved: Instant::now(),
            dropped: 0,
        })
    }

    /// Blocks, so it needs its own thread.
    pub fn run(mut self) {
        loop {
            match self.follow() {
                Err(e) if e.kind() == ErrorKind::NotFound => {
                    eprintln!("<3>there is no journalctl, so crashes are not forwarded");
                    return;
                }
                Err(e) => eprintln!("<4>reading the journal: {e}"),
                Ok(status) => eprintln!("<4>journalctl ended: {status}"),
            }
            std::thread::sleep(RETRY);
        }
    }

    fn follow(&mut self) -> io::Result<ExitStatus> {
        // Earlier boots on their own: a cursor from one is looked up by the wall
        // clock in this one, and would skip crashes if that has gone back.
        if self.state.boot_id != self.boot_id {
            // At the first start there is no telling what was running before.
            if !self.state.boot_id.is_empty() {
                let from = match &self.state.cursor {
                    Some(c) => format!("--after-cursor={c}"),
                    None => format!("_BOOT_ID={}", self.state.boot_id),
                };
                let status = self.read(&[from])?;
                if !status.success() {
                    eprintln!("<4>crashes before this boot may be missing: journalctl {status}");
                }
            }
            self.state.boot_id = self.boot_id.clone();
            self.state.cursor = None;
            self.state.software_version = self.software_version();
            self.save();
        }
        let mut args = vec![
            "--follow".to_owned(),
            "--no-tail".to_owned(),
            format!("_BOOT_ID={}", self.boot_id),
        ];
        args.extend(
            self.state
                .cursor
                .iter()
                .map(|c| format!("--after-cursor={c}")),
        );
        self.read(&args)
    }

    fn read(&mut self, args: &[String]) -> io::Result<ExitStatus> {
        // Without --all, journalctl leaves out a MESSAGE of 4 KiB or more.
        let mut journalctl = Command::new("journalctl")
            .args(["--quiet", "--all", "--output=json"])
            .arg(format!("--output-fields={FIELDS}"))
            .args(args)
            .arg(MESSAGE_ID)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .spawn()?;
        let lines = journalctl.stdout.take().map(BufReader::new);
        for line in lines.into_iter().flat_map(|l| l.split(b'\n')) {
            match line {
                Ok(line) => self.crash(&line, unix_now(), dump),
                Err(e) => {
                    let _ = journalctl.kill();
                    let _ = journalctl.wait();
                    return Err(e);
                }
            }
        }
        journalctl.wait()
    }

    /// Deals with one line of `journalctl`; `dump` opens the crash's core.
    fn crash<R: Read>(&mut self, line: &[u8], now: u64, dump: fn(&Entry) -> io::Result<R>) {
        let e: Entry = match serde_json::from_slice(line) {
            Ok(e) => e,
            Err(e) => return eprintln!("<4>skipped a journal entry: {e}"),
        };
        let in_this_boot = e.boot_id == self.boot_id;
        if in_this_boot && self.state.boot_id != self.boot_id {
            // Its turn comes after the earlier boots.
            return;
        }
        if !self.state.admit(now, self.cfg.max_per_hour) {
            if self.dropped == 0 {
                eprintln!("<4>over coredump.max_per_hour: crashes are not forwarded for now");
            }
            self.dropped += 1;
            self.state.cursor = Some(e.cursor);
            if self.saved.elapsed() >= SAVE_EVERY {
                self.save();
            }
            return;
        }
        if self.dropped > 0 {
            let n = std::mem::take(&mut self.dropped);
            eprintln!("<4>{n} crashes were over coredump.max_per_hour and not forwarded");
        }
        if in_this_boot {
            self.state.software_version = self.software_version();
        }
        // Counted before the work, so that an entry that gets us killed is not
        // tried without end.
        self.save();
        if let Err(err) = self.forward(&e, dump) {
            eprintln!("<4>crash of pid {} not forwarded: {err}", e.coredump_pid);
        }
        self.state.cursor = Some(e.cursor);
        self.save();
    }

    fn forward<R: Read>(&self, e: &Entry, dump: fn(&Entry) -> io::Result<R>) -> io::Result<()> {
        // Another release may have been running in any other boot.
        let version = self.state.software_version.as_deref();
        let version = version.filter(|_| e.boot_id == self.state.boot_id);
        let manifest = e
            .manifest(version)
            .ok_or_else(|| io::Error::new(ErrorKind::InvalidData, "no time or program"))?;
        let mut draft = self.spool.draft(Kind::Crash)?;
        let core = self.cfg.attach_core
            && match dump(e).and_then(elf_core).and_then(|c| draft.coredump(c)) {
                Ok(()) => true,
                Err(err) => {
                    eprintln!("<5>crash of pid {} has no core: {err}", e.coredump_pid);
                    false
                }
            };
        match e.stacktrace() {
            Some(trace) => draft.stacktrace(trace.to_string().as_bytes())?,
            // raptor wants one of the two, and counts the crash by program and signal.
            None if !core => draft.stacktrace(br#"{"threads":[]}"#)?,
            None => {}
        }
        draft.commit(manifest)
    }

    /// Read anew for each crash, like the identity files.
    fn software_version(&self) -> Option<String> {
        let version = match &self.version_file {
            Some(path) => fs::read_to_string(path)
                .inspect_err(|e| eprintln!("<4>reading {}: {e}", path.display()))
                .ok()?,
            None => version_id(&fs::read_to_string("/etc/os-release").ok()?)?,
        };
        let version = version.trim();
        // raptor would refuse the whole report.
        let ok = !version.is_empty()
            && version.chars().count() <= VERSION_MAX
            && !version.chars().any(char::is_control);
        ok.then(|| version.to_owned())
    }

    fn save(&mut self) {
        self.saved = Instant::now();
        let save = || {
            let raw = toml::to_string(&self.state).map_err(io::Error::other)?;
            let tmp = self.spool.dir().join("coredump.toml.new");
            let mut f = File::create(&tmp)?;
            f.write_all(raw.as_bytes())?;
            // Or a power cut could leave it empty, and lift the limit.
            f.sync_all()?;
            fs::rename(tmp, self.spool.dir().join(FILE))
        };
        if let Err(e) = save() {
            eprintln!("<4>writing {FILE}: {e}");
        }
    }
}

fn unix_now() -> u64 {
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    now.unwrap_or_default().as_secs()
}

fn version_id(os_release: &str) -> Option<String> {
    let mut lines = os_release.lines();
    let value = lines.find_map(|l| l.strip_prefix("VERSION_ID="))?;
    Some(value.trim().trim_matches(['"', '\'']).to_owned())
}

/// The core, decompressed by `coredumpctl`.
fn dump(e: &Entry) -> io::Result<Dump> {
    let mut coredumpctl = Command::new("coredumpctl");
    coredumpctl
        .args(["--quiet", "dump"])
        // With the field names, so that neither can be an option.
        .arg(format!("COREDUMP_PID={}", e.coredump_pid))
        .arg(format!("COREDUMP_TIMESTAMP={}", e.coredump_timestamp));
    Dump::start(coredumpctl, DUMP_TIMEOUT)
}

/// The output of a command, which is killed at the timeout or when this is dropped.
struct Dump {
    child: Arc<Mutex<Child>>,
    out: ChildStdout,
    /// Ends the wait for the timeout when it is dropped.
    _done: Sender<()>,
}

impl Dump {
    fn start(mut command: Command, timeout: Duration) -> io::Result<Self> {
        let mut child = command
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            // It prints the process's details there, --quiet or not.
            .stderr(Stdio::null())
            .spawn()?;
        let out = child.stdout.take().ok_or(ErrorKind::BrokenPipe)?;
        let child = Arc::new(Mutex::new(child));
        let (_done, done) = mpsc::channel::<()>();
        let watched = child.clone();
        std::thread::spawn(move || {
            if done.recv_timeout(timeout) == Err(RecvTimeoutError::Timeout) {
                let _ = lock(&watched).kill();
            }
        });
        Ok(Self { child, out, _done })
    }
}

fn lock(child: &Mutex<Child>) -> MutexGuard<'_, Child> {
    child.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Read for Dump {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.out.read(buf)?;
        if n == 0 && !buf.is_empty() {
            // Half a core is an error, not a core.
            let status = lock(&self.child).wait()?;
            if !status.success() {
                return Err(io::Error::other(format!("coredumpctl {status}")));
            }
        }
        Ok(n)
    }
}

impl Drop for Dump {
    fn drop(&mut self) {
        let mut child = lock(&self.child);
        let _ = child.kill();
        let _ = child.wait();
    }
}

/// Passes on nothing but an ELF core. Any user can log an entry that names another
/// file as its core, and `coredumpctl` reads that as root.
fn elf_core<R: Read>(mut src: R) -> io::Result<impl Read> {
    const ET_CORE: u16 = 4;
    let mut head = Vec::new();
    src.by_ref().take(18).read_to_end(&mut head)?;
    let e_type = match head[..] {
        [0x7f, b'E', b'L', b'F', _, 1, .., a, b] => u16::from_le_bytes([a, b]),
        [0x7f, b'E', b'L', b'F', _, 2, .., a, b] => u16::from_be_bytes([a, b]),
        _ => 0,
    };
    if head.len() < 18 || e_type != ET_CORE {
        return Err(io::Error::new(ErrorKind::InvalidData, "not an ELF core"));
    }
    Ok(Cursor::new(head).chain(src))
}

#[cfg(test)]
mod tests;
