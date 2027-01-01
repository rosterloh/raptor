//! The binary as systemd runs it.

use std::fs;
use std::io::{BufRead, BufReader, Read};
use std::net::TcpListener;
use std::os::unix::net::UnixDatagram;
use std::path::Path;
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};

const REPORT: &str = "reports/0000000001-reboots-0b6cf8a4-5d1e-4c57-9f3e-2f6d1c0a7b11";

fn raptord(dir: &Path, command: &str) -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_raptord"));
    c.args([command, "--config"]).arg(dir.join("config.toml"));
    c
}

fn status(dir: &Path) -> String {
    let Output { stdout, status, .. } = raptord(dir, "status").output().expect("raptord starts");
    assert!(status.success());
    String::from_utf8(stdout).expect("status prints UTF-8")
}

/// Stopped even when an assertion fails.
struct Daemon(Child);

impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn sigterm_ends_an_upload_at_once_and_keeps_the_report() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("daemon");
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join(REPORT)).unwrap();
    fs::write(dir.join(REPORT).join("report.json"), "{}").unwrap();
    let script = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/systemctl");
    std::os::unix::fs::symlink(script, dir.join("systemctl")).unwrap();
    let path = std::env::var("PATH").unwrap();
    // Takes the request and never answers.
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    let config = format!(
        "url = \"http://{}\"\ncontroller_id = \"dev-1\"\n\
         [coredump]\nenabled = false\n[heartbeat]\ninterval_secs = 0\n[spool]\ndir = {dir:?}\n\
         min_free_bytes = 0\n[upload]\ninitial_delay_secs = 0\n",
        server.local_addr().unwrap()
    );
    fs::write(dir.join("config.toml"), config).unwrap();
    // Relative, as a socket path has to be short.
    let notify = UnixDatagram::bind(dir.join("n")).unwrap();
    notify
        .set_read_timeout(Some(Duration::from_secs(20)))
        .unwrap();
    let state = || {
        let mut buf = [0; 64];
        let n = notify.recv(&mut buf).unwrap();
        String::from_utf8(buf[..n].to_vec()).unwrap()
    };

    let mut daemon = Daemon(
        raptord(&dir, "run")
            .current_dir(&dir)
            .env("NOTIFY_SOCKET", "n")
            .env("PATH", format!("{}:{path}", dir.display()))
            .stderr(Stdio::inherit())
            .spawn()
            .unwrap(),
    );
    assert_eq!(state(), "READY=1");
    let (mut upload, _) = server.accept().unwrap();
    let mut head = [0; 40];
    upload.read_exact(&mut head).unwrap();
    assert!(head.starts_with(b"POST /DEFAULT/diag/v1/dev-1/reboots "));

    let asked = Instant::now();
    let pid = daemon.0.id().to_string();
    assert!(Command::new("kill").arg(pid).status().unwrap().success());
    assert!(daemon.0.wait().unwrap().success());
    assert!(asked.elapsed() < Duration::from_secs(2));
    assert_eq!(state(), "STOPPING=1");

    let text = status(&dir);
    assert!(text.contains("1 reports, 4 KiB"), "{text}");
    assert!(text.contains("reboots    0b6cf8a4"), "{text}");
    assert!(text.contains("Last upload: none"), "{text}");
}

