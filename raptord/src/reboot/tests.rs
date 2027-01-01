use super::*;
use serde_json::Value;
use std::fs::Permissions;
use std::os::unix::fs::{PermissionsExt, symlink};
use tempfile::TempDir;

const PANIC: &str = "Panic#1 Part1\n<6>[   12.345678] sysrq: Trigger a crash\n";
const PSTORE: &str = "sys/fs/pstore/dmesg-ramoops-0";
const MOVED: &str = "var/lib/systemd/pstore/dmesg-ramoops-0";
const BOOTSTATUS: &str = "sys/class/watchdog/watchdog0/bootstatus";
const REASON: &str = "spool/reboot-reason";

/// Its directory is the root, with the spool in `spool`.
struct Device {
    dir: TempDir,
    boots: u32,
}

impl Device {
    /// After its first boot, which ended without a shutdown.
    fn new() -> Self {
        let mut d = Self::bare();
        d.boot().report().unwrap();
        assert_eq!(d.reasons(), [""; 0]);
        d
    }

    fn bare() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let d = Self { dir, boots: 0 };
        d.write("version", "1.0\n");
        d
    }

    fn write(&self, path: &str, text: &str) {
        let path = self.dir.path().join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    fn remove(&self, path: &str) {
        fs::remove_file(self.dir.path().join(path)).unwrap();
    }

    fn has(&self, path: &str) -> bool {
        self.dir.path().join(path).exists()
    }

    fn boot(&mut self) -> Reboot {
        self.boots += 1;
        self.start("")
    }

    /// `raptord` starts in the same boot.
    fn start(&self, spool: &str) -> Reboot {
        let dir = self.dir.path();
        let cfg = Config::parse(&format!(
            "url = \"http://r\"\ncontroller_id = \"d\"\nsoftware_version_file = {:?}\n\
             [spool]\ndir = {:?}\nmin_free_bytes = 0\n{spool}\n",
            dir.join("version"),
            dir.join("spool"),
        ))
        .unwrap();
        let spool = Spool::open(cfg.spool.clone()).unwrap();
        let boot_id = format!("00000000-0000-4000-8000-{:012}", self.boots);
        let mut r = Reboot::in_boot(&cfg, spool, &boot_id, dir.into());
        let fake = dir.join("systemctl");
        if !fake.exists() {
            let script = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/systemctl");
            symlink(script, &fake).unwrap();
        }
        r.systemctl = fake.into();
        r
    }

    async fn shut_down(&self) {
        self.write("stopping", "");
        self.start("").stopping().await;
        self.remove("stopping");
    }

    fn reports(&self) -> Vec<Value> {
        let spool = self.start("").spool;
        let read = |e| fs::read(spool.path(&e).join("report.json")).unwrap();
        let entries = spool.list().unwrap().into_iter();
        entries
            .map(|e| serde_json::from_slice(&read(e)).unwrap())
            .collect()
    }

    fn reasons(&self) -> Vec<String> {
        let reason = |r: &Value| r["reason"].as_str().unwrap().to_owned();
        self.reports().iter().map(reason).collect()
    }

    /// Boots, and returns what that is reported as.
    fn next(&mut self) -> String {
        let before = self.reasons().len();
        self.boot().report().unwrap();
        let mut reasons = self.reasons();
        assert_eq!(reasons.len(), before + 1);
        reasons.pop().unwrap()
    }
}

#[tokio::test]
async fn the_first_source_that_matches_wins() {
    let sources = [
        "kernel_panic",
        "low_power",
        "hardware_watchdog",
        "firmware_update",
        "unknown",
    ];
    for (n, want) in sources.into_iter().enumerate() {
        let mut d = Device::new();
        if n <= 3 {
            d.shut_down().await;
            d.write("version", "2.0");
        }
        if n <= 2 {
            d.write(BOOTSTATUS, "32800\n");
        }
        if n <= 1 {
            d.write(REASON, "low_power\n");
        }
        if n == 0 {
            d.write(PSTORE, PANIC);
        }
        assert_eq!(d.next(), want);
        // All of it was about that one restart; a watchdog starts again from 0.
        if n <= 2 {
            d.write(BOOTSTATUS, "0\n");
        }
        assert_eq!(d.next(), "unknown", "after {want}");
    }
}

#[tokio::test]
async fn a_report_has_the_new_boot_and_the_version_that_went_down() {
    let mut d = Device::new();
    d.write("version", "2.0");
    d.write(PSTORE, PANIC);
    d.next();
    let mut report = d.reports().remove(0);
    assert!(report["time"].take().as_u64().unwrap() > 1_700_000_000_000);
    let want = json!({
        "reason": "kernel_panic", "time": null, "software_version": "1.0",
        "boot_id": "00000000000040008000000000000002",
        "report_id": "00000000-0000-4000-8000-000000000002"
    });
    assert_eq!(report, want);
}

