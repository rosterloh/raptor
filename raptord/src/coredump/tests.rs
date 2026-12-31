//! `entries/` holds real entries, from crashes in VMs with systemd 257 and 262.

use super::*;
use serde_json::{Value, json};
use std::time::Instant;
use tempfile::TempDir;

macro_rules! entry {
    ($name:literal) => {
        include_bytes!(concat!("entries/", $name, ".json")).as_slice()
    };
}

const ABORT: &[u8] = entry!("abort-262");
const BOOT_262: &str = "c2c6154aeb2f43ccb25e9915c0832544";

fn parse(line: &[u8]) -> Entry {
    serde_json::from_slice(line).unwrap()
}

/// Changes one field, `null` to remove it.
fn with(line: &[u8], field: &str, value: Value) -> Vec<u8> {
    let mut e: Value = serde_json::from_slice(line).unwrap();
    e[field] = value;
    e.to_string().into_bytes()
}

/// The crashed thread's TID, and its frames as `symbol module+offset`.
fn crashed(line: &[u8]) -> (String, Vec<String>) {
    let trace = parse(line).stacktrace().unwrap();
    let threads = trace["threads"].as_array().unwrap();
    let mut crashed = threads.iter().filter(|t| t["crashed"] == true);
    let t = crashed.next().unwrap();
    assert!(crashed.next().is_none());
    let text = |v: &Value| v.as_str().unwrap_or("-").to_owned();
    let frame = |f: &Value| {
        assert!(f["pc"].as_str().unwrap().starts_with("0x"));
        format!(
            "{} {}+{}",
            text(&f["symbol"]),
            text(&f["module"]),
            text(&f["offset"])
        )
    };
    let frames = t["frames"].as_array().unwrap();
    (text(&t["tid"]), frames.iter().map(frame).collect())
}

#[test]
fn an_abort_becomes_a_manifest_and_frames() {
    let manifest = parse(ABORT).manifest(Some("1.2.3")).unwrap();
    let expected = json!({
        "boot_id": BOOT_262,
        "time": 1_798_604_098_000_i64,
        "program": "/opt/demo/demo",
        "signal": 6,
        "build_ids": [],
        "software_version": "1.2.3",
    });
    assert_eq!(manifest, expected);
    let (tid, frames) = crashed(ABORT);
    assert_eq!(tid, "1588");
    let expected = [
        "- libc.so.6+0x9886c",
        "raise libc.so.6+0x410a6",
        "abort libc.so.6+0x288d7",
        "give_up demo+0x121d",
        "main demo+0x1380",
        "- libc.so.6+0x2a3fe",
        "__libc_start_main libc.so.6+0x2a51b",
        "_start demo+0x1115",
    ];
    assert_eq!(frames, expected);
}

#[test]
fn the_crashed_thread_is_marked_with_and_without_a_tid() {
    let threads = |line| parse(line).stacktrace().unwrap()["threads"].clone();
    for (line, tid, count, top) in [
        // The TID field came with systemd 261.
        (
            entry!("threads-257"),
            "2205",
            4,
            "write_null /opt/demo/demo+0x11f5",
        ),
        (entry!("threads-262"), "1598", 4, "write_null demo+0x11f5"),
        // systemd stops at 64 threads. Over 4 KiB.
        (
            entry!("many-threads-257"),
            "2202",
            64,
            "write_null /opt/demo/demo+0x11f5",
        ),
    ] {
        assert_eq!(threads(line).as_array().unwrap().len(), count);
        let (crashed, frames) = crashed(line);
        assert_eq!((crashed.as_str(), frames[0].as_str()), (tid, top));
    }
    // The TID wins over the order.
    let other = with(entry!("threads-262"), "COREDUMP_TID", json!("1597"));
    assert_eq!(crashed(&other).0, "1597");
}

#[test]
fn incomplete_traces_keep_what_they_have() {
    let (_, frames) = crashed(entry!("stripped-262"));
    assert_eq!(frames[0], "- demo-stripped+0x11f5");
    // The core was cut off, and most of the stack with it.
    let (_, frames) = crashed(entry!("truncated-262"));
    assert_eq!(frames, ["write_null /opt/demo/demo+0x11f5"]);
    // Code in no module.
    assert_eq!(crashed(entry!("jit-262")).1[0], "- -+-");
    // The text itself ends in the middle of a frame.
    let e: Value = serde_json::from_slice(ABORT).unwrap();
    let message = e["MESSAGE"].as_str().unwrap();
    let cut = &message[..message.find(" + 0x121d").unwrap() + 6];
    assert_eq!(crashed(&with(ABORT, "MESSAGE", json!(cut))).1.len(), 3);
}

