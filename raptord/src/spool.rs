//! Reports on disk, waiting to be uploaded.
//!
//! ```text
//! <dir>/tmp/<id>/                        being written or deleted
//! <dir>/reports/<sequence>-<kind>-<id>/  complete
//!     report.json, and for a crash: coredump, stacktrace, log
//! ```
//!
//! A directory moves between the two by rename, so a report is whole or absent
//! after a power cut.

use crate::config::SpoolConfig;
use flate2::Compression;
use flate2::write::GzEncoder;
use serde_json::Value;
use std::collections::HashSet;
use std::ffi::{OsStr, OsString};
use std::fs::{self, DirBuilder, File};
use std::io::{self, ErrorKind, Read, Write};
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, SystemTime};
use tokio::sync::Notify;

pub const REPORT: &str = "report.json";
pub const COREDUMP: &str = "coredump";
pub const STACKTRACE: &str = "stacktrace";
pub const LOG: &str = "log";

/// How much of a core is written between two looks at the limits.
const CHECK_EVERY: u64 = 1 << 20;
/// raptor refuses the whole report over a longer log.
const LOG_MAX: usize = 1 << 20;
/// 30 days of hourly ones, which is as far back as raptor counts them. A server
/// that doesn't take any must not have them fill the spool.
const HEARTBEATS_MAX: usize = 720;

/// What a report is about: the last segment of its upload path.
#[derive(Clone, Copy)]
pub enum Kind {
    Crash,
    Reboot,
    Heartbeat,
}

/// What room is made for, and so which reports may go for it.
#[derive(Clone, Copy, PartialEq)]
enum Room {
    /// Heartbeats only.
    Heartbeat,
    /// Heartbeats and cores.
    Core,
    Any,
}

impl Kind {
    pub fn as_str(self) -> &'static str {
        match self {
            Kind::Crash => "crashes",
            Kind::Reboot => "reboots",
            Kind::Heartbeat => "heartbeats",
        }
    }

    fn room(self, core: bool) -> Room {
        match self {
            Kind::Heartbeat => Room::Heartbeat,
            _ if core => Room::Core,
            _ => Room::Any,
        }
    }
}

/// Cheap to clone; every clone is the same spool.
#[derive(Clone)]
pub struct Spool(Arc<Inner>);

struct Inner {
    cfg: SpoolConfig,
    free: fn(&Path) -> io::Result<u64>,
    /// Signalled for every new report.
    added: Notify,
    /// The [`Damaged`] entries that are in the journal already.
    logged: Mutex<HashSet<OsString>>,
}

/// A complete report.
pub struct Entry {
    pub name: String,
    seq: u64,
    /// A string, not a [`Kind`]: after a rollback the spool may hold kinds that
    /// only the newer release knows, and they upload the same way.
    pub kind: String,
    pub id: String,
    pub bytes: u64,
    pub core: bool,
    created: SystemTime,
}

impl Entry {
    /// By the device's clock, which may be wrong.
    pub fn age(&self) -> Duration {
        self.created.elapsed().unwrap_or_default()
    }

    fn is_heartbeat(&self) -> bool {
        self.kind == Kind::Heartbeat.as_str()
    }
}

/// Something in `reports/` that can't be sent. It counts as used space and is the
/// first to go when that is needed. Not deleted on sight: the error may pass.
struct Damaged {
    name: OsString,
    bytes: u64,
    why: io::Error,
}

impl Spool {
    /// For the daemon: creates the directories and deletes interrupted writes.
    pub fn open(cfg: SpoolConfig) -> io::Result<Self> {
        let spool = Self::view(cfg);
        // Cores hold process memory, so nobody else may look.
        DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(spool.reports())?;
        if let Err(e) = fs::remove_dir_all(spool.tmp())
            && e.kind() != ErrorKind::NotFound
        {
            // One file that can't be deleted is no reason not to start.
            eprintln!("<4>emptying {}: {e}", spool.tmp().display());
        }
        DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(spool.tmp())?;
        Ok(spool)
    }

    /// For reading beside a running daemon. Changes nothing.
    pub fn view(cfg: SpoolConfig) -> Self {
        Self(Arc::new(Inner {
            cfg,
            free: available_space,
            added: Notify::new(),
            logged: Mutex::default(),
        }))
    }

