//! `fixtures/proc` is from a VM with 4 CPUs; it has no thermal zones, so those are
//! made up.

use super::*;
use serde_json::Value;
use std::path::Path;
use std::time::Instant;
use tempfile::TempDir;

const MIN: u64 = 60_000;
const HOUR: u64 = 60 * MIN;
/// 2026.
const T0: u64 = 1_798_600_000_000;

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("src/heartbeat/fixtures")
}

/// As after a start of `raptord` in the boot `boot`.
fn start(dir: &TempDir, boot: &str, crashes: &Arc<AtomicU64>) -> Heartbeat {
    let version = dir.path().join("version");
    fs::write(&version, "1.0\n").unwrap();
    let cfg = Config::parse(&format!(
        "url = \"http://r\"\ncontroller_id = \"d\"\nsoftware_version_file = {version:?}\n\
         [heartbeat.disks]\nroot = \"/\"\ndata = {:?}\ngone = \"/no/such/disk\"\n\
         [spool]\ndir = {:?}\nmin_free_bytes = 0\n",
        fixtures(),
        dir.path()
    ))
    .unwrap();
    let spool = Spool::open(cfg.spool.clone()).unwrap();
    let mut h = Heartbeat::in_boot(&cfg, spool, crashes.clone(), boot.into(), fixtures());
    let fake = dir.path().join("systemctl");
    if !fake.exists() {
        let script = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/systemctl");
        std::os::unix::fs::symlink(script, &fake).unwrap();
    }
    h.systemctl = fake.into();
    h
}

fn at(uptime_ms: u64, time_ms: u64) -> Now {
    Now { uptime_ms, time_ms }
}

fn beats(h: &Heartbeat) -> Vec<Value> {
    let read = |e| fs::read(h.spool.path(&e).join("report.json")).unwrap();
    let entries = h.spool.list().unwrap().into_iter();
    entries
        .map(|e| serde_json::from_slice(&read(e)).unwrap())
        .collect()
}

/// Minutes of `time` since [`T0`], `duration_ms` and `uptime_ms`, and `crashes`.
fn spans(h: &Heartbeat) -> Vec<[i64; 4]> {
    let of = |b: Value| {
        let n = |key: &str| b[key].as_i64().unwrap();
        let min = MIN as i64;
        [
            (n("time") - T0 as i64) / min,
            n("duration_ms") / min,
            n("uptime_ms") / min,
            n("crashes"),
        ]
    };
    beats(h).into_iter().map(of).collect()
}

#[tokio::test]
async fn a_heartbeat_has_a_value_from_each_source() {
    let dir = tempfile::tempdir().unwrap();
    let mut h = start(&dir, "b1", &Arc::default());
    h.step(at(HOUR - 1, T0)).await;
    assert!(beats(&h).is_empty());
    h.step(at(HOUR, T0)).await;
    let mut beat = beats(&h).remove(0);
    assert!(beat.as_object_mut().unwrap().remove("report_id").is_some());
    let root = beat["metrics"]["disk_used_pct_root"].take();
    assert!((0.0..=100.0).contains(&root.as_f64().unwrap()));
    // No `data`: it is a directory, but no mount point.
    let expected = json!({
        "boot_id": "b1", "time": T0, "duration_ms": HOUR, "uptime_ms": HOUR,
        "crashes": 0, "software_version": "1.0",
        "metrics": {
            "cpu_used_pct": 26.9, "memory_used_pct": 12.8, "temperature_max_c": 71.5,
            "disk_used_pct_root": null, "failed_units": 2.0
        }
    });
    assert_eq!(beat, expected);
}

#[tokio::test]
async fn cpu_is_an_average_and_the_others_the_highest_of_the_interval() {
    let dir = tempfile::tempdir().unwrap();
    let root = tempfile::tempdir().unwrap();
    let zone = root.path().join("sys/class/thermal/thermal_zone0");
    fs::create_dir_all(&zone).unwrap();
    fs::create_dir(root.path().join("proc")).unwrap();
    let set = |idle: u64, available: u64, milli: &str| {
        let stat = format!("cpu  {} 0 0 {idle} 0 0 0 0 0 0\n", 1000 - idle);
        fs::write(root.path().join("proc/stat"), stat).unwrap();
        let mem = format!("MemTotal: 100 kB\nMemAvailable: {available} kB\n");
        fs::write(root.path().join("proc/meminfo"), mem).unwrap();
        fs::write(zone.join("temp"), milli).unwrap();
    };
    let mut h = start(&dir, "b1", &Arc::default());
    h.root = root.path().into();
    let mut metrics = async |uptime_ms| {
        h.step(at(uptime_ms, T0)).await;
        let last = beats(&h).pop().unwrap_or_default();
        let m = |key: &str| last["metrics"][key].as_f64();
        (
            m("cpu_used_pct"),
            m("memory_used_pct"),
            m("temperature_max_c"),
        )
    };
    set(700, 10, "80000\n");
    metrics(MIN).await;
    set(700, 60, "-5000\n");
    let first = metrics(HOUR).await;
    assert_eq!(first, (Some(30.0), Some(90.0), Some(80.0)));
    // No tick has passed, and the peaks were in the first hour.
    let second = metrics(2 * HOUR).await;
    assert_eq!(second, (None, Some(40.0), Some(-5.0)));
    fs::write(
        root.path().join("proc/stat"),
        "cpu  400 0 0 1600 0 0 0 0 0 0\n",
    )
    .unwrap();
    assert_eq!(metrics(3 * HOUR).await.0, Some(10.0));
}

