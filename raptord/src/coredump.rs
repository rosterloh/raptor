//! Turns the crashes `systemd-coredump` logs into reports.

mod entry;

use crate::config::{Config, CoredumpConfig};
use crate::spool::{Kind, Spool};
use entry::{Entry, FIELDS};
use rustix::process::{Pid, Resource, Rlimit, prlimit};
use serde::{Deserialize, Serialize};
use std::ffi::OsString;
use std::fs::{self, File};
use std::io::{self, BufRead, BufReader, Cursor, ErrorKind, Read, Write};
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdout, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// `systemd-coredump` logs every crash under it.
const MESSAGE_ID: &str = "MESSAGE_ID=fc2e22bc6ee647b6b90729ab34a250b1";
/// In the spool directory.
const FILE: &str = "coredump.toml";
const HOUR: u64 = 3600;
/// How often `journalctl` is started again if it ends.
const RETRY: Duration = Duration::from_secs(60);
/// How often a crash loop writes the position to flash while over the limit.
const SAVE_EVERY: Duration = Duration::from_secs(60);
/// For `journalctl` and `coredumpctl` each, which share the unit's 64 MB with us.
/// They unpack every field of an entry, asked for or not, and any user can log one
/// of hundreds of megabytes. Over this they fail, and are not killed with the unit.
const CHILD_MEMORY: u64 = 20 << 20;
/// The longest entry we hold, as `journalctl` prints it. 64 threads of 64 frames
/// are about 400 kB, or 1.3 MB as an array of bytes.
const LINE_MAX: u64 = 2 << 20;
/// Before every entry.
const START: &str = "t=0";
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
    /// In the boot `boot_id`, up to the cursor, also those not forwarded.
    crashes: u64,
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

/// The [`State`] on disk. Cheap to clone; every clone is the same file.
#[derive(Clone)]
pub struct StateFile(Arc<(PathBuf, Mutex<Option<String>>)>);

impl StateFile {
    /// Leaves the write to the next [`flush`](Self::flush).
    fn write_later(&self, state: String) {
        *lock(&self.0.1) = Some(state);
    }

    fn write(&self, state: String) {
        self.write_later(state);
        self.flush();
    }

    /// To be called before the process ends, or crashes that were dropped are read
    /// again after the next start.
    pub fn flush(&self) {
        let (path, later) = &*self.0;
        // Locked until it is written, so that an older state can't replace a newer one.
        let mut later = lock(later);
        let Some(raw) = later.take() else { return };
        let save = || {
            let tmp = path.with_extension("toml.new");
            let mut f = File::create(&tmp)?;
            f.write_all(raw.as_bytes())?;
            // Or a power cut could leave it empty, and lift the limit.
            f.sync_all()?;
            fs::rename(tmp, path)
        };
        if let Err(e) = save() {
            eprintln!("<4>writing {FILE}: {e}");
        }
    }
}

pub struct Collector {
    cfg: CoredumpConfig,
    version_file: Option<PathBuf>,
    spool: Spool,
    /// The current boot, as the journal writes it.
    boot_id: String,
    state: State,
    file: StateFile,
    /// Another program in tests.
    journalctl: OsString,
    /// Crashes over the limit since the last one within it.
    dropped: u64,
    /// For the heartbeats: the crashes in this boot, also the one in the works.
    crashes: Arc<AtomicU64>,
}

impl Collector {
    pub fn new(cfg: &Config, spool: Spool) -> io::Result<Self> {
        let boot_id = fs::read_to_string("/proc/sys/kernel/random/boot_id")?;
        let path = spool.dir().join(FILE);
        let state: State = match fs::read_to_string(&path) {
            Ok(raw) => toml::from_str(&raw).unwrap_or_else(|e| {
                eprintln!("<4>{FILE} is damaged, starting from this boot: {e}");
                State::default()
            }),
            Err(_) => State::default(),
        };
        let boot_id = boot_id.trim().replace('-', "");
        let crashes = match state.boot_id == boot_id {
            true => state.crashes,
            false => 0,
        };
        Ok(Self {
            cfg: cfg.coredump.clone(),
            version_file: cfg.software_version_file.clone(),
            spool,
            boot_id,
            state,
            file: StateFile(Arc::new((path, Mutex::default()))),
            journalctl: "journalctl".into(),
            dropped: 0,
            crashes: Arc::new(crashes.into()),
        })
    }