    pub fn dir(&self) -> &Path {
        &self.0.cfg.dir
    }

    fn tmp(&self) -> PathBuf {
        self.dir().join("tmp")
    }

    fn reports(&self) -> PathBuf {
        self.dir().join("reports")
    }

    /// Starts a report. Nothing is kept unless it is [committed](Draft::commit).
    pub fn draft(&self, kind: Kind) -> io::Result<Draft> {
        let id = fs::read_to_string("/proc/sys/kernel/random/uuid")?;
        self.draft_as(kind, id.trim().to_owned())
    }

    /// Like [`draft`](Self::draft), with a `report_id` of the caller's.
    pub fn draft_as(&self, kind: Kind, id: String) -> io::Result<Draft> {
        self.free_up(0, kind.room(false), false)?;
        let dir = self.tmp().join(&id);
        DirBuilder::new().mode(0o700).create(&dir)?;
        Ok(Draft {
            spool: self.clone(),
            kind,
            id,
            dir,
        })
    }

    /// Complete reports, oldest first.
    pub fn list(&self) -> io::Result<Vec<Entry>> {
        Ok(self.scan()?.0)
    }

    fn scan(&self) -> io::Result<(Vec<Entry>, Vec<Damaged>)> {
        let (mut entries, mut damaged) = (Vec::new(), Vec::new());
        for dir in fs::read_dir(self.reports())? {
            let dir = dir?;
            match entry(&dir) {
                Ok(e) => entries.push(e),
                // Evicted while we looked.
                Err(_) if is_gone(&dir.path()) => {}
                Err(why) => damaged.push(Damaged {
                    name: dir.file_name(),
                    bytes: size_of_any(&dir.path()),
                    why,
                }),
            }
        }
        entries.sort_by_key(|e| e.seq);
        Ok((entries, damaged))
    }

