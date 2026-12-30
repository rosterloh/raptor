//! The binary as systemd runs it.

use std::fs;
use std::io::Read;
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
    // Takes the request and never answers.
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    let config = format!(
        "url = \"http://{}\"\ncontroller_id = \"dev-1\"\n\
         [coredump]\nenabled = false\n[spool]\ndir = {dir:?}\n\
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
