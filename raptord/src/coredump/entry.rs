//! The journal entry `systemd-coredump` writes for a crash, as `journalctl -o json`
//! prints it.

use serde::de::{Deserializer, SeqAccess, Visitor};
use serde::{Deserialize, de};
use serde_json::{Value, json};
use std::fmt;

/// The fields to ask `journalctl` for; it always adds the cursor and boot id.
pub const FIELDS: &str = "MESSAGE,COREDUMP_PID,COREDUMP_TID,COREDUMP_TIMESTAMP,COREDUMP_EXE,\
                          COREDUMP_COMM,COREDUMP_SIGNAL,COREDUMP_PACKAGE_JSON";

// raptor refuses the whole report over any of these.
const PROGRAM_MAX: usize = 256;
const BUILD_IDS_MAX: usize = 512;
const BUILD_ID_LEN_MAX: usize = 64;
/// raptor reads no frames from a longer stacktrace.
const TRACE_MAX: usize = 1 << 20;
// systemd stops there too. Parsed, text can take 100 times its size in memory.
const THREADS_MAX: usize = 64;
const FRAMES_MAX: usize = 64 * THREADS_MAX;
const PACKAGE_JSON_MAX: usize = 128 << 10;

/// Any local user can write such an entry, so nothing in here is trusted.
#[derive(Default, Deserialize)]
#[serde(default, rename_all = "SCREAMING_SNAKE_CASE")]
pub struct Entry {
    #[serde(rename = "__CURSOR", deserialize_with = "text")]
    pub cursor: String,
    #[serde(rename = "_BOOT_ID", deserialize_with = "text")]
    pub boot_id: String,
    #[serde(deserialize_with = "text")]
    pub coredump_pid: String,
    /// In microseconds, but always whole seconds.
    #[serde(deserialize_with = "text")]
    pub coredump_timestamp: String,
    /// Since systemd 261.
    #[serde(deserialize_with = "text")]
    coredump_tid: String,
    #[serde(deserialize_with = "text")]
    message: String,
    #[serde(deserialize_with = "text")]
    coredump_exe: String,
    #[serde(deserialize_with = "text")]
    coredump_comm: String,
    #[serde(deserialize_with = "text")]
    coredump_signal: String,
    #[serde(deserialize_with = "text")]
    coredump_package_json: String,
}

impl Entry {
    /// The crash manifest, unless the entry lacks what raptor requires.
    pub fn manifest(&self, software_version: Option<&str>) -> Option<Value> {
        let time = self.coredump_timestamp.parse::<i64>().ok()? / 1000;
        let program = [&self.coredump_exe, &self.coredump_comm]
            .into_iter()
            .find(|p| !p.trim().is_empty())?;
        // The end, as the file name is what raptor groups by.
        let skip = program.chars().count().saturating_sub(PROGRAM_MAX);
        let program: String = program
            .chars()
            .skip(skip)
            .map(|c| if c.is_control() { '?' } else { c })
            .collect();
        let mut manifest = json!({
            "boot_id": self.boot_id,
            "time": time,
            "program": program,
            "build_ids": self.build_ids(),
        });
        if let Ok(signal) = self.coredump_signal.parse::<i32>() {
            manifest["signal"] = signal.into();
        }
        if let Some(version) = software_version {
            manifest["software_version"] = version.into();
        }
        Some(manifest)
    }

    /// systemd lists only modules with package metadata (`.note.package`) here.
    fn build_ids(&self) -> Vec<String> {
        let json = Some(&self.coredump_package_json).filter(|j| j.len() <= PACKAGE_JSON_MAX);
        let modules: Value = json
            .and_then(|j| serde_json::from_str(j).ok())
            .unwrap_or_default();
        modules
            .as_object()
            .into_iter()
            .flat_map(|m| m.values())
            .filter_map(|m| m["buildId"].as_str())
            .filter(|id| (1..=BUILD_ID_LEN_MAX).contains(&id.len()))
            .filter(|id| id.bytes().all(|b| b.is_ascii_hexdigit()))
            .take(BUILD_IDS_MAX)
            .map(str::to_owned)
            .collect()
    }