    /// Those that were not damaged the last time.
    fn newly_damaged<'a>(&self, damaged: &'a [Damaged]) -> Vec<&'a Damaged> {
        let mut logged = self.0.logged.lock().unwrap_or_else(PoisonError::into_inner);
        logged.retain(|n| damaged.iter().any(|d| d.name == *n));
        let new = |d: &&Damaged| logged.insert(d.name.clone());
        damaged.iter().filter(new).collect()
    }

    pub fn path(&self, e: &Entry) -> PathBuf {
        self.reports().join(&e.name)
    }

    /// Deletes a report; fine if it is gone already.
    pub fn remove(&self, e: &Entry) -> io::Result<()> {
        self.discard(e.name.as_ref())
    }

    fn discard(&self, name: &OsStr) -> io::Result<()> {
        let tmp = self.tmp().join(name);
        let delete = || match fs::symlink_metadata(&tmp)?.is_dir() {
            true => fs::remove_dir_all(&tmp),
            false => fs::remove_file(&tmp),
        };
        match fs::rename(self.reports().join(name), &tmp).and_then(|()| delete()) {
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(()),
            r => r,
        }
    }

    pub async fn added(&self) {
        self.0.added.notified().await;
    }

    /// Whether a report looks older than the age limit.
    pub fn is_over_age(&self, e: &Entry) -> bool {
        let days = self.0.cfg.max_age_days;
        days > 0 && e.age() > Duration::from_secs(days.saturating_mul(86_400))
    }

    /// Deletes a report over the age limit.
    pub fn expire(&self, e: &Entry) -> io::Result<()> {
        self.evict(e, "it is over spool.max_age_days")
    }

    /// Evicts until the spool is within its size and free-space limits beside a
    /// draft of `draft` bytes that is already on disk. Fails if that can't be
    /// done.
    pub fn make_room(&self, draft: u64) -> io::Result<()> {
        self.free_up(draft, Room::Any, false)
    }

    /// Heartbeats go first, then cores, then the rest. A draft only displaces what
    /// its `room` allows, and nothing at all if it can't fit.
    ///
    /// While a core is `growing`, only the free space is kept up: it may still be
    /// refused, and then nothing should have been evicted for `max_bytes`.
    fn free_up(&self, draft: u64, room: Room, growing: bool) -> io::Result<()> {
        let cfg = &self.0.cfg;
        let (mut entries, mut damaged) = self.scan()?;
        for d in self.newly_damaged(&damaged) {
            eprintln!(
                "<4>{} is no readable report, and is deleted when its space is needed: {}",
                self.reports().join(&d.name).display(),
                d.why
            );
        }
        let kept = |e: &&Entry| match room {
            Room::Heartbeat => !e.is_heartbeat(),
            Room::Core => !e.is_heartbeat() && !e.core,
            Room::Any => false,
        };
        let kept: u64 = entries.iter().filter(kept).map(|e| e.bytes).sum();
        let mut used: u64 = entries.iter().map(|e| e.bytes).sum::<u64>()
            + damaged.iter().map(|d| d.bytes).sum::<u64>();
        // Read once and then counted up: some filesystems free space only later,
        // and asking them again would evict everything.
        let mut free = match cfg.min_free_bytes {
            0 => u64::MAX,
            _ => (self.0.free)(self.dir())?,
        };
        let max = match cfg.max_bytes {
            0 => u64::MAX,
            max => max,
        };
        let full = || {
            io::Error::new(
                ErrorKind::StorageFull,
                "no room within spool.max_bytes and spool.min_free_bytes",
            )
        };
        if room != Room::Any
            && (kept.saturating_add(draft) > max
                || free.saturating_add(used - kept) < cfg.min_free_bytes)
        {
            return Err(full());
        }
        while (!growing && used.saturating_add(draft) > max) || free < cfg.min_free_bytes {
            if let Some(d) = damaged.pop() {
                // One that can't be deleted must not cost the others their place.
                used -= d.bytes;
                if self.discard(&d.name).is_ok() {
                    free = free.saturating_add(d.bytes);
                }
                continue;
            }
            let heartbeat = entries.iter().position(Entry::is_heartbeat);
            let first = heartbeat.or_else(|| match room {
                Room::Heartbeat => None,
                _ => entries.iter().position(|e| e.core),
            });
            // With only small reports left, they go if that is enough.
            let enough = draft <= max && free.saturating_add(used) >= cfg.min_free_bytes;
            let victim = match first {
                Some(i) => i,
                None if room == Room::Any && enough && !entries.is_empty() => 0,
                None => return Err(full()),
            };
            let e = entries.remove(victim);
            self.evict(&e, "the spool is full")?;
            used -= e.bytes;
            free = free.saturating_add(e.bytes);
        }
        Ok(())
    }

    fn evict(&self, e: &Entry, why: &str) -> io::Result<()> {
        self.remove(e)?;
        eprintln!("<4>deleted {} report {} unsent: {why}", e.kind, e.id);
        Ok(())
    }
}

/// Fails for anything that is not a whole report.
fn entry(dir: &fs::DirEntry) -> io::Result<Entry> {
    let not_ours = || io::Error::new(ErrorKind::InvalidData, "not a report's name");
    let name = dir.file_name().into_string().map_err(|_| not_ours())?;
    let mut parts = name.splitn(3, '-');
    let (Some(Ok(seq)), Some(kind), Some(id)) = (
        parts.next().map(str::parse),
        parts.next().map(str::to_owned),
        parts.next().map(str::to_owned),
    ) else {
        return Err(not_ours());
    };
    let path = dir.path();
    let bytes = size(&path)?;
    let report = fs::metadata(path.join(REPORT))
        .map_err(|e| io::Error::new(e.kind(), format!("{REPORT}: {e}")))?;
    Ok(Entry {
        seq,
        kind,
        id,
        bytes,
        core: path.join(COREDUMP).exists(),
        created: report.modified()?,
        name,
    })
}

fn is_gone(path: &Path) -> bool {
    fs::symlink_metadata(path).is_err_and(|e| e.kind() == ErrorKind::NotFound)
}

/// Counts whole 4 KiB blocks, as small files take that much on most filesystems.
fn size(dir: &Path) -> io::Result<u64> {
    let mut bytes = 0;
    for f in fs::read_dir(dir)? {
        bytes += f?.metadata()?.len().next_multiple_of(4096);
    }
    Ok(bytes)
}