#[test]
fn a_missing_or_unknown_trace_is_none() {
    // systemd without libdw, and a process that may not dump core.
    for line in [entry!("no-unwinder-257"), entry!("no-core-257")] {
        let e = parse(line);
        assert!(e.stacktrace().is_none() && e.manifest(None).is_some());
    }
    // Before systemd 244.
    let old = "Process 1 (a) of user 0 dumped core.\n\nStack trace of thread 1:\n\
               #0  0x00007f3423030000 raise (libc.so.6)";
    for message in [json!(old), json!("#0  0x1 a (b + 0x1)"), Value::Null] {
        let line = with(ABORT, "MESSAGE", message);
        assert!(parse(&line).stacktrace().is_none());
    }
}

#[test]
fn odd_names_are_read() {
    let (_, frames) = crashed(entry!("brackets-262"));
    assert_eq!(frames[0], "write_null demo (old)+0x11f5");
    // The program was replaced while it ran.
    let (_, frames) = crashed(entry!("replaced-262"));
    assert_eq!(frames, ["- /opt/demo/demo-gone+0x11f5"]);
    // The journal has these as arrays of bytes.
    let line = entry!("not-utf8-262");
    assert_eq!(
        parse(line).manifest(None).unwrap()["program"],
        "/opt/demo/d\u{fffd}mo"
    );
    assert_eq!(crashed(line).1[0], "write_null d\u{fffd}mo+0x11f5");
    let twice = with(ABORT, "COREDUMP_EXE", json!(["/bin/a", "/bin/b"]));
    assert_eq!(parse(&twice).manifest(None).unwrap()["program"], "/bin/a");
}

#[test]
fn a_manifest_has_only_what_raptor_accepts() {
    let ids = &parse(entry!("cxx-257")).manifest(None).unwrap()["build_ids"];
    assert_eq!(ids.as_array().unwrap().len(), 2);
    assert_eq!(ids[0], "12eddb764a9c4e3c9ad99b3e645cbd206521af07");

    let bad = json!({"a": {"buildId": "xyz"}, "b": {"buildId": "a".repeat(65)}, "c": 1});
    let line = with(ABORT, "COREDUMP_PACKAGE_JSON", json!(bad.to_string()));
    assert_eq!(parse(&line).manifest(None).unwrap()["build_ids"], json!([]));
    let long = format!("/{}\n/app", "x".repeat(300));
    let line = with(ABORT, "COREDUMP_EXE", json!(long));
    let program = parse(&line).manifest(None).unwrap()["program"].clone();
    let program = program.as_str().unwrap();
    assert!(program.len() == 256 && program.ends_with("x?/app"));
    let line = with(ABORT, "COREDUMP_EXE", Value::Null);
    assert_eq!(parse(&line).manifest(None).unwrap()["program"], "demo");
    let line = with(ABORT, "COREDUMP_TIMESTAMP", json!("soon"));
    assert!(parse(&line).manifest(None).is_none());
}

#[test]
fn a_trace_over_raptors_limit_keeps_the_crashed_thread() {
    let frame = format!("#0  0x1 {} (app + 0x1)\n", "s".repeat(1000));
    let thread = |tid| format!("Stack trace of thread {tid}:\n{}", frame.repeat(64));
    let message = (0..64).map(thread).collect::<String>();
    let line = with(ABORT, "MESSAGE", json!(message));
    let trace = parse(&with(&line, "COREDUMP_TID", json!("7"))).stacktrace();
    let threads = trace.unwrap()["threads"].clone();
    assert_eq!(threads.as_array().unwrap().len(), 1);
    assert_eq!(
        (&threads[0]["tid"], &threads[0]["crashed"]),
        (&json!("7"), &json!(true))
    );
}