#[tokio::test]
async fn nothing_is_reported_at_the_first_start() {
    let mut d = Device::bare();
    d.write(MOVED, PANIC);
    d.write(REASON, "brown_out");
    d.write(BOOTSTATUS, "32\n");
    d.boot().report().unwrap();
    d.start("").report().unwrap();
    assert!(d.reports().is_empty() && !d.has(REASON));
    d.write(BOOTSTATUS, "0\n");
    assert_eq!(d.next(), "unknown");
}

#[tokio::test]
async fn a_restart_of_the_service_reports_nothing() {
    let mut d = Device::new();
    d.write(PSTORE, PANIC);
    d.next();
    // Also once the report is uploaded.
    let spool = d.start("").spool;
    spool.remove(&spool.list().unwrap()[0]).unwrap();
    // For the next boot.
    d.write(REASON, "user_reset");
    d.start("").stopping().await;
    d.start("").report().unwrap();
    assert!(d.reports().is_empty());
    assert_eq!(d.next(), "user_reset");

    // Only the service was stopped, and then the power was cut.
    d.start("").stopping().await;
    assert_eq!(d.next(), "unknown");
    // A soft reboot has the same boot id.
    d.shut_down().await;
    d.start("").report().unwrap();
    assert_eq!(d.next(), "unknown");
}

#[tokio::test]
async fn the_version_tells_an_update_from_a_plain_reboot() {
    let mut d = Device::new();
    for (version, want) in [
        ("1.0", "software_reset"),
        ("1.1", "firmware_update"),
        ("1.1\n", "software_reset"),
        // Unknown is not different.
        ("", "software_reset"),
        ("1.2", "software_reset"),
        ("1.3", "firmware_update"),
    ] {
        d.shut_down().await;
        d.write("version", version);
        assert_eq!(d.next(), want, "{version:?}");
    }
    // The update didn't get to a shutdown.
    d.write("version", "1.4");
    assert_eq!(d.next(), "unknown");
}

#[tokio::test]
async fn systemd_that_does_not_answer_is_no_shutdown() {
    let mut d = Device::new();
    d.write("hang", "");
    let asked = std::time::Instant::now();
    d.shut_down().await;
    assert!(asked.elapsed() < Duration::from_secs(5));
    assert_eq!(d.next(), "unknown");
}

#[test]
fn a_panic_record_counts_once_wherever_it_is() {
    let mut d = Device::new();
    d.write(PSTORE, PANIC);
    assert_eq!(d.next(), "kernel_panic");
    // `Unlink=no` leaves it in both.
    d.write(MOVED, PANIC);
    assert_eq!(d.next(), "unknown");
    d.remove(PSTORE);
    assert_eq!(d.next(), "unknown");
    // Another panic gets the same names again.
    d.write(PSTORE, &PANIC.replace("12.3", "99.9"));
    assert_eq!(d.next(), "kernel_panic");
    fs::rename(d.dir.path().join(PSTORE), d.dir.path().join(MOVED)).unwrap();
    assert_eq!(d.next(), "unknown");
    // As systemd-pstore sorts those from EFI, all parts of one panic.
    for part in 1..=3 {
        let path = format!("var/lib/systemd/pstore/1700000/001/dmesg-efi_pstore-17000000{part}001");
        d.write(&path, &format!("Panic#1 Part{part}\nlast words"));
    }
    assert_eq!(d.next(), "kernel_panic");
    assert_eq!(d.next(), "unknown");
}

#[test]
fn a_panic_record_that_comes_back_does_not_count_again() {
    for (reason, want) in [
        (None, "unknown"),
        (Some("firmware_update_failed"), "firmware_update_failed"),
    ] {
        let mut d = Device::new();
        d.write(MOVED, PANIC);
        assert_eq!(d.next(), "kernel_panic");
        // Slot B has its own archive.
        d.remove(MOVED);
        d.write("version", "2.0");
        assert_eq!(d.next(), "unknown");
        assert_eq!(d.next(), "unknown");
        // B fails, and the bootloader falls back to A.
        d.write(MOVED, PANIC);
        d.write("version", "1.0");
        if let Some(reason) = reason {
            d.write(REASON, reason);
        }
        assert_eq!(d.next(), want);
        d.write(PSTORE, &PANIC.replace("12.3", "99.9"));
        assert_eq!(d.next(), "kernel_panic");
    }
}

#[test]
fn the_panic_records_seen_last_are_remembered() {
    let mut d = Device::new();
    let archive = "var/lib/systemd/pstore/1700000";
    let fill = |d: &Device, records| {
        for n in 0..records {
            d.write(&format!("{archive}/dmesg-{n}"), &format!("Panic#1 Part{n}"));
        }
    };
    let used = |d: &Device| d.start("").load().unwrap().used.len();
    let newer = PANIC.replace("12.3", "99.9");
    for panic in [PANIC, &newer] {
        d.write(PSTORE, panic);
        assert_eq!(d.next(), "kernel_panic");
        d.remove(PSTORE);
    }
    // Leaves room for one of the two.
    fill(&d, MAX_USED - 1);
    assert_eq!(d.next(), "kernel_panic");
    assert_eq!(used(&d), MAX_USED);
    d.write(PSTORE, &newer);
    assert_eq!(d.next(), "unknown");
    d.write(PSTORE, PANIC);
    assert_eq!(d.next(), "kernel_panic");

    // Those that are there are never dropped.
    fill(&d, MAX_USED + 10);
    assert_eq!(d.next(), "kernel_panic");
    assert_eq!(used(&d), MAX_USED + 11);
    assert_eq!(d.next(), "unknown");
    fs::remove_dir_all(d.dir.path().join(archive)).unwrap();
    assert_eq!(d.next(), "unknown");
    assert_eq!(used(&d), MAX_USED);
}