/// Like [`size`] for whatever is there, as far as it can be read.
fn size_of_any(path: &Path) -> u64 {
    match fs::symlink_metadata(path) {
        Ok(m) if m.is_dir() => fs::read_dir(path).map_or(0, |files| {
            files.flatten().map(|f| size_of_any(&f.path())).sum()
        }),
        Ok(m) => m.len().next_multiple_of(4096),
        Err(_) => 0,
    }
}

/// A report being written. Dropping it deletes it.
pub struct Draft {
    spool: Spool,
    kind: Kind,
    id: String,
    dir: PathBuf,
}

impl Draft {
    /// Compresses an ELF core from `src`. After an error the draft is as it was
    /// before, so the crash can still be sent with a stacktrace alone. A core over
    /// `spool.max_core_bytes`, or that can't fit, is `StorageFull`.
    pub fn coredump(&mut self, src: impl Read) -> io::Result<()> {
        self.write_core(src).inspect_err(|_| {
            let _ = fs::remove_file(self.dir.join(COREDUMP));
        })
    }

    fn write_core(&self, mut src: impl Read) -> io::Result<()> {
        let file = File::create(self.dir.join(COREDUMP))?;
        let mut gz = GzEncoder::new(file, Compression::fast());
        let mut buf = vec![0; 64 * 1024];
        let mut checked = 0;
        loop {
            let n = match src.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => n,
                Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                Err(e) => return Err(e),
            };
            gz.write_all(&buf[..n])?;
            let len = self.core_len(gz.get_ref())?;
            if len - checked >= CHECK_EVERY {
                self.spool.free_up(size(&self.dir)?, Room::Core, true)?;
                checked = len;
            }
        }
        let file = gz.finish()?;
        self.core_len(&file)?;
        file.sync_all()?;
        // `commit` makes the rest of the room.
        self.spool.free_up(size(&self.dir)?, Room::Core, true)
    }

    /// Fails over the limit for one core.
    fn core_len(&self, file: &File) -> io::Result<u64> {
        let (len, max) = (file.metadata()?.len(), self.spool.0.cfg.max_core_bytes);
        if max > 0 && len > max {
            return Err(io::Error::new(
                ErrorKind::StorageFull,
                "the core is over spool.max_core_bytes",
            ));
        }
        Ok(len)
    }

    /// raptor's stacktrace JSON object.
    pub fn stacktrace(&mut self, json: &[u8]) -> io::Result<()> {
        self.write(STACKTRACE, json)
    }

    /// The last log lines. Only the last 1 MiB is kept.
    pub fn log(&mut self, text: &[u8]) -> io::Result<()> {
        self.write(LOG, &text[text.len().saturating_sub(LOG_MAX)..])
    }

    fn write(&self, name: &str, bytes: &[u8]) -> io::Result<()> {
        let mut f = File::create(self.dir.join(name))?;
        f.write_all(bytes)?;
        f.sync_all()
    }

    /// Hands the finished report to the uploader. `body` is the crash manifest or
    /// the reboot or heartbeat body, without the `report_id`.
    pub fn commit(self, body: Value) -> io::Result<()> {
        self.prepare(body)?;
        self.publish()
    }

    /// Everything that comes before the rename.
    fn prepare(&self, mut body: Value) -> io::Result<()> {
        let object = body.as_object_mut().ok_or(ErrorKind::InvalidInput)?;
        object.insert("report_id".into(), self.id.clone().into());
        self.write(REPORT, body.to_string().as_bytes())?;
        let core = self.dir.join(COREDUMP).exists();
        self.spool
            .free_up(size(&self.dir)?, self.kind.room(core), false)?;
        File::open(&self.dir)?.sync_all()
    }

    fn publish(self) -> io::Result<()> {
        let reports = self.spool.reports();
        let entries = self.spool.list()?;
        if let Kind::Heartbeat = self.kind {
            let waiting: Vec<_> = entries.iter().filter(|e| e.is_heartbeat()).collect();
            let over = (waiting.len() + 1).saturating_sub(HEARTBEATS_MAX);
            for e in &waiting[..over] {
                self.spool.evict(e, "too many are waiting")?;
            }
        }
        let seq = entries.last().map_or(0, |e| e.seq) + 1;
        let name = format!("{seq:010}-{}-{}", self.kind.as_str(), self.id);
        fs::rename(&self.dir, reports.join(name))?;
        File::open(reports)?.sync_all()?;
        self.spool.0.added.notify_one();
        Ok(())
    }
}