/// So that a forged entry can't use up our own memory.
#[test]
fn a_trace_and_packages_have_an_end() {
    let threads = "Stack trace of thread 1:\n#0  0x1 a (b + 0x1)\n".repeat(100);
    let trace = parse(&with(ABORT, "MESSAGE", json!(threads))).stacktrace();
    assert_eq!(trace.unwrap()["threads"].as_array().unwrap().len(), 64);
    let frames = "#0  0x1 a (b + 0x1)\n".repeat(5000);
    let message = format!("Stack trace of thread 1:\n{frames}");
    assert_eq!(
        crashed(&with(ABORT, "MESSAGE", json!(message))).1.len(),
        4096
    );
    let packages = json!({"a": {"buildId": "ab", "x": "x".repeat(128 << 10)}});
    let line = with(ABORT, "COREDUMP_PACKAGE_JSON", json!(packages.to_string()));
    assert_eq!(parse(&line).manifest(None).unwrap()["build_ids"], json!([]));
}

const CORE: &[u8] = b"\x7fELF\x02\x01\x01\0\0\0\0\0\0\0\0\0\x04\0 and the rest";

type Dumped = io::Result<&'static [u8]>;

fn core(_: &Entry) -> Dumped {
    Ok(CORE)
}

fn no_core(_: &Entry) -> Dumped {
    Err(io::Error::other("gone"))
}

fn config(dir: &TempDir, extra: &str) -> Config {
    let version = dir.path().join("version");
    if !version.exists() {
        fs::write(&version, "1.0\n").unwrap();
    }
    Config::parse(&format!(
        "url = \"http://r\"\ncontroller_id = \"d\"\nsoftware_version_file = {version:?}\n\
         [coredump]\n{extra}\n[spool]\ndir = {:?}\nmin_free_bytes = 0\n",
        dir.path()
    ))
    .unwrap()
}

fn collector(dir: &TempDir, extra: &str) -> Collector {
    let cfg = config(dir, extra);
    let spool = Spool::open(cfg.spool.clone()).unwrap();
    let mut c = Collector::new(&cfg, spool).unwrap();
    // As if the crash was in this boot.
    c.boot_id = BOOT_262.into();
    if c.state.boot_id.is_empty() {
        c.state.boot_id = BOOT_262.into();
    }
    c
}

/// The reports in the spool: manifest, stacktrace, and whether there is a core.
fn reports(c: &Collector) -> Vec<(Value, Option<Value>, bool)> {
    let entries = c.spool.list().unwrap();
    let report = |e: &crate::spool::Entry| {
        let read = |name| fs::read(c.spool.path(e).join(name)).ok();
        let json = |raw: Vec<u8>| serde_json::from_slice(&raw).unwrap();
        let manifest = json(read("report.json").unwrap());
        (manifest, read("stacktrace").map(json), e.core)
    };
    entries.iter().map(report).collect()
}

#[test]
fn each_crash_is_sent_with_what_there_is() {
    let dir = tempfile::tempdir().unwrap();
    let mut c = collector(&dir, "");
    c.crash(ABORT, 0, core);
    c.crash(ABORT, 0, no_core);
    let untraceable = with(ABORT, "MESSAGE", json!("no trace in here"));
    c.crash(&untraceable, 0, core);
    c.crash(&untraceable, 0, no_core);
    let got = reports(&c);
    assert_eq!(got.len(), 4);
    let threads = |i: usize| {
        got[i]
            .1
            .as_ref()
            .map(|t| t["threads"].as_array().unwrap().len())
    };
    assert_eq!([0, 1, 2, 3].map(threads), [Some(1), Some(1), None, Some(0)]);
    assert_eq!([0, 1, 2, 3].map(|i| got[i].2), [true, false, true, false]);
    assert!(got.iter().all(|r| r.0["software_version"] == "1.0"));
}

#[test]
fn cores_can_be_turned_off() {
    let dir = tempfile::tempdir().unwrap();
    let mut c = collector(&dir, "attach_core = false");
    c.crash(ABORT, 0, |_| -> Dumped { panic!("read a core") });
    let got = reports(&c);
    assert!(got.len() == 1 && got[0].1.is_some() && !got[0].2);
}