#[test]
fn disk_space_is_counted_as_df_does() {
    assert_eq!(metrics::used_pct(100, 40, 30), Some(100.0 * 60.0 / 90.0));
    assert_eq!(metrics::used_pct(100, 0, 0), Some(100.0));
    // Such as /proc.
    assert_eq!(metrics::used_pct(0, 0, 0), None);
    let error = metrics::disk(&fixtures()).unwrap_err().to_string();
    assert!(error.contains("nothing is mounted"), "{error}");
}

#[tokio::test]
async fn missing_sources_leave_only_their_metric_out() {
    let dir = tempfile::tempdir().unwrap();
    let mut h = start(&dir, "b1", &Arc::default());
    h.root = "/no/such/root".into();
    h.systemctl = "/no/such/systemctl".into();
    h.cfg.disks.remove("root");
    h.step(at(HOUR, T0)).await;
    h.step(at(2 * HOUR, T0 + HOUR)).await;
    assert_eq!(spans(&h), [[0, 60, 60, 0], [60, 60, 120, 0]]);
    assert_eq!(beats(&h)[0]["metrics"], json!({}));
    // Logged once, not every hour.
    assert_eq!(h.logged.len(), 6);
    // One that comes back is there again.
    h.root = fixtures();
    h.step(at(3 * HOUR, T0 + 2 * HOUR)).await;
    assert_eq!(beats(&h)[2]["metrics"]["memory_used_pct"], 12.8);
}

#[tokio::test]
async fn a_systemctl_that_hangs_is_not_waited_for() {
    let dir = tempfile::tempdir().unwrap();
    let h = start(&dir, "b1", &Arc::default());
    let secs = Duration::from_secs;
    assert_eq!(h.failed_units(secs(20)).await.unwrap(), 2.0);
    fs::write(dir.path().join("hang"), "").unwrap();
    let started = Instant::now();
    let error = h.failed_units(Duration::from_millis(100)).await;
    assert_eq!(error.unwrap_err().kind(), io::ErrorKind::TimedOut);
    assert!(started.elapsed() < secs(10));
}

#[tokio::test]
async fn setting_the_clock_changes_no_duration() {
    let dir = tempfile::tempdir().unwrap();
    let mut h = start(&dir, "b1", &Arc::default());
    // No RTC: 1970 until the network is up. Then it goes back by a day.
    h.step(at(HOUR, HOUR)).await;
    h.step(at(2 * HOUR, T0)).await;
    h.step(at(3 * HOUR, T0 - 24 * HOUR)).await;
    let day = 24 * 60;
    assert_eq!(spans(&h)[1..], [[0, 60, 120, 0], [-day, 60, 180, 0]]);
    let first = &beats(&h)[0];
    assert_eq!(
        (&first["time"], &first["duration_ms"]),
        (&json!(HOUR), &json!(HOUR))
    );
}

#[tokio::test]
async fn a_suspend_counts_up_to_a_day() {
    let dir = tempfile::tempdir().unwrap();
    let mut h = start(&dir, "b1", &Arc::default());
    h.step(at(30 * MIN, T0)).await;
    // Overdue when it wakes up: one heartbeat for all of it, and the next in an hour.
    h.step(at(9 * HOUR, T0)).await;
    h.step(at(10 * HOUR - 1, T0)).await;
    assert_eq!(spans(&h), [[0, 540, 540, 0]]);
    h.step(at(59 * HOUR, T0)).await;
    assert_eq!(spans(&h)[1], [0, 24 * 60, 59 * 60, 0]);
}

#[tokio::test]
async fn a_restart_neither_loses_time_nor_counts_it_twice() {
    let dir = tempfile::tempdir().unwrap();
    let crashes = Arc::new(AtomicU64::new(1));
    let mut h = start(&dir, "b1", &crashes);
    h.step(at(HOUR, T0)).await;
    // A clean stop spools the last bit.
    crashes.store(3, Ordering::Relaxed);
    h.beat(at(HOUR + 20 * MIN, T0), None);
    // Down for 5 minutes, then killed 10 minutes after the start. The collector has
    // yet to read again what was counted.
    let mut h = start(&dir, "b1", &Arc::new(AtomicU64::new(2)));
    h.step(at(HOUR + 25 * MIN, T0)).await;
    h.step(at(HOUR + 35 * MIN, T0)).await;
    let crashes = Arc::new(AtomicU64::new(2));
    let mut h = start(&dir, "b1", &crashes);
    h.step(at(2 * HOUR, T0)).await;
    h.step(at(2 * HOUR + 20 * MIN, T0)).await;
    crashes.store(4, Ordering::Relaxed);
    h.step(at(3 * HOUR + 20 * MIN, T0)).await;
    let first_boot = [
        [0, 60, 60, 1],
        [0, 20, 80, 2],
        [0, 60, 140, 0],
        [0, 60, 200, 1],
    ];
    assert_eq!(spans(&h), first_boot);

    // After a power cut an hour at most is missing, and the next boot starts at 0.
    let mut h = start(&dir, "b2", &Arc::default());
    h.step(at(HOUR, T0)).await;
    assert_eq!(spans(&h)[4..], [[0, 60, 60, 0]]);
}

#[tokio::test]
async fn a_heartbeat_that_can_not_be_written_is_in_the_next_one() {
    let dir = tempfile::tempdir().unwrap();
    let mut h = start(&dir, "b1", &Arc::new(AtomicU64::new(1)));
    let tmp = dir.path().join("tmp");
    fs::remove_dir(&tmp).unwrap();
    h.step(at(HOUR, T0)).await;
    fs::create_dir(&tmp).unwrap();
    // Not tried again every minute.
    h.step(at(HOUR + MIN, T0)).await;
    assert!(beats(&h).is_empty());
    h.step(at(2 * HOUR, T0)).await;
    assert_eq!(spans(&h), [[0, 120, 120, 1]]);
}