impl Drop for Draft {
    fn drop(&mut self) {
        // Nothing is there after the rename.
        let _ = fs::remove_dir_all(&self.dir);
    }
}

/// Bytes an unprivileged process could still write.
fn available_space(dir: &Path) -> io::Result<u64> {
    let fs = rustix::fs::statvfs(dir)?;
    Ok(fs.f_bavail.saturating_mul(fs.f_frsize))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::fs::Permissions;
    use std::os::unix::fs::PermissionsExt;
    use std::process::Command;
    use std::time::Instant;
    use tempfile::TempDir;

    const BLOCK: u64 = 4096;

    fn cfg(dir: &Path) -> SpoolConfig {
        SpoolConfig {
            dir: dir.into(),
            max_bytes: 0,
            max_core_bytes: 0,
            max_age_days: 0,
            min_free_bytes: 0,
        }
    }

    /// Without limits, other than those set by `edit`.
    fn spool(edit: impl FnOnce(&mut SpoolConfig)) -> (Spool, TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let mut cfg = cfg(dir.path());
        edit(&mut cfg);
        (Spool::open(cfg).unwrap(), dir)
    }

    /// Takes one block.
    fn reboot(s: &Spool, name: &str) -> io::Result<()> {
        s.draft(Kind::Reboot)?.commit(json!({"boot_id": name}))
    }

    /// Takes two blocks.
    fn crash(s: &Spool, name: &str) -> io::Result<()> {
        let mut d = s.draft(Kind::Crash)?;
        d.coredump(&b"core"[..])?;
        d.commit(json!({"boot_id": name}))
    }

    /// The `boot_id`s in the spool, oldest first.
    fn names(s: &Spool) -> Vec<String> {
        let name = |e: &Entry| {
            let raw = fs::read(s.path(e).join(REPORT)).unwrap();
            let v: Value = serde_json::from_slice(&raw).unwrap();
            assert_eq!(v["report_id"], *e.id);
            v["boot_id"].as_str().unwrap().to_owned()
        };
        s.list().unwrap().iter().map(name).collect()
    }

    fn is_full(r: io::Result<()>) -> bool {
        r.is_err_and(|e| e.kind() == ErrorKind::StorageFull)
    }

    /// Bytes that don't compress.
    fn noise(len: u64) -> impl Read {
        File::open("/dev/urandom").unwrap().take(len)
    }

    /// Bytes in the whole spool, drafts included.
    fn blocks(dir: &Path) -> io::Result<u64> {
        let mut n = 0;
        for top in ["tmp", "reports"] {
            for d in fs::read_dir(dir.join(top))? {
                n += size(&d?.path())?;
            }
        }
        Ok(n)
    }

    #[test]
    fn a_full_spool_loses_its_oldest_cores_first() {
        let (s, _dir) = spool(|c| c.max_bytes = 6 * BLOCK);
        reboot(&s, "r1").unwrap();
        crash(&s, "c1").unwrap();
        crash(&s, "c2").unwrap();
        reboot(&s, "r2").unwrap();
        assert_eq!(names(&s), ["r1", "c1", "c2", "r2"]);
        reboot(&s, "r3").unwrap();
        assert_eq!(names(&s), ["r1", "c2", "r2", "r3"]);
        crash(&s, "c3").unwrap();
        assert_eq!(names(&s), ["r1", "r2", "r3", "c3"]);
        for r in ["r4", "r5", "r6", "r7"] {
            reboot(&s, r).unwrap();
        }
        assert_eq!(names(&s), ["r2", "r3", "r4", "r5", "r6", "r7"]);
    }

    #[test]
    fn a_core_that_does_not_fit_leaves_the_rest_of_its_report() {
        let (s, _dir) = spool(|c| c.max_bytes = 3 << 20);
        reboot(&s, "r").unwrap();
        let mut d = s.draft(Kind::Crash).unwrap();
        // Refused on the way, not after filling the disk.
        assert!(is_full(d.coredump(noise(1 << 40))));
        assert_eq!(size(&d.dir).unwrap(), 0);
        d.stacktrace(b"{}").unwrap();
        d.commit(json!({"boot_id": "c"})).unwrap();
        assert_eq!(names(&s), ["r", "c"]);
        assert!(!s.list().unwrap()[1].core);
    }

    #[test]
    fn a_core_over_its_own_limit_leaves_the_rest_of_its_report() {
        let (s, _dir) = spool(|c| c.max_core_bytes = 1 << 20);
        let mut d = s.draft(Kind::Crash).unwrap();
        assert!(is_full(d.coredump(noise(4 << 20))));
        // Below the size of one look at the limits, and only just over.
        assert!(is_full(d.coredump(noise(1 << 20))));
        assert_eq!(size(&d.dir).unwrap(), 0);
        d.stacktrace(b"{}").unwrap();
        d.commit(json!({"boot_id": "trace"})).unwrap();
        // The limit is on what is sent.
        let mut d = s.draft(Kind::Crash).unwrap();
        d.coredump(io::repeat(0).take(8 << 20)).unwrap();
        d.commit(json!({"boot_id": "core"})).unwrap();
        assert_eq!(names(&s), ["trace", "core"]);
        let cores: Vec<_> = s.list().unwrap().iter().map(|e| e.core).collect();
        assert_eq!(cores, [false, true]);
    }

    #[test]
    fn a_refused_core_evicts_nothing_for_the_size_limit() {
        let (s, _dir) = spool(|c| c.max_bytes = 8 << 20);
        for name in ["c1", "c2", "c3"] {
            crash(&s, name).unwrap();
        }
        let mut d = s.draft(Kind::Crash).unwrap();
        assert!(is_full(d.coredump(noise(20 << 20))));
        assert_eq!(names(&s), ["c1", "c2", "c3"]);
        // One that fits takes its room when it is committed, not before.
        d.coredump(noise((8 << 20) - 4 * BLOCK)).unwrap();
        assert_eq!(names(&s), ["c1", "c2", "c3"]);
        d.commit(json!({"boot_id": "c4"})).unwrap();
        assert_eq!(names(&s), ["c4"]);
    }

    #[test]
    fn a_growing_core_keeps_the_disk_free_and_evicts_only_if_that_is_enough() {
        // Leaves 384 blocks for the spool, or 1.5 MiB.
        const DISK: u64 = 1384 * BLOCK;
        let (mut s, _dir) = spool(|c| c.min_free_bytes = 1000 * BLOCK);
        Arc::get_mut(&mut s.0).unwrap().free = |dir| Ok(DISK - blocks(dir)?);
        crash(&s, "c1").unwrap();
        let mut d = s.draft(Kind::Crash).unwrap();
        // Too large by far when the limits are looked at after 2 MiB.
        assert!(is_full(d.coredump(noise(20 << 20))));
        assert_eq!(names(&s), ["c1"]);
        // This one needs what c1 takes, also before it is committed.
        d.coredump(noise(382 * BLOCK)).unwrap();
        assert!(names(&s).is_empty());
        assert!(DISK - blocks(s.dir()).unwrap() >= 1000 * BLOCK);
    }

    #[test]
    fn low_disk_space_evicts_only_what_helps() {
        // A disk of 10 blocks with nothing else on it, of which 6 stay free.
        let (mut s, _dir) = spool(|c| c.min_free_bytes = 6 * BLOCK);
        let set = |s: &mut Spool, free| Arc::get_mut(&mut s.0).unwrap().free = free;
        set(&mut s, |dir| Ok(10 * BLOCK - blocks(dir)?));
        crash(&s, "c1").unwrap();
        reboot(&s, "r1").unwrap();
        crash(&s, "c2").unwrap();
        assert_eq!(names(&s), ["r1", "c2"]);
        // Something else fills the disk: the core goes, the small one would not help.
        set(&mut s, |_| Ok(0));
        assert!(is_full(s.make_room(0)));
        assert_eq!(names(&s), ["r1"]);
        assert!(is_full(reboot(&s, "r2")));
        assert_eq!(names(&s), ["r1"]);
    }

    #[test]
    fn heartbeats_go_first_and_displace_only_each_other() {
        let heartbeat =
            |s: &Spool, name: &str| s.draft(Kind::Heartbeat)?.commit(json!({"boot_id": name}));
        let (s, _dir) = spool(|c| c.max_bytes = 6 * BLOCK);
        crash(&s, "c1").unwrap();
        reboot(&s, "r1").unwrap();
        for h in ["h1", "h2", "h3", "h4"] {
            heartbeat(&s, h).unwrap();
        }
        assert_eq!(names(&s), ["c1", "r1", "h2", "h3", "h4"]);
        reboot(&s, "r2").unwrap();
        crash(&s, "c2").unwrap();
        assert_eq!(names(&s), ["c1", "r1", "r2", "c2"]);
        assert!(is_full(heartbeat(&s, "h5")));
        assert_eq!(names(&s), ["c1", "r1", "r2", "c2"]);

        // The same with a disk that something else has filled.
        let (mut s, _dir) = spool(|c| c.min_free_bytes = BLOCK);
        crash(&s, "c1").unwrap();
        heartbeat(&s, "h1").unwrap();
        Arc::get_mut(&mut s.0).unwrap().free = |_| Ok(0);
        assert!(heartbeat(&s, "h2").is_err());
        assert_eq!(names(&s), ["c1"]);
    }

    #[test]
    fn heartbeats_that_nobody_takes_have_an_end() {
        let (s, _dir) = spool(|_| {});
        crash(&s, "c1").unwrap();
        let heartbeat = |name: &str| {
            let d = s.draft(Kind::Heartbeat).unwrap();
            d.commit(json!({"boot_id": name})).unwrap();
        };
        // Not all through `commit`, which syncs each of them.
        for seq in 2..=HEARTBEATS_MAX {
            let dir = s.reports().join(format!("{seq:010}-heartbeats-{seq}"));
            fs::create_dir(&dir).unwrap();
            let body = json!({"boot_id": "old", "report_id": seq.to_string()});
            fs::write(dir.join(REPORT), body.to_string()).unwrap();
        }
        heartbeat("h1");
        assert_eq!(s.list().unwrap().len(), HEARTBEATS_MAX + 1);
        heartbeat("h2");
        heartbeat("h3");
        let names = names(&s);
        assert_eq!(names.len(), HEARTBEATS_MAX + 1);
        assert_eq!(names[0], "c1");
        assert_eq!(names[HEARTBEATS_MAX - 3..], ["old", "h1", "h2", "h3"]);
        assert_eq!(s.list().unwrap()[1].id, "4");
    }

    #[test]
    fn age_counts_only_when_asked() {
        let (s, _dir) = spool(|c| c.max_age_days = 30);
        for (name, days) in [("old", 31), ("new", 29)] {
            reboot(&s, name).unwrap();
            let e = s.list().unwrap().pop().unwrap();
            let f = File::open(s.path(&e).join(REPORT)).unwrap();
            f.set_modified(SystemTime::now() - Duration::from_secs(days * 86_400))
                .unwrap();
        }
        reboot(&s, "now").unwrap();
        assert_eq!(names(&s), ["old", "new", "now"]);
        for e in s.list().unwrap().iter().filter(|e| s.is_over_age(e)) {
            s.expire(e).unwrap();
        }
        assert_eq!(names(&s), ["new", "now"]);
    }

    #[test]
    fn what_is_no_report_blocks_nothing_and_goes_first() {
        let (s, dir) = spool(|c| c.max_bytes = 8 * BLOCK);
        crash(&s, "c1").unwrap();
        let path = |name: &str| s.reports().join(name);
        fs::write(path("1-a-b"), "a file").unwrap();
        fs::write(path("junk"), "a file").unwrap();
        fs::create_dir(path("2-crashes-x")).unwrap();
        fs::write(path("2-crashes-x").join(COREDUMP), "no report.json").unwrap();
        // Can't be read, nor deleted, except by root.
        fs::create_dir(path("3-crashes-y")).unwrap();
        let mode = |m| fs::set_permissions(path("3-crashes-y"), Permissions::from_mode(m));
        mode(0o000).unwrap();
        let count = || fs::read_dir(s.reports()).unwrap().count();

        // `raptord status` changes nothing.
        let mut limits = cfg(dir.path());
        limits.max_bytes = 1;
        let text = crate::status::render(&Spool::view(limits)).unwrap();
        assert!(text.contains("1 reports, 8 KiB"), "{text}");
        assert_eq!(count(), 5);

        let damaged = s.scan().unwrap().1;
        assert_eq!(s.newly_damaged(&damaged).len(), 4);
        assert_eq!(s.newly_damaged(&damaged).len(), 0);

        // 5 of 8 blocks are in use, 3 of them by what is no report.
        crash(&s, "c2").unwrap();
        assert_eq!(count(), 6);
        crash(&s, "c3").unwrap();
        reboot(&s, "r1").unwrap();
        assert_eq!(names(&s), ["c1", "c2", "c3", "r1"]);
        reboot(&s, "r2").unwrap();
        assert_eq!(names(&s), ["c1", "c2", "c3", "r1", "r2"]);
        assert!(
            ["1-a-b", "junk", "2-crashes-x"]
                .iter()
                .all(|n| !path(n).exists())
        );
        let _ = mode(0o700);
    }

    #[test]
    fn a_leftover_that_can_not_be_deleted_does_not_stop_the_start() {
        let (s, dir) = spool(|_| {});
        let stuck = s.tmp().join("stuck");
        fs::create_dir(&stuck).unwrap();
        fs::write(stuck.join(LOG), "").unwrap();
        fs::set_permissions(&stuck, Permissions::from_mode(0o000)).unwrap();
        let s = Spool::open(cfg(dir.path())).unwrap();
        reboot(&s, "r").unwrap();
        assert_eq!(names(&s), ["r"]);
        let _ = fs::set_permissions(&stuck, Permissions::from_mode(0o700));
    }

    #[test]
    fn a_long_log_keeps_its_end() {
        let (s, _dir) = spool(|_| {});
        let mut d = s.draft(Kind::Crash).unwrap();
        let mut text = vec![b'a'; LOG_MAX];
        text.extend(b"the end");
        d.log(&text).unwrap();
        assert!(fs::read(d.dir.join(LOG)).unwrap() == text[7..]);
        d.log(b"short").unwrap();
        assert_eq!(fs::read(d.dir.join(LOG)).unwrap(), b"short");
    }

    #[test]
    fn a_dropped_draft_and_a_body_that_is_no_object_leave_nothing() {
        let (s, _dir) = spool(|_| {});
        drop(s.draft(Kind::Reboot).unwrap());
        assert!(s.draft(Kind::Reboot).unwrap().commit(json!([])).is_err());
        assert!(names(&s).is_empty());
        assert_eq!(fs::read_dir(s.tmp()).unwrap().count(), 0);
    }

    #[test]
    fn a_kill_between_write_and_rename_leaves_no_half_report() {
        const CHILD: &str = "RAPTORD_TEST_KILLED_IN";
        if let Some(dir) = std::env::var_os(CHILD) {
            let dir = PathBuf::from(dir);
            let mut d = Spool::view(cfg(&dir)).draft(Kind::Crash).unwrap();
            d.coredump(&b"core"[..]).unwrap();
            d.prepare(json!({"boot_id": "half"})).unwrap();
            File::create(dir.join("written")).unwrap();
            std::thread::sleep(Duration::from_secs(60));
            return;
        }
        let (s, dir) = spool(|_| {});
        reboot(&s, "whole").unwrap();
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args(["--exact"])
            .arg("spool::tests::a_kill_between_write_and_rename_leaves_no_half_report")
            .env(CHILD, dir.path())
            .spawn()
            .unwrap();
        let started = Instant::now();
        while !dir.path().join("written").exists() && started.elapsed().as_secs() < 20 {
            std::thread::sleep(Duration::from_millis(5));
        }
        child.kill().unwrap();
        child.wait().unwrap();
        let left = fs::read_dir(s.tmp()).unwrap().next().unwrap().unwrap();
        assert!(left.path().join(COREDUMP).exists() && left.path().join(REPORT).exists());

        assert_eq!(names(&s), ["whole"]);
        let s = Spool::open(cfg(dir.path())).unwrap();
        assert_eq!(names(&s), ["whole"]);
        assert_eq!(fs::read_dir(s.tmp()).unwrap().count(), 0);
    }

    #[test]
    fn available_space_is_read() {
        let free = available_space(Path::new(env!("CARGO_MANIFEST_DIR"))).unwrap();
        assert!(free > 0 && free < 1 << 60, "{free}");
    }
}