#[test]
fn only_an_elf_core_is_passed_on() {
    let read = |bytes: &'static [u8]| {
        let mut all = Vec::new();
        elf_core(bytes).map(|mut c| c.read_to_end(&mut all).map(|_| all))
    };
    assert_eq!(read(CORE).unwrap().unwrap(), CORE);
    let big_endian = b"\x7fELF\x01\x02\x01\0\0\0\0\0\0\0\0\0\0\x04";
    assert!(read(big_endian).is_ok());
    // A program, a password file, and what a failed dump leaves.
    let program = b"\x7fELF\x02\x01\x01\0\0\0\0\0\0\0\0\0\x03\0 and the rest";
    for other in [
        &program[..],
        b"root:$y$j9T$abcdefgh:19000:0",
        &CORE[..17],
        b"",
    ] {
        assert!(read(other).is_err());
    }
}

#[test]
fn a_dump_that_fails_or_hangs_is_an_error() {
    let read = |script: &str, timeout| {
        let mut sh = Command::new("sh");
        sh.args(["-c", script]);
        let mut out = String::new();
        let mut dump = Dump::start(sh, timeout).unwrap();
        dump.read_to_string(&mut out).map(|_| out)
    };
    let long = Duration::from_secs(60);
    assert_eq!(read("echo core", long).unwrap(), "core\n");
    assert!(read("echo half; exit 1", long).is_err());
    let started = Instant::now();
    assert!(read("exec sleep 60", Duration::from_millis(100)).is_err());
    assert!(started.elapsed() < Duration::from_secs(30));
}

#[test]
fn the_hourly_limit_and_the_position_survive_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let mut c = collector(&dir, "max_per_hour = 2");
    for (n, now) in [(1, 1000), (2, 1001), (3, 1002)] {
        c.crash(&with(ABORT, "__CURSOR", json!(format!("c{n}"))), now, core);
    }
    assert_eq!(reports(&c).len(), 2);
    assert_eq!(c.state.cursor.as_deref(), Some("c3"));
    // The one over the limit is not worth a write each.
    let on_disk = || collector(&dir, "").state.cursor;
    assert_eq!(on_disk().as_deref(), Some("c2"));
    // Every minute, and before the process ends.
    c.state_file().flush();
    assert_eq!(on_disk().as_deref(), Some("c3"));

    let mut c = collector(&dir, "max_per_hour = 2");
    c.crash(ABORT, 4599, core);
    assert_eq!(reports(&c).len(), 2);
    c.crash(ABORT, 4600, core);
    assert_eq!(reports(&c).len(), 3);
    // Still counted if the clock goes back, but for an hour at most.
    c.crash(ABORT, 5, core);
    assert_eq!(reports(&c).len(), 3);
    c.crash(ABORT, 5 + 3600, core);
    assert_eq!(reports(&c).len(), 4);

    let dir = tempfile::tempdir().unwrap();
    let mut c = collector(&dir, "max_per_hour = 0");
    (0..20).for_each(|_| c.crash(ABORT, 0, core));
    assert_eq!(reports(&c).len(), 20);
}

#[test]
fn a_crash_from_an_earlier_boot_has_the_version_of_that_boot() {
    let dir = tempfile::tempdir().unwrap();
    collector(&dir, "").save();
    fs::write(dir.path().join("version"), "2.0").unwrap();
    let mut c = collector(&dir, "");
    c.state.software_version = Some("1.0".into());
    c.boot_id = "this one".into();
    c.crash(ABORT, 0, core);
    // Nobody knows about this one.
    c.crash(&with(ABORT, "_BOOT_ID", json!("another")), 0, core);
    // Comes with the current boot's.
    let current = with(ABORT, "_BOOT_ID", json!("this one"));
    c.crash(&current, 0, core);
    assert_eq!(reports(&c).len(), 2);
    c.state.boot_id = "this one".into();
    c.crash(&current, 0, core);
    let versions: Vec<_> = reports(&c)
        .iter()
        .map(|r| r.0["software_version"].clone())
        .collect();
    assert_eq!(versions, [json!("1.0"), Value::Null, json!("2.0")]);
}

