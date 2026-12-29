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
use std::fs::{self, DirBuilder, File};
use std::io::{self, ErrorKind, Read, Write};
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime};
use tokio::sync::Notify;

pub const REPORT: &str = "report.json";
pub const COREDUMP: &str = "coredump";
pub const STACKTRACE: &str = "stacktrace";
pub const LOG: &str = "log";

/// How much of a core is written between two looks at the limits.
const CHECK_EVERY: u64 = 1 << 20;

/// What a report is about: the last segment of its upload path.
#[derive(Clone, Copy)]
pub enum Kind {
    Crash,
    Reboot,
}

impl Kind {
    pub fn as_str(self) -> &'static str {
        match self {
            Kind::Crash => "crashes",
            Kind::Reboot => "reboots",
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
        match fs::remove_dir_all(spool.tmp()) {
            Err(e) if e.kind() != ErrorKind::NotFound => return Err(e),
            _ => DirBuilder::new().mode(0o700).create(spool.tmp())?,
        }
        Ok(spool)
    }

    /// For reading beside a running daemon. Changes nothing.
    pub fn view(cfg: SpoolConfig) -> Self {
        Self(Arc::new(Inner {
            cfg,
            free: available_space,
            added: Notify::new(),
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
        self.make_room(0, false)?;
        let id = fs::read_to_string("/proc/sys/kernel/random/uuid")?
            .trim()
            .to_owned();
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
        let mut out = Vec::new();
        for dir in fs::read_dir(self.reports())? {
            let dir = dir?;
            match entry(&dir) {
                Ok(e) => out.extend(e),
                // Evicted while we looked.
                Err(e) if e.kind() == ErrorKind::NotFound => {}
                Err(e) => return Err(e),
            }
        }
        out.sort_by_key(|e| e.seq);
        Ok(out)
    }

    pub fn path(&self, e: &Entry) -> PathBuf {
        self.reports().join(&e.name)
    }

    /// Deletes a report; fine if it is gone already.
    pub fn remove(&self, e: &Entry) -> io::Result<()> {
        let tmp = self.tmp().join(&e.name);
        match fs::rename(self.path(e), &tmp).and_then(|()| fs::remove_dir_all(tmp)) {
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(()),
            r => r,
        }
    }

    pub async fn added(&self) {
        self.0.added.notified().await;
    }

    /// Deletes reports over the age limit.
    pub fn expire(&self) -> io::Result<()> {
        let days = self.0.cfg.max_age_days;
        if days > 0 {
            let max = Duration::from_secs(days.saturating_mul(86_400));
            for e in self.list()?.iter().filter(|e| e.age() > max) {
                self.evict(e, "it is over spool.max_age_days")?;
            }
        }
        Ok(())
    }

    /// Evicts until the spool is within its size and free-space limits beside a
    /// draft of `draft` bytes that is already on disk. Fails if that can't be
    /// done. A draft with a `core` never displaces a report without one.
    pub fn make_room(&self, draft: u64, core: bool) -> io::Result<()> {
        let cfg = &self.0.cfg;
        let mut entries = self.list()?;
        let mut used: u64 = entries.iter().map(|e| e.bytes).sum();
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
        while used.saturating_add(draft) > max || free < cfg.min_free_bytes {
            let oldest_core = entries.iter().position(|e| e.core);
            // With only small reports left, they go if that is enough.
            let enough = draft <= max && free.saturating_add(used) >= cfg.min_free_bytes;
            let victim = match oldest_core {
                Some(i) => i,
                None if !core && enough && !entries.is_empty() => 0,
                None => {
                    return Err(io::Error::new(
                        ErrorKind::StorageFull,
                        "no room within spool.max_bytes and spool.min_free_bytes",
                    ));
                }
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

/// `None` for a name this spool didn't write.
fn entry(dir: &fs::DirEntry) -> io::Result<Option<Entry>> {
    let name = dir.file_name().to_string_lossy().into_owned();
    let mut parts = name.splitn(3, '-');
    let (Some(Ok(seq)), Some(kind), Some(id)) = (
        parts.next().map(str::parse),
        parts.next().map(str::to_owned),
        parts.next().map(str::to_owned),
    ) else {
        return Ok(None);
    };
    let path = dir.path();
    Ok(Some(Entry {
        seq,
        kind,
        id,
        bytes: size(&path)?,
        core: path.join(COREDUMP).exists(),
        created: fs::metadata(path.join(REPORT))?.modified()?,
        name,
    }))
}

/// Counts whole 4 KiB blocks, as small files take that much on most filesystems.
fn size(dir: &Path) -> io::Result<u64> {
    let mut bytes = 0;
    for f in fs::read_dir(dir)? {
        bytes += f?.metadata()?.len().next_multiple_of(4096);
    }
    Ok(bytes)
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
    /// before, so the crash can still be sent with a stacktrace alone.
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
            let len = gz.get_ref().metadata()?.len();
            if len - checked >= CHECK_EVERY {
                self.spool.make_room(size(&self.dir)?, true)?;
                checked = len;
            }
        }
        gz.finish()?.sync_all()?;
        self.spool.make_room(size(&self.dir)?, true)
    }

    /// raptor's stacktrace JSON object.
    pub fn stacktrace(&mut self, json: &[u8]) -> io::Result<()> {
        self.write(STACKTRACE, json)
    }

    /// The last log lines, at most 1 MiB.
    pub fn log(&mut self, text: &[u8]) -> io::Result<()> {
        self.write(LOG, text)
    }

    fn write(&self, name: &str, bytes: &[u8]) -> io::Result<()> {
        let mut f = File::create(self.dir.join(name))?;
        f.write_all(bytes)?;
        f.sync_all()
    }

    /// Hands the finished report to the uploader. `body` is the crash manifest or
    /// the reboot body, without the `report_id`.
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
        self.spool.make_room(size(&self.dir)?, core)?;
        File::open(&self.dir)?.sync_all()
    }

    fn publish(self) -> io::Result<()> {
        let reports = self.spool.reports();
        let seq = self.spool.list()?.last().map_or(0, |e| e.seq) + 1;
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
    use std::process::Command;
    use std::time::Instant;
    use tempfile::TempDir;

    const BLOCK: u64 = 4096;

    fn cfg(dir: &Path) -> SpoolConfig {
        SpoolConfig {
            dir: dir.into(),
            max_bytes: 0,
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
    fn low_disk_space_evicts_only_what_helps() {
        // A disk of 10 blocks with nothing else on it, of which 6 stay free.
        let (mut s, _dir) = spool(|c| c.min_free_bytes = 6 * BLOCK);
        let set = |s: &mut Spool, free| Arc::get_mut(&mut s.0).unwrap().free = free;
        fn blocks(dir: &Path) -> io::Result<u64> {
            let mut n = 0;
            for top in ["tmp", "reports"] {
                for d in fs::read_dir(dir.join(top))? {
                    n += size(&d?.path())?;
                }
            }
            Ok(n)
        }
        set(&mut s, |dir| Ok(10 * BLOCK - blocks(dir)?));
        crash(&s, "c1").unwrap();
        reboot(&s, "r1").unwrap();
        crash(&s, "c2").unwrap();
        assert_eq!(names(&s), ["r1", "c2"]);
        // Something else fills the disk: the core goes, the small one would not help.
        set(&mut s, |_| Ok(0));
        assert!(is_full(s.make_room(0, false)));
        assert_eq!(names(&s), ["r1"]);
        assert!(is_full(reboot(&s, "r2")));
        assert_eq!(names(&s), ["r1"]);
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
        s.expire().unwrap();
        assert_eq!(names(&s), ["new", "now"]);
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
