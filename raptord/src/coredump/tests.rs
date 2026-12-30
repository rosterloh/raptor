//! `entries/` holds real entries, from crashes in VMs with systemd 257 and 262.

use super::*;
use serde_json::{Value, json};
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

const CORE: &[u8] = b"\x7fELF\x02\x01\x01\0\0\0\0\0\0\0\0\0\x04\0 and the rest";

type Dumped = io::Result<&'static [u8]>;

fn core(_: &Entry) -> Dumped {
    Ok(CORE)
}

fn no_core(_: &Entry) -> Dumped {
    Err(io::Error::other("gone"))
}

fn collector(dir: &TempDir, extra: &str) -> Collector {
    let version = dir.path().join("version");
    if !version.exists() {
        fs::write(&version, "1.0\n").unwrap();
    }
    let cfg = Config::parse(&format!(
        "url = \"http://r\"\ncontroller_id = \"d\"\nsoftware_version_file = {version:?}\n\
         [coredump]\n{extra}\n[spool]\ndir = {:?}\nmin_free_bytes = 0\n",
        dir.path()
    ))
    .unwrap();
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

    let mut c = collector(&dir, "max_per_hour = 2");
    // The one over the limit is not worth a write each.
    assert_eq!(c.state.cursor.as_deref(), Some("c2"));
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

#[test]
fn a_version_id_is_unquoted() {
    let id = |s| version_id(s);
    assert_eq!(id("ID=a\nVERSION_ID=\"5.1\"\n").as_deref(), Some("5.1"));
    assert_eq!(id("VERSION_ID=5.1").as_deref(), Some("5.1"));
    assert_eq!(id("NAME=a\n"), None);
}