/// `follow`s a journal of cursor, boot, and the JSON or what goes wrong; an empty one
/// stands for a crash whose PID is the number in the cursor. Returns the PIDs sent, the
/// selection of each call, and whether the last one succeeded.
fn follow(c: &mut Collector, journal: &[(&str, &str, &str)]) -> (Vec<String>, Vec<String>, bool) {
    // Not written here: a test that forks at that moment would make it "busy".
    let fake = c.spool.dir().join("journalctl");
    if !fake.exists() {
        let script = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/journalctl");
        std::os::unix::fs::symlink(script, &fake).unwrap();
    }
    c.journalctl = fake.into();
    let line = |&(cursor, boot, what): &(&str, &str, &str)| {
        let crash = with(ABORT, "__CURSOR", json!(cursor));
        let crash = with(&crash, "_BOOT_ID", json!(boot));
        let crash = with(&crash, "COREDUMP_EXE", json!(format!("/{cursor}")));
        match what {
            "" => format!("{cursor} {boot} {}\n", String::from_utf8(crash).unwrap()),
            what => format!("{cursor} {boot} {what}\n"),
        }
    };
    let dir = c.spool.dir().to_owned();
    fs::write(
        dir.join("journal"),
        journal.iter().map(line).collect::<String>(),
    )
    .unwrap();
    let _ = fs::remove_file(dir.join("calls"));
    let ok = c.follow().unwrap().success();
    let sent = reports(c)
        .into_iter()
        .map(|r| r.0["program"].as_str().unwrap()[1..].to_owned());
    let calls = fs::read_to_string(dir.join("calls")).unwrap();
    let selection = |call: &str| {
        let args = call.split(' ').filter(|a| {
            [
                "--follow",
                "--no-tail",
                "--lines",
                "--after-cursor",
                "_BOOT_ID",
            ]
            .iter()
            .any(|p| a.starts_with(p))
        });
        args.collect::<Vec<_>>().join(" ")
    };
    (sent.collect(), calls.lines().map(selection).collect(), ok)
}

/// No limit, and no core, as `coredumpctl` would look for one on this machine.
const ALL: &str = "max_per_hour = 0\nattach_core = false";

fn in_boot(dir: &TempDir, boot: &str) -> Collector {
    let mut c = Collector::new(&config(dir, ALL), collector(dir, ALL).spool).unwrap();
    c.boot_id = boot.into();
    c
}

#[test]
fn the_journal_is_followed_across_restarts_and_boots() {
    let dir = tempfile::tempdir().unwrap();
    // At the first start, only this boot.
    let mut journal = vec![("a1", "a", ""), ("b1", "b", ""), ("b2", "b", "")];
    let (sent, calls, _) = follow(&mut in_boot(&dir, "b"), &journal);
    assert_eq!(sent, ["b1", "b2"]);
    assert_eq!(calls, ["_BOOT_ID=b --follow --no-tail"]);

    // The same boot.
    journal.push(("b3", "b", ""));
    let (sent, calls, _) = follow(&mut in_boot(&dir, "b"), &journal);
    assert_eq!(sent, ["b1", "b2", "b3"]);
    assert_eq!(calls, ["_BOOT_ID=b --after-cursor=b2 --follow --no-tail"]);

    // Another boot, with one in between.
    journal.extend([("b4", "b", ""), ("c1", "c", ""), ("d1", "d", "")]);
    let (sent, calls, _) = follow(&mut in_boot(&dir, "d"), &journal);
    assert_eq!(sent, ["b1", "b2", "b3", "b4", "c1", "d1"]);
    assert_eq!(
        calls,
        ["--after-cursor=b3", "_BOOT_ID=d --follow --no-tail"]
    );

    // The earlier boots are gone, or can't be read.
    fs::write(dir.path().join("broken"), "").unwrap();
    journal.extend([("d2", "d", ""), ("e1", "e", "")]);
    let (sent, calls, ok) = follow(&mut in_boot(&dir, "e"), &journal);
    assert_eq!(sent.last().unwrap(), "e1");
    assert_eq!(sent.len(), 7);
    assert_eq!(calls.last().unwrap(), "_BOOT_ID=e --follow --no-tail");
    assert!(ok);
    assert_eq!(in_boot(&dir, "e").state.cursor.as_deref(), Some("e1"));
}