#[test]
fn a_directory_that_cannot_be_read_uses_up_nothing() {
    let mut d = Device::new();
    d.write(MOVED, PANIC);
    assert_eq!(d.next(), "kernel_panic");
    let archive = d.dir.path().join("var/lib/systemd/pstore");
    let aside = d.dir.path().join("aside");
    fs::rename(&archive, &aside).unwrap();
    fs::write(&archive, "not a directory").unwrap();
    assert_eq!(d.next(), "unknown");
    fs::remove_file(&archive).unwrap();
    fs::rename(&aside, &archive).unwrap();
    assert_eq!(d.next(), "unknown");
}

#[test]
fn only_a_panic_is_a_panic() {
    let mut d = Device::new();
    d.write(PSTORE, "Oops#1 Part1\nPanic#1 Part1\n");
    d.write(MOVED, "Shutdown#1 Part1\n<6>reboot: Restarting system\n");
    d.write("sys/fs/pstore/dmesg-ramoops-1.enc.z", "\0\x01\x02");
    d.write("sys/fs/pstore/console-ramoops-0", PANIC);
    d.write("var/lib/systemd/pstore/1700000/001/dmesg.txt", PANIC);
    assert_eq!(d.next(), "unknown");
}

#[test]
fn a_reason_file_counts_once_and_only_with_a_known_reason() {
    let mut d = Device::new();
    for (text, want) in [
        ("brown_out", "brown_out"),
        (" pin_reset\n\0", "pin_reset"),
        ("because", "unknown"),
        ("", "unknown"),
        ("unknown", "unknown"),
        (
            "brown_out and more than a reason can have, by quite a lot",
            "unknown",
        ),
    ] {
        d.write(REASON, text);
        assert_eq!(d.next(), want, "{text:?}");
        assert!(!d.has(REASON));
        assert_eq!(d.next(), "unknown");
    }
    // One that can't be read.
    fs::create_dir(d.dir.path().join(REASON)).unwrap();
    assert_eq!(d.next(), "unknown");
}

#[test]
fn a_reason_file_that_cannot_be_deleted_counts_once() {
    let mut d = Device::new();
    let boot = d.dir.path().join("boot");
    d.write("boot/reason", "button_reset");
    let mode = |mode| fs::set_permissions(&boot, Permissions::from_mode(mode)).unwrap();
    mode(0o555);
    if File::create(boot.join("root")).is_ok() {
        // The mode doesn't stop root.
        return;
    }
    let next = |d: &mut Device| {
        let mut r = d.boot();
        r.reason_file = boot.join("reason");
        r.report().unwrap();
        d.reasons().pop().unwrap()
    };
    assert_eq!(next(&mut d), "button_reset");
    assert_eq!(next(&mut d), "unknown");
    // The bootloader writes the same reason again.
    d.write("boot/reason", "button_reset");
    assert_eq!(next(&mut d), "button_reset");
    mode(0o755);
}

#[test]
fn nothing_is_used_up_without_a_report() {
    let mut d = Device::new();
    d.write(PSTORE, PANIC);
    d.write(REASON, "assertion");
    d.boots += 1;
    assert!(d.start("max_bytes = 1").report().is_err());
    assert!(d.has(PSTORE) && d.has(REASON) && d.reports().is_empty());
    d.start("").report().unwrap();
    assert_eq!(d.reasons(), ["kernel_panic"]);
    assert!(d.has(PSTORE) && !d.has(REASON));
}

#[test]
fn a_power_cut_after_the_report_does_not_repeat_it() {
    for boots in [0, 1] {
        for written in [true, false] {
            let mut d = Device::new();
            d.write(PSTORE, PANIC);
            let r = d.boot();
            let mut before = r.load().unwrap();
            r.report().unwrap();
            // As it was just before, or just after, the report was complete.
            before.next = Some(Box::new(r.load().unwrap()));
            r.save(&before).unwrap();
            if !written {
                r.spool.remove(&r.spool.list().unwrap()[0]).unwrap();
            }
            d.boots += boots;
            d.start("").report().unwrap();
            let want: &[&str] = match (boots, written) {
                (1, true) => &["kernel_panic", "unknown"],
                _ => &["kernel_panic"],
            };
            assert_eq!(d.reasons(), want);
        }
    }
}

#[test]
fn a_damaged_state_counts_as_the_first_boot() {
    let mut d = Device::new();
    d.write(PSTORE, PANIC);
    d.write("spool/reboot.toml", "boot_id = ");
    d.boot().report().unwrap();
    assert!(d.reports().is_empty());
    assert_eq!(d.next(), "unknown");
}