    pub fn state_file(&self) -> StateFile {
        self.file.clone()
    }

    pub fn crashes(&self) -> Arc<AtomicU64> {
        self.crashes.clone()
    }

    /// Blocks, so it needs its own thread.
    pub fn run(mut self) {
        let file = self.state_file();
        std::thread::spawn(move || {
            loop {
                std::thread::sleep(SAVE_EVERY);
                file.flush();
            }
        });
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
                let select = match &self.state.cursor {
                    Some(_) => vec![],
                    None => vec![format!("_BOOT_ID={}", self.state.boot_id)],
                };
                let status = self.read(&select, &[])?;
                if !status.success() {
                    eprintln!("<4>crashes before this boot may be missing: journalctl {status}");
                }
            }
            self.state.boot_id = self.boot_id.clone();
            self.state.cursor = None;
            self.state.crashes = 0;
            self.state.software_version = software_version(self.version_file.as_deref());
            self.save();
        }
        let select = [format!("_BOOT_ID={}", self.boot_id)];
        self.read(&select, &["--follow", "--no-tail"])
    }

    /// Deals with the selected entries after the cursor. One that can't be read, as it
    /// is too large, must not keep us from those after it.
    fn read(&mut self, select: &[String], follow: &[&str]) -> io::Result<ExitStatus> {
        loop {
            let status = self.entries(select, follow)?;
            if status.success() {
                return Ok(status);
            }
            let Some((boot_id, cursor)) = self.next(select)? else {
                return Ok(status);
            };
            if boot_id == self.boot_id && self.state.boot_id != self.boot_id {
                // The earlier boots are done.
                return Ok(ExitStatus::default());
            }
            // On its own, to be sure that it is this one.
            let status = self.entries(select, &["--lines=1"])?;
            if !status.success() {
                eprintln!("<4>skipped a journal entry that is too large or damaged: {cursor}");
            }
            if self.state.cursor.as_ref() != Some(&cursor) {
                let in_this_boot = boot_id == self.boot_id;
                self.count(in_this_boot);
                self.passed(cursor, in_this_boot);
                self.save();
            }
        }
    }

    /// The boot id and cursor of the next entry, whatever its size: with this output
    /// `journalctl` looks at no other field.
    fn next(&self, select: &[String]) -> io::Result<Option<(String, String)>> {
        let cursor = self.state.cursor.as_deref().unwrap_or(START);
        let journalctl = self
            .journalctl(select)
            .args(["--output=cat", "--output-fields=_BOOT_ID", "--show-cursor"])
            .args(["--lines=1", &format!("--after-cursor={cursor}")])
            .spawn()?;
        limit_memory(&journalctl);
        let out = journalctl.wait_with_output()?.stdout;
        let out = String::from_utf8_lossy(&out);
        // Without an entry there is a cursor at most.
        let next = out.trim_end().split_once("\n-- cursor: ");
        Ok(next.map(|(boot_id, cursor)| (boot_id.to_owned(), cursor.to_owned())))
    }

    fn journalctl(&self, select: &[String]) -> Command {
        let mut journalctl = Command::new(&self.journalctl);
        journalctl
            .arg("--quiet")
            .args(select)
            .arg(MESSAGE_ID)
            .stdin(Stdio::null())
            .stdout(Stdio::piped());
        journalctl
    }

    fn entries(&mut self, select: &[String], args: &[&str]) -> io::Result<ExitStatus> {
        let after = self.state.cursor.as_deref();
        // With --lines and no cursor it would be the last entry, not the first.
        let after = after.or_else(|| args.contains(&"--lines=1").then_some(START));
        // Without --all, journalctl leaves out a MESSAGE of 4 KiB or more.
        let mut journalctl = self
            .journalctl(select)
            .args(["--all", "--output=json"])
            .arg(format!("--output-fields={FIELDS}"))
            .args(after.map(|c| format!("--after-cursor={c}")))
            .args(args)
            // An error that isn't about one entry comes up in `next` too, and is logged there.
            .stderr(Stdio::null())
            .spawn()?;
        limit_memory(&journalctl);
        let mut out = BufReader::new(journalctl.stdout.take().ok_or(ErrorKind::BrokenPipe)?);
        loop {
            let mut line = Vec::new();
            let read = out.by_ref().take(LINE_MAX).read_until(b'\n', &mut line);
            if read.is_ok() && line.ends_with(b"\n") {
                self.crash(&line, unix_now(), dump);
                continue;
            }
            if read.is_ok() && line.is_empty() {
                return journalctl.wait();
            }
            let _ = journalctl.kill();
            let _ = journalctl.wait();
            // Too long, or cut off. It may have ended well before the kill.
            return read.map(|_| ExitStatus::from_raw(rustix::process::Signal::KILL.as_raw()));
        }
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
        self.count(in_this_boot);
        if !self.state.admit(now, self.cfg.max_per_hour) {
            self.passed(e.cursor, in_this_boot);
            // Not worth a write each.
            if let Some(raw) = self.raw_state() {
                self.file.write_later(raw);
            }
            if self.dropped == 0 {
                eprintln!("<4>over coredump.max_per_hour: crashes are not forwarded for now");
            }
            self.dropped += 1;
            return;
        }
        if self.dropped > 0 {
            let n = std::mem::take(&mut self.dropped);
            eprintln!("<4>{n} crashes were over coredump.max_per_hour and not forwarded");
        }
        if in_this_boot {
            self.state.software_version = software_version(self.version_file.as_deref());
        }
        // Counted before the work, so that an entry that gets us killed is not
        // tried without end.
        self.save();
        if let Err(err) = self.forward(&e, dump) {
            eprintln!("<4>crash of pid {} not forwarded: {err}", e.coredump_pid);
        }
        self.passed(e.cursor, in_this_boot);
        self.save();
    }

    /// Before the work on a crash, which can take minutes.
    fn count(&self, in_this_boot: bool) {
        if in_this_boot {
            self.crashes
                .store(self.state.crashes + 1, Ordering::Relaxed);
        }
    }

    /// Together with the cursor, so that an entry read again counts once.
    fn passed(&mut self, cursor: String, in_this_boot: bool) {
        self.state.cursor = Some(cursor);
        self.state.crashes += u64::from(in_this_boot);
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

    fn save(&self) {
        if let Some(raw) = self.raw_state() {
            self.file.write(raw);
        }
    }

    fn raw_state(&self) -> Option<String> {
        toml::to_string(&self.state)
            .inspect_err(|e| eprintln!("<4>writing {FILE}: {e}"))
            .ok()
    }
}

/// Sets [`CHILD_MEMORY`]. Mapped files, like the journal's, don't count.
fn limit_memory(child: &Child) {
    let max = Some(CHILD_MEMORY);
    let limit = Rlimit {
        current: max,
        maximum: max,
    };
    if let Err(e) = prlimit(Some(Pid::from_child(child)), Resource::Data, limit) {
        eprintln!("<4>limiting the memory of a child: {e}");
    }
}

/// What the device runs. Read anew each time, like the identity files.
pub(crate) fn software_version(file: Option<&Path>) -> Option<String> {
    let version = match file {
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
        limit_memory(&child);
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

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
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