#[test]
fn sigterm_saves_the_position_after_a_crash_over_the_limit() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("position");
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let script = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/journalctl");
    std::os::unix::fs::symlink(script, dir.join("journalctl")).unwrap();
    let boot = fs::read_to_string("/proc/sys/kernel/random/boot_id").unwrap();
    let boot = boot.trim().replace('-', "");
    let entry = |n| {
        format!(
            "c{n} {boot} {{\"__CURSOR\":\"c{n}\",\"_BOOT_ID\":\"{boot}\",\"COREDUMP_PID\":\"1\",\
             \"COREDUMP_TIMESTAMP\":\"1\",\"COREDUMP_EXE\":\"/a\"}}\n"
        )
    };
    fs::write(dir.join("journal"), entry(1) + &entry(2)).unwrap();
    let config = format!(
        "url = \"http://127.0.0.1:1\"\ncontroller_id = \"dev-1\"\n\
         [coredump]\nattach_core = false\nmax_per_hour = 1\n\
         [spool]\ndir = {dir:?}\nmin_free_bytes = 0\n"
    );
    fs::write(dir.join("config.toml"), config).unwrap();
    let path = std::env::var("PATH").unwrap();
    let mut daemon = Daemon(
        raptord(&dir, "run")
            .env("PATH", format!("{}:{path}", dir.display()))
            .stderr(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let log = BufReader::new(daemon.0.stderr.take().unwrap());
    let mut log = log.lines().map(Result::unwrap);
    assert!(log.any(|l| l.contains("over coredump.max_per_hour")));
    let position = || fs::read_to_string(dir.join("coredump.toml")).unwrap();
    assert!(position().contains("cursor = \"c1\""));

    let pid = daemon.0.id().to_string();
    assert!(Command::new("kill").arg(pid).status().unwrap().success());
    assert!(daemon.0.wait().unwrap().success());
    assert!(position().contains("cursor = \"c2\""));
}

#[test]
fn sigterm_spools_the_last_heartbeat_at_once() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("heartbeat");
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    // Neither systemd nor the server answers.
    let script = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/systemctl");
    std::os::unix::fs::symlink(script, dir.join("systemctl")).unwrap();
    fs::write(dir.join("hang"), "").unwrap();
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    let config = format!(
        "url = \"http://{}\"\ncontroller_id = \"dev-1\"\n\
         [coredump]\nenabled = false\n[reboot]\nenabled = false\n\
         [spool]\ndir = {dir:?}\n\
         min_free_bytes = 0\n[upload]\ninitial_delay_secs = 0\n",
        server.local_addr().unwrap()
    );
    fs::write(dir.join("config.toml"), config).unwrap();
    let beats = || {
        let dirs = fs::read_dir(dir.join("reports")).into_iter().flatten();
        let mut beats: Vec<serde_json::Value> = dirs
            .map(|d| fs::read(d.unwrap().path().join("report.json")).unwrap())
            .map(|raw| serde_json::from_slice(&raw).unwrap())
            .collect();
        beats.sort_by_key(|b| b["uptime_ms"].as_u64());
        beats
    };
    let uptime_ms = || {
        let raw = fs::read_to_string("/proc/uptime").unwrap();
        (raw.split(' ').next().unwrap().parse::<f64>().unwrap() * 1000.0) as u64
    };
    let path = std::env::var("PATH").unwrap();
    // Relative, as a socket path has to be short.
    let notify = UnixDatagram::bind(dir.join("n")).unwrap();
    notify
        .set_read_timeout(Some(Duration::from_secs(20)))
        .unwrap();
    // The interval starts at boot, and after a restart where the last one ended.
    let mut start = 0;
    for n in 1..=2 {
        let mut daemon = Daemon(
            raptord(&dir, "run")
                .current_dir(&dir)
                .env("NOTIFY_SOCKET", "n")
                .env("PATH", format!("{}:{path}", dir.display()))
                .spawn()
                .unwrap(),
        );
        // It takes SIGTERM by then.
        let mut state = [0; 64];
        let len = notify.recv(&mut state).unwrap();
        assert_eq!(&state[..len], b"READY=1");
        let asked = Instant::now();
        let pid = daemon.0.id().to_string();
        assert!(Command::new("kill").arg(pid).status().unwrap().success());
        assert!(daemon.0.wait().unwrap().success());
        assert!(asked.elapsed() < Duration::from_secs(2));
        let len = notify.recv(&mut state).unwrap();
        assert_eq!(&state[..len], b"STOPPING=1");
        let beats = beats();
        assert_eq!(beats.len(), n);
        let last = beats.last().unwrap();
        let up = last["uptime_ms"].as_u64().unwrap();
        // `/proc/uptime` is cut to 10 ms, so it can be the lower one.
        assert!(uptime_ms().abs_diff(up) < 5000);
        assert_eq!(last["duration_ms"], (up - start).min(86_400_000));
        assert!(last["metrics"].get("failed_units").is_none());
        start = up;
    }
}