#[test]
fn a_boot_without_a_crash_is_still_read_after_the_next_one_starts() {
    let dir = tempfile::tempdir().unwrap();
    follow(&mut in_boot(&dir, "a"), &[]);
    let journal = [("0", "0", ""), ("a1", "a", ""), ("b1", "b", "")];
    let (sent, calls, _) = follow(&mut in_boot(&dir, "b"), &journal);
    assert_eq!(sent, ["a1", "b1"]);
    assert_eq!(calls, ["_BOOT_ID=a", "_BOOT_ID=b --follow --no-tail"]);
}

#[test]
fn an_entry_that_is_too_large_is_skipped_for_good() {
    for bad in ["FAIL", "LONG"] {
        // As the first one, twice in a row, and as the last one.
        let dir = tempfile::tempdir().unwrap();
        let mut journal = vec![("a1", "a", bad), ("a2", "a", ""), ("a3", "a", bad)];
        journal.extend([("a4", "a", bad), ("a5", "a", ""), ("a6", "a", bad)]);
        let (sent, _, ok) = follow(&mut in_boot(&dir, "a"), &journal);
        assert_eq!(sent, ["a2", "a5"], "{bad}");
        assert!(ok);
        // Not read again after a restart.
        journal.push(("a7", "a", ""));
        let (sent, calls, _) = follow(&mut in_boot(&dir, "a"), &journal);
        assert_eq!(sent, ["a2", "a5", "a7"]);
        assert_eq!(calls, ["_BOOT_ID=a --after-cursor=a6 --follow --no-tail"]);

        // In an earlier boot, and in this one while the earlier ones are read.
        journal.extend([("a8", "a", bad), ("a9", "a", "")]);
        journal.extend([("b1", "b", bad), ("b2", "b", "")]);
        let (sent, ..) = follow(&mut in_boot(&dir, "b"), &journal);
        assert_eq!(sent, ["a2", "a5", "a7", "a9", "b2"]);
    }
}

#[test]
fn the_memory_of_a_child_is_limited() {
    // Waits for the limit, which is set just after the start.
    let script = format!(
        "while [ \"$(ulimit -d)\" != {} ]; do sleep 0.01; done; echo ok",
        CHILD_MEMORY / 1024
    );
    let mut sh = Command::new("sh");
    sh.args(["-c", &script]);
    let mut out = String::new();
    let mut dump = Dump::start(sh, Duration::from_secs(10)).unwrap();
    dump.read_to_string(&mut out).unwrap();
    assert_eq!(out, "ok\n");
}

#[test]
fn a_version_id_is_unquoted() {
    let id = |s| version_id(s);
    assert_eq!(id("ID=a\nVERSION_ID=\"5.1\"\n").as_deref(), Some("5.1"));
    assert_eq!(id("VERSION_ID=5.1").as_deref(), Some("5.1"));
    assert_eq!(id("NAME=a\n"), None);
}

#[test]
fn crashes_of_this_boot_are_counted_once_also_over_the_limit() {
    let dir = tempfile::tempdir().unwrap();
    let mut c = collector(&dir, "max_per_hour = 1");
    let count = |c: &Collector| c.crashes().load(Ordering::Relaxed);
    let entry = |n: u32| with(ABORT, "__CURSOR", json!(format!("c{n}")));
    c.crash(&with(ABORT, "_BOOT_ID", json!("earlier")), 0, core);
    assert_eq!(count(&c), 0);
    c.crash(&entry(1), 3600, core);
    c.crash(&entry(2), 3600, core);
    assert_eq!((count(&c), reports(&c).len()), (2, 2));

    // Killed before the position was written: entry 2 is read again.
    assert_eq!(collector(&dir, "").state.crashes, 1);
    c.state_file().flush();
    assert_eq!(collector(&dir, "").state.crashes, 2);

    // An entry too large to read was a crash too.
    let dir = tempfile::tempdir().unwrap();
    let mut c = collector(&dir, "attach_core = false");
    let boot = BOOT_262;
    follow(
        &mut c,
        &[("1", boot, ""), ("2", boot, "FAIL"), ("3", boot, "")],
    );
    assert_eq!((count(&c), c.state.crashes), (3, 3));
    // They are not this boot's after the next one starts.
    let mut c = in_boot(&dir, "next");
    follow(&mut c, &[("4", "next", "")]);
    assert_eq!((count(&c), c.state.crashes), (1, 1));
}