    /// The backtrace in raptor's frame format; `None` if there are no frames, or
    /// none in a form we know. Before systemd 244 they have no offsets.
    pub fn stacktrace(&self) -> Option<Value> {
        let mut threads: Vec<(&str, Vec<Value>)> = Vec::new();
        let mut count = 0;
        for line in self.message.lines() {
            if let Some(tid) = line.strip_prefix("Stack trace of thread ") {
                if threads.len() == THREADS_MAX {
                    break;
                }
                threads.push((tid.trim_end_matches(':'), Vec::new()));
            } else if let Some((_, frames)) = threads.last_mut()
                && count < FRAMES_MAX
                && let Some(frame) = frame(line)
            {
                count += 1;
                frames.push(frame);
            }
        }
        if threads.iter().all(|(_, frames)| frames.is_empty()) {
            return None;
        }
        // Without a TID it is the first one: the kernel writes it to the core first.
        let crashed = threads
            .iter()
            .position(|(tid, _)| *tid == self.coredump_tid)
            .unwrap_or(0);
        let mut threads: Vec<Value> = threads
            .into_iter()
            .enumerate()
            .map(|(i, (tid, frames))| match i == crashed {
                true => json!({"tid": tid, "crashed": true, "frames": frames}),
                false => json!({"tid": tid, "frames": frames}),
            })
            .collect();
        if json!(threads).to_string().len() > TRACE_MAX - 64 {
            threads = vec![threads.swap_remove(crashed)];
        }
        Some(json!({"threads": threads}))
    }
}

/// `#0  0x00007f398142358b kill (libc.so.6 + 0x3d58b)`, with `n/a` for a symbol or
/// module that isn't known.
fn frame(line: &str) -> Option<Value> {
    let rest = line.strip_prefix('#')?;
    let rest = rest.trim_start_matches(|c: char| c.is_ascii_digit());
    let (pc, rest) = rest.trim_start().split_once(' ')?;
    let (rest, offset) = rest.strip_suffix(')')?.rsplit_once(" + ")?;
    if !is_address(pc) || !is_address(offset) {
        return None;
    }
    // Symbols and file names can have brackets of their own.
    let mut depth = 0;
    let open = rest.rfind(|c| {
        match c {
            ')' => depth += 1,
            '(' if depth == 0 => return true,
            '(' => depth -= 1,
            _ => {}
        }
        false
    })?;
    let (symbol, module) = (rest[..open].trim_end(), &rest[open + 1..]);
    let mut frame = json!({"pc": pc});
    if symbol != "n/a" {
        frame["symbol"] = symbol.into();
    }
    if module != "n/a" {
        // Replaced while it ran, by an update for example. Still the same module.
        let module = module.strip_suffix(" (deleted)").unwrap_or(module);
        frame["module"] = module.into();
        frame["offset"] = offset.into();
    }
    Some(frame)
}

fn is_address(s: &str) -> bool {
    s.strip_prefix("0x")
        .is_some_and(|hex| u64::from_str_radix(hex, 16).is_ok())
}

/// A field is a string, an array of bytes if it isn't printable UTF-8, or an array
/// of values if the entry has it more than once; then the first string counts.
fn text<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    struct Text;
    impl<'de> Visitor<'de> for Text {
        type Value = String;

        fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
            f.write_str("a journal field")
        }

        fn visit_str<E: de::Error>(self, s: &str) -> Result<String, E> {
            Ok(s.to_owned())
        }

        fn visit_unit<E: de::Error>(self) -> Result<String, E> {
            Ok(String::new())
        }

        fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<String, A::Error> {
            let (mut bytes, mut first) = (Vec::new(), None);
            // One at a time: as a whole, a long array takes 32 times its size.
            while let Some(v) = seq.next_element::<Value>()? {
                match v {
                    Value::String(s) => _ = first.get_or_insert(s),
                    v => bytes.extend(v.as_u64().and_then(|b| u8::try_from(b).ok())),
                }
            }
            Ok(first.unwrap_or_else(|| String::from_utf8_lossy(&bytes).into_owned()))
        }
    }
    d.deserialize_any(Text)
}