#[test]
fn a_reboot_is_reported_once_and_a_shutdown_remembered() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("reboot");
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let script = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/systemctl");
    std::os::unix::fs::symlink(script, dir.join("systemctl")).unwrap();
    let config = format!(
        "url = \"http://127.0.0.1:1\"\ncontroller_id = \"dev-1\"\n\
         [coredump]\nenabled = false\n[heartbeat]\ninterval_secs = 0\n\
         [spool]\ndir = {dir:?}\nmin_free_bytes = 0\n"
    );
    fs::write(dir.join("config.toml"), config).unwrap();
    let path = std::env::var("PATH").unwrap();
    // Relative, as a socket path has to be short.
    let notify = UnixDatagram::bind(dir.join("n")).unwrap();
    notify
        .set_read_timeout(Some(Duration::from_secs(20)))
        .unwrap();
    // Starts it, stops it and returns what it remembers.
    let run = || {
        let mut daemon = Daemon(
            raptord(&dir, "run")
                .current_dir(&dir)
                .env("NOTIFY_SOCKET", "n")
                .env("PATH", format!("{}:{path}", dir.display()))
                .spawn()
                .unwrap(),
        );
        let mut state = [0; 64];
        let len = notify.recv(&mut state).unwrap();
        assert_eq!(&state[..len], b"READY=1");
        let pid = daemon.0.id().to_string();
        assert!(Command::new("kill").arg(pid).status().unwrap().success());
        assert!(daemon.0.wait().unwrap().success());
        notify.recv(&mut state).unwrap();
        fs::read_to_string(dir.join("reboot.toml")).unwrap()
    };
    let reports = || fs::read_dir(dir.join("reports")).unwrap();
    assert!(run().contains("clean = false"));
    fs::write(dir.join("stopping"), "").unwrap();
    let state = run();
    assert!(state.contains("clean = true"));
    assert_eq!(reports().count(), 0);

    // As if that had been another boot. A reason file, as the machine this runs on may
    // have a watchdog.
    let mut reason = raptord(&dir, "reboot-reason");
    assert!(!reason.arg("because").output().unwrap().status.success());
    let mut reason = raptord(&dir, "reboot-reason");
    assert!(reason.arg("low_power").status().unwrap().success());
    let boot = fs::read_to_string("/proc/sys/kernel/random/boot_id").unwrap();
    let state = state.replace(boot.trim(), "0b6cf8a4-5d1e-4c57-9f3e-2f6d1c0a7b11");
    fs::write(dir.join("reboot.toml"), state).unwrap();
    for _ in 0..2 {
        run();
        let report = reports().map(|d| fs::read(d.unwrap().path().join("report.json")).unwrap());
        let reports: Vec<serde_json::Value> = report
            .map(|r| serde_json::from_slice(&r).unwrap())
            .collect();
        assert_eq!(reports.len(), 1);
        assert_eq!(reports[0]["reason"], "low_power");
        assert_eq!(reports[0]["report_id"], boot.trim());
    }
    assert!(!dir.join("reboot-reason").exists());
}

#[test]
fn a_systemctl_that_hangs_delays_the_exit_but_not_the_last_heartbeat() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("hang");
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let script = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/systemctl");
    std::os::unix::fs::symlink(script, dir.join("systemctl")).unwrap();
    fs::write(dir.join("hang"), "").unwrap();
    // Heartbeats and reboot reports are on by default.
    let config = format!(
        "url = \"http://127.0.0.1:1\"\ncontroller_id = \"dev-1\"\n\
         [coredump]\nenabled = false\n[spool]\ndir = {dir:?}\nmin_free_bytes = 0\n"
    );
    fs::write(dir.join("config.toml"), config).unwrap();
    let path = std::env::var("PATH").unwrap();
    // Relative, as a socket path has to be short.
    let notify = UnixDatagram::bind(dir.join("n")).unwrap();
    notify
        .set_read_timeout(Some(Duration::from_secs(20)))
        .unwrap();
    let mut daemon = Daemon(
        raptord(&dir, "run")
            .current_dir(&dir)
            .env("NOTIFY_SOCKET", "n")
            .env("PATH", format!("{}:{path}", dir.display()))
            .spawn()
            .unwrap(),
    );
    let mut state = [0; 64];
    let len = notify.recv(&mut state).unwrap();
    assert_eq!(&state[..len], b"READY=1");
    let asked = Instant::now();
    let pid = daemon.0.id().to_string();
    assert!(Command::new("kill").arg(pid).status().unwrap().success());
    while fs::read_dir(dir.join("reports")).unwrap().count() == 0 {
        assert!(asked.elapsed() < Duration::from_secs(2));
        std::thread::sleep(Duration::from_millis(10));
    }
    // It still waits for systemctl.
    assert!(daemon.0.try_wait().unwrap().is_none());
    assert!(daemon.0.wait().unwrap().success());
    // `TimeoutStopSec=` of the unit.
    assert!(asked.elapsed() < Duration::from_secs(10));
    let state = fs::read_to_string(dir.join("reboot.toml")).unwrap();
    assert!(state.contains("clean = false"));
}
