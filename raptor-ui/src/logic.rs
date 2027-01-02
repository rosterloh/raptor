//! Pure logic, unit-tested on the host: `cargo test -p raptor-ui`.

/// FIQL "contains" filter ORed over fields: `name==*term*,controllerId==*term*`.
/// raptor's FIQL compiler maps `*` wildcards to SQL LIKE.
pub fn fiql_contains(fields: &[&str], term: &str) -> Option<String> {
    let t = term.trim();
    if t.is_empty() {
        return None;
    }
    Some(
        fields
            .iter()
            .map(|f| format!("{f}==*{t}*"))
            .collect::<Vec<_>>()
            .join(","),
    )
}

/// ANDs FIQL terms, parenthesising each so an OR group from
/// [`fiql_contains`] keeps its meaning — `;` binds tighter than `,`, so
/// `a==1,b==1;tag==x` would otherwise read as `a==1 OR (b==1 AND tag==x)`.
pub fn fiql_and(terms: &[Option<String>]) -> Option<String> {
    let parts: Vec<String> = terms.iter().flatten().map(|t| format!("({t})")).collect();
    match parts.len() {
        0 => None,
        _ => Some(parts.join(";")),
    }
}

/// The FIQL term selecting one exact value. The value is user input, so it is
/// quoted — one containing `;`, `,` or a space would otherwise end the term
/// early. `*` still wildcards: raptor strips the quotes while parsing and only
/// then looks for wildcards, so `group=='plant-a/*'` is a prefix match.
pub fn fiql_eq(field: &str, value: &str) -> Option<String> {
    let v = value.trim();
    (!v.is_empty()).then(|| format!("{field}=='{}'", v.replace('\'', "")))
}

/// The FIQL term selecting one tag by name.
pub fn fiql_tag(name: &str) -> Option<String> {
    fiql_eq("tag", name)
}

/// A tag's colour, validated for use in a `style` attribute. Colours are
/// free-form user input that would otherwise be interpolated into CSS, so
/// anything that isn't a plain `#rgb` / `#rrggbb` hex literal is dropped and
/// the chip falls back to its neutral styling.
pub fn tag_colour(colour: Option<&str>) -> Option<String> {
    let c = colour?.trim();
    let hex = c.strip_prefix('#')?;
    let valid = matches!(hex.len(), 3 | 6) && hex.bytes().all(|b| b.is_ascii_hexdigit());
    valid.then(|| format!("#{hex}"))
}

/// Percent-encode everything outside RFC 3986 unreserved characters.
pub fn urlencode(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                (b as char).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

pub fn format_ts(ms: i64) -> String {
    chrono::DateTime::from_timestamp_millis(ms)
        .map(|dt| dt.format("%Y-%m-%d %H:%M UTC").to_string())
        .unwrap_or_else(|| "-".into())
}

pub fn name_version_error(name: &str, version: &str) -> Option<&'static str> {
    if name.trim().is_empty() {
        Some("Name is required")
    } else if version.trim().is_empty() {
        Some("Version is required")
    } else {
        None
    }
}

/// A URL sort key (`state`, `-state`) as the API's `sort=` value
/// (`updateStatus:DESC`), via `fields` mapping URL keys to hawkBit field names.
/// Unknown keys (an old bookmark) give `None`, i.e. the server's default order.
pub fn api_sort(sort: &str, fields: &[(&str, &str)]) -> Option<String> {
    let (key, dir) = match sort.strip_prefix('-') {
        Some(k) => (k, "DESC"),
        None => (sort, "ASC"),
    };
    let (_, field) = fields.iter().find(|(k, _)| *k == key)?;
    Some(format!("{field}:{dir}"))
}

pub fn next_sort(current: &str, key: &str) -> String {
    if current == key {
        format!("-{key}")
    } else {
        key.to_string()
    }
}

pub fn sort_mark(current: &str, key: &str) -> &'static str {
    if current == key {
        " ↑"
    } else if current == format!("-{key}") {
        " ↓"
    } else {
        ""
    }
}

/// How long ago something happened, at a glance: `4s`, `16m`, `3h`, `12d`.
///
/// The question an operator asks of a poll timestamp is "is this device stale",
/// and an absolute clock time makes them do the arithmetic. Only ever used on
/// screens that poll, so the answer does not sit there going quietly wrong.
///
/// `None` renders as `never` — a target that has registered but never polled is
/// a different and worse condition than one that is merely late.
pub fn relative_age(now_ms: i64, then_ms: Option<i64>) -> String {
    let Some(then) = then_ms else {
        return "never".into();
    };
    // A clock skewed behind the server, or a timestamp from the future, must not
    // render as a huge negative age.
    let secs = ((now_ms - then) / 1000).max(0);
    match secs {
        s if s < 60 => format!("{s}s"),
        s if s < 3600 => format!("{}m", s / 60),
        s if s < 86_400 => format!("{}h", s / 3600),
        s => format!("{}d", s / 86_400),
    }
}

/// A crash-free percentage, cut rather than rounded so that anything short of
/// perfect never reads `100%`. `—` while there is no uptime to judge by. The
/// `~` goes when every hour is measured; an estimated one keeps it.
pub fn crash_free_label(percent: Option<f64>, estimated: bool) -> String {
    let tilde = if estimated { "~" } else { "" };
    match percent {
        None => "—".into(),
        Some(p) if p >= 100.0 => format!("{tilde}100%"),
        // The nudge keeps 99.98 from being cut to 99.97 by its binary form.
        Some(p) => format!(
            "{tilde}{:.2}%",
            ((p * 100.0 + 1e-6).floor() / 100.0).min(99.99)
        ),
    }
}

/// The hours behind [`crash_free_label`]: how much of them heartbeats measured
/// and how much contacts estimated, and when counting began.
pub fn crash_free_note(
    crash_free: f64,
    measured: f64,
    estimated: f64,
    since: Option<i64>,
) -> String {
    match since {
        None => "no uptime recorded yet".into(),
        Some(since) => format!(
            "{crash_free:.1} of {:.1} h · {measured:.1} measured, {estimated:.1} estimated · since {}",
            measured + estimated,
            format_ts(since)
        ),
    }
}

/// Whether there is anything to say about a target's health. Counting starts
/// at `since`, so without one the counts are all zero.
pub fn has_health(h: &raptor_api_types::TargetHealthRest) -> bool {
    h.since.is_some() || h.last_reboot.is_some() || h.last_crash_at.is_some()
}

/// The line under a target's crash count. The count is for the installed set,
/// the latest crash for any.
pub fn target_crashes_note(now_ms: i64, h: &raptor_api_types::TargetHealthRest) -> String {
    let counted = match (h.since, h.abnormal_reboots) {
        (None, _) => "nothing counted yet".into(),
        (_, 1) => "1 abnormal reboot".into(),
        (_, n) => format!("{n} abnormal reboots"),
    };
    match h.last_crash_at {
        None => counted,
        at => format!(
            "{counted} · last crash on any set {} ago",
            relative_age(now_ms, at)
        ),
    }
}

/// How old the newest heartbeat may be before a target stops counting as up:
/// raptord beats hourly and the server itself falls back to the estimate after
/// three missed beats, so a beat newer than three hours means the device is
/// presumably still up. A device beating slower than hourly is simply older,
/// and says so through its heartbeats' age.
const UPTIME_STALE_MS: i64 = 3 * 60 * 60 * 1000;

/// Whether a heartbeat is known to be from a boot that has ended: raptord
/// sends the one it wrote at shutdown after the next boot, just before that
/// boot's reboot report. Another boot's report that came before the heartbeat
/// says nothing, as the heartbeat's own boot may not have been reported.
fn from_earlier_boot(
    hb: &raptor_api_types::HeartbeatRest,
    last_reboot: Option<&raptor_api_types::RebootReportRest>,
) -> bool {
    last_reboot.is_some_and(|r| r.boot_id != hb.boot_id && r.created_at >= hb.created_at)
}

/// The uptime figure: the device's time since boot, extrapolated from the
/// newest heartbeat while it is fresh, and frozen at the newest one —
/// `last seen up …` — once the device has gone quiet, or `was up …` if it has
/// rebooted since. `—` without a heartbeat carrying an uptime.
pub fn uptime_label(
    now_ms: i64,
    latest: Option<&raptor_api_types::HeartbeatRest>,
    last_reboot: Option<&raptor_api_types::RebootReportRest>,
) -> String {
    let Some(hb) = latest else {
        return "—".into();
    };
    let Some(uptime_ms) = hb.uptime_ms else {
        return "—".into();
    };
    let age = (now_ms - hb.created_at).max(0);
    if from_earlier_boot(hb, last_reboot) {
        format!("was up {}", format_duration(uptime_ms))
    } else if age > UPTIME_STALE_MS {
        format!("last seen up {}", format_duration(uptime_ms))
    } else {
        format!("up {}", format_duration(uptime_ms + age))
    }
}

/// The line under the uptime figure: how old the newest heartbeat is and
/// whether the device has rebooted since, or that it has never sent one.
pub fn uptime_note(
    now_ms: i64,
    latest: Option<&raptor_api_types::HeartbeatRest>,
    last_reboot: Option<&raptor_api_types::RebootReportRest>,
) -> String {
    let Some(hb) = latest else {
        return "no heartbeats".into();
    };
    let age = relative_age(now_ms, Some(hb.created_at));
    if from_earlier_boot(hb, last_reboot) {
        format!("before the last reboot · heartbeat {age} ago")
    } else {
        format!("heartbeat {age} ago")
    }
}

/// A duration as an uptime reads: `12s`, `42m`, `5h 12m`, `3d 4h`.
pub fn format_duration(ms: i64) -> String {
    let ms = ms.max(0);
    let (s, m, h, d) = (ms / 1000, ms / 60_000, ms / 3_600_000, ms / 86_400_000);
    if d > 0 {
        format!("{d}d {}h", h % 24)
    } else if h > 0 {
        format!("{h}h {}m", m % 60)
    } else if m > 0 {
        format!("{m}m")
    } else {
        format!("{s}s")
    }
}

/// A metric's value with a unit only where raptord documents one: names ending
/// `_pct` are percentages and `_c` is Celsius. Anything else is shown as the
/// number it is.
pub fn metric_value(name: &str, value: f64) -> String {
    if name.ends_with("_pct") {
        format!("{value:.1}%")
    } else if name.ends_with("_c") {
        format!("{value:.1} °C")
    } else {
        value.to_string()
    }
}

/// How far apart two heartbeats' intervals may be and still join: they don't
/// meet exactly, and raptor allows as much when it counts them.
const HEARTBEAT_GAP_MS: i64 = 5 * 60 * 1000;

/// One metric's history across heartbeats as runs of the beats that carry it,
/// oldest first. A beat without the metric ends a run, and so does time no
/// beat covers: a gap is missing data — the history line breaks there, never
/// drawn at zero and never joined across.
pub fn metric_history(
    heartbeats: &[raptor_api_types::HeartbeatRest],
    name: &str,
) -> Vec<Vec<(i64, f64)>> {
    // The line runs by the device's clock, not by arrival; a skewed clock
    // only reorders, and equal times keep their arrival order.
    let mut beats: Vec<&raptor_api_types::HeartbeatRest> = heartbeats.iter().collect();
    beats.sort_by_key(|hb| hb.time);
    let mut runs: Vec<Vec<(i64, f64)>> = Vec::new();
    let mut open: Option<Vec<(i64, f64)>> = None;
    let mut covered_to = 0;
    for hb in beats {
        if hb.time - hb.duration_ms - covered_to > HEARTBEAT_GAP_MS {
            runs.extend(open.take());
        }
        covered_to = hb.time;
        match hb.metrics.get(name) {
            Some(value) => open.get_or_insert_with(Vec::new).push((hb.time, *value)),
            None => {
                if let Some(run) = open.take() {
                    runs.push(run);
                }
            }
        }
    }
    if let Some(run) = open {
        runs.push(run);
    }
    runs
}

/// Maps a metric's runs into a `width`×`height` SVG box: x by time and y by
/// value across all runs, so a dip reads as a dip. Two pixels of padding keep
/// the line off the border; a flat or single-valued history sits in the
/// middle.
pub fn sparkline_points(runs: &[Vec<(i64, f64)>], width: f64, height: f64) -> Vec<Vec<(f64, f64)>> {
    const PAD: f64 = 2.0;
    let points: Vec<(i64, f64)> = runs.iter().flatten().copied().collect();
    if points.is_empty() {
        return Vec::new();
    }
    let (mut t_lo, mut t_hi, mut v_lo, mut v_hi) = (i64::MAX, i64::MIN, f64::MAX, f64::MIN);
    for &(t, v) in &points {
        t_lo = t_lo.min(t);
        t_hi = t_hi.max(t);
        v_lo = v_lo.min(v);
        v_hi = v_hi.max(v);
    }
    let x = |t: i64| {
        if t_hi == t_lo {
            width / 2.0
        } else {
            PAD + (t - t_lo) as f64 / (t_hi - t_lo) as f64 * (width - 2.0 * PAD)
        }
    };
    let y = |v: f64| {
        if v_hi == v_lo {
            height / 2.0
        } else {
            height - PAD - (v - v_lo) / (v_hi - v_lo) * (height - 2.0 * PAD)
        }
    };
    runs.iter()
        .map(|run| run.iter().map(|&(t, v)| (x(t), y(v))).collect())
        .collect()
}

/// Linux numbering, with the names the server uses in crash group titles.
pub fn signal_name(signal: Option<i32>) -> String {
    let Some(n) = signal else {
        return "—".into();
    };
    match n {
        3 => "SIGQUIT",
        4 => "SIGILL",
        5 => "SIGTRAP",
        6 => "SIGABRT",
        7 => "SIGBUS",
        8 => "SIGFPE",
        11 => "SIGSEGV",
        24 => "SIGXCPU",
        25 => "SIGXFSZ",
        31 => "SIGSYS",
        _ => return format!("signal {n}"),
    }
    .into()
}

/// A reboot reason as words: `hardware_watchdog` is "hardware watchdog".
pub fn reboot_reason(reason: &str) -> String {
    reason.replace('_', " ")
}

/// Largest stacktrace the console fetches; the server reads frames up to here too.
pub const STACKTRACE_MAX: i64 = 1024 * 1024;

/// The size of a report's stacktrace, whether it came alone or with a core.
pub fn stacktrace_size(c: &raptor_api_types::CrashReportRest) -> Option<i64> {
    c.stacktrace_size
        .or_else(|| (c.attachment_type == "stacktrace").then_some(c.attachment_size))
}

/// The crashed thread of a stacktrace, one `#0 module+offset` line per frame.
/// `None` when it is not in the documented shape or no frame lies in a known module.
pub fn crash_frames(stacktrace: &str) -> Option<String> {
    // A device controls both lists, and each `pc` is looked up in every module.
    const SHOWN: usize = 100;
    let trace: serde_json::Value = serde_json::from_str(stacktrace).ok()?;
    let threads = trace["threads"].as_array()?;
    let thread = threads
        .iter()
        .find(|t| t["crashed"] == true)
        .or_else(|| threads.first())?;
    let frames = thread["frames"].as_array()?;
    let located: Vec<_> = frames
        .iter()
        .take(SHOWN)
        .map(|f| locate_frame(f, &trace["modules"]))
        .collect();
    if located.iter().all(Option::is_none) {
        return None;
    }
    let mut lines: Vec<String> = located
        .into_iter()
        .enumerate()
        .map(|(i, l)| match l {
            Some((module, offset)) => format!("#{i} {}+{offset:#x}", file_name(module)),
            None => format!("#{i} ??"),
        })
        .collect();
    if frames.len() > SHOWN {
        lines.push(format!("… {} more in the download", frames.len() - SHOWN));
    }
    Some(lines.join("\n"))
}

/// A frame's module and its offset there: given, or worked out from `pc`.
fn locate_frame<'a>(
    frame: &'a serde_json::Value,
    modules: &'a serde_json::Value,
) -> Option<(&'a str, u64)> {
    // An integer or a `"0x..."` string.
    let address = |v: &serde_json::Value| {
        v.as_u64()
            .or_else(|| u64::from_str_radix(v.as_str()?.strip_prefix("0x")?, 16).ok())
    };
    if let (Some(module), Some(offset)) = (frame["module"].as_str(), address(&frame["offset"])) {
        return Some((module, offset));
    }
    let pc = address(&frame["pc"])?;
    modules.as_array()?.iter().find_map(|m| {
        let (base, end) = (address(&m["base"])?, address(&m["end"])?);
        (base..end)
            .contains(&pc)
            .then_some((m["path"].as_str()?, pc - base))
    })
}

/// The last path component, as in crash group titles. A line break in a name
/// must not look like another frame.
fn file_name(path: &str) -> String {
    let path = path.strip_suffix(" (deleted)").unwrap_or(path);
    let name = path.rsplit('/').find(|p| !p.is_empty()).unwrap_or(path);
    name.chars()
        .take(128)
        .map(|c| if c.is_control() { '?' } else { c })
        .collect()
}

/// `fw 1.0, fw 1.1`, shortened past three sets.
pub fn set_names(sets: &[raptor_api_types::DsRef]) -> String {
    const SHOWN: usize = 3;
    if sets.is_empty() {
        return "—".into();
    }
    let names: Vec<String> = sets
        .iter()
        .take(SHOWN)
        .map(|d| format!("{} {}", d.name, d.version))
        .collect();
    let more = sets.len().saturating_sub(SHOWN);
    let tail = if more > 0 {
        format!(" +{more}")
    } else {
        String::new()
    };
    format!("{}{tail}", names.join(", "))
}

/// What a state *means*, independent of how it is painted.
///
/// This module is compiled and tested on the host and holds no presentation:
/// returning Tailwind class strings from here is what previously made a palette
/// change a code change, and what made a light theme impossible. Components map
/// a tone onto tokens; see `components::tone_badge` / `components::tone_fill`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    /// Where it should be: in sync, finished.
    Ok,
    /// Working on it: pending, running, downloading.
    Pending,
    /// Needs a human: error, stopped.
    Error,
    /// Known but not yet acted on: registered, scheduled.
    Info,
    /// No signal either way: ready, canceled, unknown.
    Neutral,
}

/// The glyph raptorctl draws for a tone, so text-only output (tooltips, copied
/// summaries) reads the same in the console and the terminal.
pub fn tone_glyph(tone: Tone) -> &'static str {
    match tone {
        Tone::Ok => "●",
        Tone::Pending => "◐",
        Tone::Error => "✕",
        Tone::Info | Tone::Neutral => "○",
    }
}

/// Segments of a rollout progress bar, most-advanced first: (label, tone,
/// count). Empty buckets are dropped so the bar has no zero-width slivers and
/// the legend only names states that actually occurred.
pub fn progress_segments(
    c: &raptor_api_types::RolloutTargetsPerStatus,
) -> Vec<(&'static str, Tone, i64)> {
    [
        ("finished", Tone::Ok, c.finished),
        ("running", Tone::Pending, c.running),
        ("error", Tone::Error, c.error),
        ("cancelled", Tone::Neutral, c.cancelled),
        ("scheduled", Tone::Info, c.scheduled),
        ("not started", Tone::Neutral, c.notstarted),
    ]
    .into_iter()
    .filter(|(_, _, n)| *n > 0)
    .collect()
}

pub fn progress_summary(c: &raptor_api_types::RolloutTargetsPerStatus, total: i64) -> String {
    let mut parts = vec![format!("{} of {total} finished", c.finished)];
    parts.extend(
        progress_segments(c)
            .into_iter()
            .filter(|(label, _, _)| *label != "finished")
            .map(|(label, _, count)| format!("{count} {label}")),
    );
    parts.join("; ")
}

/// `n` as a percentage of `total`, clamped to 0–100 (0 when `total` is 0) —
/// used as a CSS width, where a NaN or out-of-range value would break layout.
pub fn percent(n: i64, total: i64) -> f64 {
    if total <= 0 {
        return 0.0;
    }
    (n as f64 * 100.0 / total as f64).clamp(0.0, 100.0)
}

/// How a rollout decides which targets belong to it. Spelled out rather than
/// shown as a bare "dynamic" flag, because the consequence — that the rollout
/// will not end on its own — is the part an operator needs.
pub fn rollout_membership(dynamic: bool) -> &'static str {
    if dynamic {
        "Dynamic — keeps absorbing newly-matching targets; runs until stopped"
    } else {
        "Static — the targets that matched when it was created"
    }
}

/// (display label, tone) for a target `updateStatus` or a rollout/group state.
///
/// The label is deliberately not just the raw key — `in_sync` reads as
/// "in sync" — because the badge shows a word next to its colour rather than
/// relying on colour alone.
pub fn status_style(update_status: &str) -> (&'static str, Tone) {
    // A cancellation's own lifecycle. Never a success or a failure of the
    // update itself, so the whole family reads neutral.
    if let Some(rest) = update_status.strip_prefix("cancel_") {
        return match rest {
            "rejected" => ("cancel rejected", Tone::Pending),
            "closed" => ("cancel closed", Tone::Neutral),
            _ => ("cancelling", Tone::Neutral),
        };
    }
    match update_status {
        "in_sync" => ("in sync", Tone::Ok),
        "pending" => ("pending", Tone::Pending),
        "error" => ("error", Tone::Error),
        "registered" => ("registered", Tone::Info),
        // rollout / rollout-group lifecycle states
        "ready" => ("ready", Tone::Neutral),
        // Parked on an operator decision (#17) — nothing is deploying, so like
        // `wait_for_confirmation` it must not read as "running".
        "waiting_for_approval" => ("waiting for approval", Tone::Info),
        // A terminal rejection: the rollout can never be started.
        "approval_denied" => ("approval denied", Tone::Error),
        "scheduled" => ("scheduled", Tone::Info),
        "running" => ("running", Tone::Pending),
        "paused" => ("paused", Tone::Pending),
        "finished" => ("finished", Tone::Ok),
        "canceled" => ("canceled", Tone::Neutral),
        "canceling" | "cancelling" => ("cancelling", Tone::Pending),
        // Cancels are out to the devices but not all acknowledged yet.
        "stopping" => ("stopping", Tone::Pending),
        "stopped" => ("stopped", Tone::Error),
        // Action-status history entries. These are the `execution` values a
        // device reports over DDI, so the set is whatever the client sends.
        "download" => ("download", Tone::Pending),
        // Server-written when `[action_status_codes] retrieved` is set.
        "retrieved" => ("retrieved", Tone::Info),
        "downloaded" => ("downloaded", Tone::Pending),
        "proceeding" => ("proceeding", Tone::Pending),
        "resumed" => ("resumed", Tone::Pending),
        // `closed` means the device stopped working on the action; on its own it
        // says nothing about whether the install succeeded. Painting it green
        // would call a failed update a success, so it stays neutral and the
        // action's own status carries the outcome.
        "closed" => ("closed", Tone::Neutral),
        "confirmed" => ("confirmed", Tone::Info),
        "rejected" => ("rejected", Tone::Error),
        "denied" => ("denied", Tone::Error),
        // An action parked pending operator/device confirmation — not yet
        // deploying, so it must not read as "running" (Tone::Pending).
        "wait_for_confirmation" => ("waiting for confirmation", Tone::Info),
        // A reboot the server counts as a fault.
        "abnormal" => ("abnormal", Tone::Error),
        _ => ("unknown", Tone::Neutral),
    }
}

/// A repeated-fetch-with-no-feedback warning for an active action (#77): a
/// device stuck re-fetching `deploymentBase` without ever reporting back looks
/// identical to a slow install otherwise. `count` is fetches since the last
/// feedback; a couple is normal (a fresh poll after a restart, say), so the
/// threshold sits just above that.
const FETCH_STALL_THRESHOLD: i32 = 3;

pub fn fetch_stall_label(status: &str, count: i32) -> Option<String> {
    if status == "pending" && count >= FETCH_STALL_THRESHOLD {
        Some(format!("fetched {count}×, no feedback"))
    } else {
        None
    }
}

/// Which field of the target-filter form an API write error belongs to. The
/// server validates FIQL at write time (400) and rejects duplicate names (409),
/// so the status alone says where the message goes; anything else is a
/// form-level failure worth a toast.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FilterField {
    Name,
    Query,
}

pub fn filter_error_field(status: u16) -> Option<FilterField> {
    match status {
        400 => Some(FilterField::Query),
        409 => Some(FilterField::Name),
        _ => None,
    }
}

/// Label for a filter's auto-assign column: the distribution set plus its action
/// type, or `None` when nothing is attached. `ds` is the resolved set name; it is
/// absent when the set is outside the page of sets the list page loaded, in which
/// case the id stands in.
pub fn auto_assign_label(
    ds_id: Option<i64>,
    ds: Option<&str>,
    action_type: Option<&str>,
) -> Option<String> {
    let id = ds_id?;
    let name = ds
        .map(str::to_string)
        .unwrap_or_else(|| format!("DS #{id}"));
    Some(match action_type.filter(|t| !t.is_empty()) {
        Some(t) => format!("{name} · {t}"),
        None => name,
    })
}

/// Tenant-configuration keys in the order the console shows them: the polling
/// interval first, then the workflow toggles, then the auth modes.
pub const CONFIG_ORDER: &[&str] = &[
    "pollingTime",
    "user.confirmation.flow.enabled",
    "rollout.approval.enabled",
    "multi.assignments.enabled",
    "authentication.targettoken.enabled",
    "authentication.gatewaytoken.enabled",
];

/// The keys to render, known ones in [`CONFIG_ORDER`] first. Keys the server
/// grows later are appended rather than dropped — they arrive from a
/// `BTreeMap`, so the tail stays alphabetical.
pub fn ordered_config_keys(keys: &[&str]) -> Vec<String> {
    let known = CONFIG_ORDER
        .iter()
        .filter(|k| keys.contains(k))
        .map(|k| (*k).to_string());
    let rest = keys
        .iter()
        .filter(|k| !CONFIG_ORDER.contains(k))
        .map(|k| (*k).to_string());
    known.chain(rest).collect()
}

/// Operator-facing label for a tenant-config key; unknown keys show verbatim.
pub fn config_label(key: &str) -> &str {
    match key {
        "pollingTime" => "Polling interval",
        "user.confirmation.flow.enabled" => "Confirmation flow",
        "rollout.approval.enabled" => "Rollout approval",
        "multi.assignments.enabled" => "Multi-assignment",
        "authentication.targettoken.enabled" => "Target token auth",
        "authentication.gatewaytoken.enabled" => "Gateway token auth",
        other => other,
    }
}

/// A tenant-config value as text. The flags are booleans and the polling
/// interval a string; anything else falls back to its JSON rendering.
pub fn format_config_value(v: &serde_json::Value) -> String {
    match v {
        serde_json::Value::Bool(true) => "enabled".into(),
        serde_json::Value::Bool(false) => "disabled".into(),
        serde_json::Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

/// Coalesces bursts of change marks into at most one refetch per key per second.
/// Marks arriving inside the window are kept for the next due tick.
pub struct Dirty<K> {
    pending: std::collections::HashSet<K>,
    last: std::collections::HashMap<K, i64>,
}

impl<K> Default for Dirty<K> {
    fn default() -> Self {
        Self {
            pending: Default::default(),
            last: Default::default(),
        }
    }
}

impl<K: Eq + std::hash::Hash + Clone> Dirty<K> {
    pub fn mark(&mut self, k: K) {
        self.pending.insert(k);
    }

    pub fn take_due(&mut self, now_ms: i64) -> Vec<K> {
        let due: Vec<K> = self
            .pending
            .iter()
            .filter(|k| self.last.get(*k).is_none_or(|t| now_ms - t >= 1000))
            .cloned()
            .collect();
        for k in &due {
            self.pending.remove(k);
            self.last.insert(k.clone(), now_ms);
        }
        due
    }

    /// Calls `on_due` for each due key; a key it reports as busy (`false`) stays
    /// marked. The borrow is released first so `on_due` may mark keys itself.
    pub fn run_due(
        this: &std::cell::RefCell<Self>,
        now_ms: i64,
        mut on_due: impl FnMut(K) -> bool,
    ) {
        let due = this.borrow_mut().take_due(now_ms);
        for k in due {
            if !on_due(k.clone()) {
                this.borrow_mut().mark(k);
            }
        }
    }
}

/// "42% · 5.0 / 100.0 MiB"; an empty artifact reads as done.
pub fn progress_label(sent: u64, total: u64) -> String {
    if total == 0 {
        return "100%".into();
    }
    let mib = |b: u64| b as f64 / 1_048_576.0;
    format!(
        "{}% · {:.1} / {:.1} MiB",
        sent * 100 / total,
        mib(sent),
        mib(total)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dirty_coalesces_within_a_second() {
        let mut d = Dirty::default();
        d.mark("A");
        assert_eq!(d.take_due(0), vec!["A"]);
        d.mark("A");
        d.mark("A");
        assert!(d.take_due(500).is_empty());
        assert_eq!(d.take_due(1000), vec!["A"]);
        assert!(d.take_due(2500).is_empty());
    }

    #[test]
    fn run_due_retries_a_busy_key_until_it_starts() {
        let d = std::cell::RefCell::new(Dirty::default());
        d.borrow_mut().mark("A");
        let mut calls = 0;
        Dirty::run_due(&d, 0, |_| {
            calls += 1;
            false
        });
        Dirty::run_due(&d, 1000, |_| {
            calls += 1;
            true
        });
        Dirty::run_due(&d, 2000, |_| {
            calls += 1;
            true
        });
        assert_eq!(calls, 2);
    }

    #[test]
    fn run_due_lets_a_slow_fetch_land_under_constant_events() {
        let d = std::cell::RefCell::new(Dirty::default());
        let mut finishes_at = None;
        let mut landed = 0;
        for now in (0..10_000).step_by(250) {
            d.borrow_mut().mark("A");
            if finishes_at.is_some_and(|t| now >= t) {
                finishes_at = None;
                landed += 1;
            }
            Dirty::run_due(&d, now, |_| {
                let idle = finishes_at.is_none();
                if idle {
                    finishes_at = Some(now + 1500);
                }
                idle
            });
        }
        assert!(landed >= 3, "only {landed} fetches landed");
    }

    #[test]
    fn progress_label_formats() {
        assert_eq!(
            progress_label(52_428_800, 104_857_600),
            "50% · 50.0 / 100.0 MiB"
        );
        assert_eq!(progress_label(0, 0), "100%");
    }

    #[test]
    fn fiql_builds_wildcard_or_query() {
        assert_eq!(
            fiql_contains(&["name", "controllerId"], "dev"),
            Some("name==*dev*,controllerId==*dev*".to_string())
        );
        assert_eq!(fiql_contains(&["name"], "  "), None);
        assert_eq!(fiql_contains(&["name"], ""), None);
    }

    #[test]
    fn fiql_and_parenthesises_or_groups() {
        assert_eq!(
            fiql_and(&[fiql_contains(&["name"], "dev"), fiql_tag("beta")]),
            Some("(name==*dev*);(tag=='beta')".to_string())
        );
        // a single term still round-trips, and empties drop out
        assert_eq!(fiql_and(&[fiql_tag("beta")]), Some("(tag=='beta')".into()));
        assert_eq!(fiql_and(&[None, None]), None);
        assert_eq!(fiql_and(&[]), None);
    }

    #[test]
    fn fiql_tag_quotes_the_name() {
        assert_eq!(fiql_tag("eu west"), Some("tag=='eu west'".into()));
        assert_eq!(fiql_tag("  "), None);
        // a quote in the name can't break out of the quoted value
        assert_eq!(fiql_tag("a'b"), Some("tag=='ab'".into()));
    }

    #[test]
    fn fiql_eq_keeps_group_wildcards() {
        // quoting must not disarm the `*` — this is the hierarchical filter
        assert_eq!(
            fiql_eq("group", "plant-a/*"),
            Some("group=='plant-a/*'".into())
        );
        assert_eq!(fiql_eq("group", " "), None);
    }

    #[test]
    fn tag_colour_accepts_only_hex() {
        assert_eq!(tag_colour(Some("#ff0000")), Some("#ff0000".into()));
        assert_eq!(tag_colour(Some(" #abc ")), Some("#abc".into()));
        assert_eq!(tag_colour(None), None);
        assert_eq!(tag_colour(Some("red")), None);
        assert_eq!(tag_colour(Some("#12345")), None);
        assert_eq!(tag_colour(Some("#zzzzzz")), None);
        // no CSS injection through the style attribute
        assert_eq!(tag_colour(Some("#fff;background:url(x)")), None);
    }

    #[test]
    fn urlencode_escapes_reserved() {
        assert_eq!(urlencode("name==*a b*"), "name%3D%3D%2Aa%20b%2A");
        assert_eq!(urlencode("plain-safe_1.0~x"), "plain-safe_1.0~x");
    }

    #[test]
    fn timestamps_render() {
        assert_eq!(format_ts(0), "1970-01-01 00:00 UTC");
    }

    #[test]
    fn relative_age_scales_and_never_goes_negative() {
        let now = 1_000_000_000;
        let ago = |secs: i64| relative_age(now, Some(now - secs * 1000));
        assert_eq!(ago(0), "0s");
        assert_eq!(ago(45), "45s");
        assert_eq!(ago(60), "1m");
        assert_eq!(ago(59 * 60), "59m");
        assert_eq!(ago(3600), "1h");
        assert_eq!(ago(23 * 3600), "23h");
        assert_eq!(ago(86_400), "1d");
        assert_eq!(ago(400 * 86_400), "400d");
        // Never polled is its own answer, not "a very long time ago".
        assert_eq!(relative_age(now, None), "never");
        // A device clock ahead of ours, or ours behind the server, must not
        // produce a negative age.
        assert_eq!(relative_age(now, Some(now + 60_000)), "0s");
    }

    #[test]
    fn progress_segments_drop_empty_buckets_and_keep_order() {
        let c = raptor_api_types::RolloutTargetsPerStatus {
            notstarted: 0,
            scheduled: 4,
            running: 2,
            error: 1,
            finished: 3,
            cancelled: 0,
        };
        let labels: Vec<_> = progress_segments(&c).iter().map(|s| s.0).collect();
        assert_eq!(labels, ["finished", "running", "error", "scheduled"]);
        assert_eq!(progress_segments(&c)[0].2, 3);
        assert_eq!(progress_segments(&c)[0].1, Tone::Ok);
        assert!(progress_segments(&Default::default()).is_empty());
    }

    #[test]
    fn progress_summary_names_each_visible_status() {
        let c = raptor_api_types::RolloutTargetsPerStatus {
            finished: 3,
            running: 2,
            error: 1,
            ..Default::default()
        };
        assert_eq!(
            progress_summary(&c, 10),
            "3 of 10 finished; 2 running; 1 error"
        );
    }

    #[test]
    fn percent_is_bounded() {
        assert_eq!(percent(3, 4), 75.0);
        assert_eq!(percent(1, 0), 0.0);
        assert_eq!(percent(5, -1), 0.0);
        assert_eq!(percent(9, 4), 100.0);
    }

    #[test]
    fn status_style_covers_known_states() {
        for s in [
            "in_sync",
            "pending",
            "error",
            "registered",
            "ready",
            "scheduled",
            "running",
            "paused",
            "finished",
            "canceled",
            "unknown",
            "???",
        ] {
            let (label, _tone) = status_style(s);
            assert!(!label.is_empty(), "{s} has no label");
        }
        // The states an operator must act on must not collapse into the same
        // tone as the states they can ignore.
        assert_eq!(status_style("error").1, Tone::Error);
        assert_eq!(status_style("stopped").1, Tone::Error);
        // Still draining, so it must not read as already-terminal.
        assert_eq!(status_style("stopping").1, Tone::Pending);
        assert_eq!(status_style("in_sync").1, Tone::Ok);
        assert_eq!(status_style("???").1, Tone::Neutral);

        // Device-reported DDI execution values, as they appear in an action's
        // status history.
        assert_eq!(status_style("download").1, Tone::Pending);
        assert_eq!(status_style("retrieved"), ("retrieved", Tone::Info));
        assert_eq!(status_style("downloaded").1, Tone::Pending);
        assert_eq!(status_style("proceeding").1, Tone::Pending);
        assert_eq!(status_style("rejected").1, Tone::Error);
        assert_eq!(status_style("denied").1, Tone::Error);

        // Rollout approval states (#17). A rollout held for approval is
        // waiting on a person, not failing; a denied one is terminal.
        assert_eq!(
            status_style("waiting_for_approval"),
            ("waiting for approval", Tone::Info)
        );
        assert_eq!(
            status_style("approval_denied"),
            ("approval denied", Tone::Error)
        );
        assert_eq!(status_style("confirmed").1, Tone::Info);
        assert_eq!(status_style("abnormal"), ("abnormal", Tone::Error));
        // Waiting for confirmation is paused, not running — it must not share
        // the running/pending tone.
        assert_ne!(status_style("wait_for_confirmation").1, Tone::Pending);
        // `closed` alone does not mean success — a failed install closes too, so
        // it must never render as Ok.
        assert_ne!(status_style("closed").1, Tone::Ok);
        // The cancel_* family is a cancellation's lifecycle, never the update's
        // own success or failure.
        assert_eq!(status_style("cancel_closed").1, Tone::Neutral);
        assert_eq!(status_style("cancel_rejected").1, Tone::Pending);
        assert_eq!(status_style("cancel_anything_else").1, Tone::Neutral);
        assert_eq!(status_style("cancel_closed").0, "cancel closed");
        // No Tailwind class ever leaves this module again — that is what makes a
        // palette change an edit to tailwind.css rather than to Rust.
        assert!(!format!("{:?}", status_style("error")).contains("bg-"));
    }

    #[test]
    fn filter_errors_map_to_their_field() {
        assert_eq!(filter_error_field(400), Some(FilterField::Query));
        assert_eq!(filter_error_field(409), Some(FilterField::Name));
        assert_eq!(filter_error_field(404), None);
        assert_eq!(filter_error_field(500), None);
    }

    #[test]
    fn auto_assign_labels_cover_missing_pieces() {
        assert_eq!(
            auto_assign_label(Some(7), Some("fleet 1.0"), Some("forced")),
            Some("fleet 1.0 · forced".into())
        );
        assert_eq!(
            auto_assign_label(Some(7), None, Some("soft")),
            Some("DS #7 · soft".into())
        );
        assert_eq!(
            auto_assign_label(Some(7), Some("fleet 1.0"), None),
            Some("fleet 1.0".into())
        );
        assert_eq!(auto_assign_label(None, None, Some("forced")), None);
    }

    #[test]
    fn config_keys_order_known_first_and_keep_the_rest() {
        // as the server sends them: a BTreeMap, so alphabetical
        let keys = [
            "authentication.gatewaytoken.enabled",
            "pollingTime",
            "some.future.key",
            "user.confirmation.flow.enabled",
        ];
        assert_eq!(
            ordered_config_keys(&keys),
            vec![
                "pollingTime",
                "user.confirmation.flow.enabled",
                "authentication.gatewaytoken.enabled",
                "some.future.key",
            ]
        );
        assert!(ordered_config_keys(&[]).is_empty());
    }

    #[test]
    fn config_values_render_as_text() {
        use serde_json::json;
        assert_eq!(format_config_value(&json!(true)), "enabled");
        assert_eq!(format_config_value(&json!(false)), "disabled");
        assert_eq!(format_config_value(&json!("30s")), "30s");
        assert_eq!(format_config_value(&json!(5)), "5");
        // unknown keys have no friendly label and show as sent
        assert_eq!(config_label("pollingTime"), "Polling interval");
        assert_eq!(config_label("some.future.key"), "some.future.key");
    }

    #[test]
    fn fetch_stall_label_needs_pending_and_a_few_fetches() {
        assert_eq!(
            fetch_stall_label("pending", 3),
            Some("fetched 3×, no feedback".into())
        );
        assert_eq!(fetch_stall_label("pending", 0), None);
        assert_eq!(fetch_stall_label("pending", 2), None);
        // a finished action re-fetching installedBase isn't a stall
        assert_eq!(fetch_stall_label("finished", 9), None);
    }

    #[test]
    fn name_and_version_validation_is_specific() {
        assert_eq!(name_version_error("", "1.0"), Some("Name is required"));
        assert_eq!(name_version_error("fleet", ""), Some("Version is required"));
        assert_eq!(name_version_error("fleet", "1.0"), None);
    }

    #[test]
    fn sort_headers_cycle_ascending_then_descending() {
        assert_eq!(next_sort("", "status"), "status");
        assert_eq!(next_sort("status", "status"), "-status");
        assert_eq!(next_sort("-status", "status"), "status");
        assert_eq!(next_sort("status", "updated"), "updated");
    }

    #[test]
    fn api_sort_maps_url_key_and_direction() {
        let fields = [("state", "updateStatus")];
        assert_eq!(
            api_sort("state", &fields).as_deref(),
            Some("updateStatus:ASC")
        );
        assert_eq!(
            api_sort("-state", &fields).as_deref(),
            Some("updateStatus:DESC")
        );
        assert_eq!(api_sort("progress", &fields), None);
        assert_eq!(api_sort("", &fields), None);
    }

    #[test]
    fn crash_free_never_overstates() {
        assert_eq!(crash_free_label(None, false), "—");
        assert_eq!(crash_free_label(Some(100.0), true), "~100%");
        // Every hour measured: no tilde anywhere.
        assert_eq!(crash_free_label(Some(100.0), false), "100%");
        assert_eq!(crash_free_label(Some(99.999_999_9), false), "99.99%");
        assert_eq!(crash_free_label(Some(99.98), true), "~99.98%");
        assert_eq!(crash_free_label(Some(0.0), false), "0.00%");
    }

    #[test]
    fn crash_free_note_shows_measured_and_estimated() {
        assert_eq!(
            crash_free_note(0.0, 0.0, 0.0, None),
            "no uptime recorded yet"
        );
        let want = format!(
            "11.0 of 12.0 h · 9.0 measured, 3.0 estimated · since {}",
            format_ts(0)
        );
        assert_eq!(crash_free_note(11.04, 9.0, 3.0, Some(0)), want);
    }

    fn beat(
        time: i64,
        created_at: i64,
        uptime_ms: Option<i64>,
        metrics: &[(&str, f64)],
    ) -> raptor_api_types::HeartbeatRest {
        raptor_api_types::HeartbeatRest {
            id: 0,
            boot_id: String::new(),
            time,
            duration_ms: 0,
            uptime_ms,
            software_version: None,
            distribution_set_id: None,
            crashes: 0,
            metrics: metrics.iter().map(|&(k, v)| (k.to_string(), v)).collect(),
            created_at,
        }
    }

    #[test]
    fn uptime_runs_while_fresh_and_freezes_when_stale() {
        // Booted 3d 4h ago; the newest beat is 2m old, so the device counts
        // as up and the figure runs.
        let fresh = beat(0, 600_000, Some(273_600_000), &[]);
        assert_eq!(uptime_label(720_000, Some(&fresh), None), "up 3d 4h");
        // The same beat 4h old: the device has gone quiet, the figure freezes.
        let stale = beat(0, 600_000, Some(273_600_000), &[]);
        assert_eq!(
            uptime_label(15_000_000, Some(&stale), None),
            "last seen up 3d 4h"
        );
        // No heartbeat, or none carrying an uptime: nothing to say.
        assert_eq!(uptime_label(0, None, None), "—");
        assert_eq!(uptime_label(0, Some(&beat(0, 0, None, &[])), None), "—");
        assert_eq!(uptime_note(720_000, None, None), "no heartbeats");
        assert_eq!(uptime_note(720_000, Some(&fresh), None), "heartbeat 2m ago");
    }

    #[test]
    fn uptime_of_an_earlier_boot_does_not_run() {
        let reboot = |boot_id: &str, created_at| raptor_api_types::RebootReportRest {
            id: 0,
            reason: "reboot".into(),
            abnormal: false,
            boot_id: boot_id.into(),
            time: 0,
            software_version: None,
            created_at,
        };
        let mut hb = beat(0, 600_000, Some(273_600_000), &[]);
        hb.boot_id = "b".into();
        let label = |now, r| uptime_label(now, Some(&hb), Some(&r));
        let note = |r| uptime_note(720_000, Some(&hb), Some(&r));

        // Sent after the next boot, just before that boot's report.
        assert_eq!(label(720_000, reboot("c", 601_000)), "was up 3d 4h");
        assert_eq!(label(720_000, reboot("c", 600_000)), "was up 3d 4h");
        assert_eq!(label(15_000_000, reboot("c", 601_000)), "was up 3d 4h");
        assert_eq!(
            note(reboot("c", 601_000)),
            "before the last reboot · heartbeat 2m ago"
        );
        // From the reported boot, whichever arrived first.
        assert_eq!(label(720_000, reboot("b", 1_000)), "up 3d 4h");
        assert_eq!(label(720_000, reboot("b", 601_000)), "up 3d 4h");
        // An old report; the heartbeat's own boot was never reported.
        assert_eq!(label(720_000, reboot("a", 1_000)), "up 3d 4h");
        assert_eq!(note(reboot("a", 1_000)), "heartbeat 2m ago");
    }

    #[test]
    fn durations_read_as_uptimes() {
        assert_eq!(format_duration(0), "0s");
        assert_eq!(format_duration(12_345), "12s");
        assert_eq!(format_duration(2_520_000), "42m");
        assert_eq!(format_duration(18_720_000), "5h 12m");
        assert_eq!(format_duration(273_600_000), "3d 4h");
        assert_eq!(format_duration(-5), "0s");
    }

    #[test]
    fn metric_history_breaks_at_gaps() {
        // Newest first, as the API serves them.
        let beats = vec![
            beat(40_000, 4, None, &[("cpu_used_pct", 3.0)]),
            beat(30_000, 3, None, &[("cpu_used_pct", 2.0)]),
            beat(20_000, 2, None, &[("cpu_used_pct", 1.0)]),
            // A beat without the metric: the run ends here, it is not joined
            // across and never drawn at zero.
            beat(10_000, 1, None, &[]),
        ];
        assert_eq!(
            metric_history(&beats, "cpu_used_pct"),
            vec![vec![(20_000, 1.0), (30_000, 2.0), (40_000, 3.0)]]
        );
        // Two gaps split two single-point runs.
        let gapped = vec![
            beat(30_000, 3, None, &[("m", 3.0)]),
            beat(20_000, 2, None, &[]),
            beat(10_000, 1, None, &[("m", 1.0)]),
        ];
        assert_eq!(
            metric_history(&gapped, "m"),
            vec![vec![(10_000, 1.0)], vec![(30_000, 3.0)]]
        );
        // A metric nobody sent has no history at all.
        assert!(metric_history(&beats, "memory_used_pct").is_empty());
    }

    #[test]
    fn metric_history_breaks_where_no_beat_covers() {
        const HOUR: i64 = 3_600_000;
        let hourly = |time, value| {
            let mut hb = beat(time, 0, None, &[("m", value)]);
            hb.duration_ms = HOUR;
            hb
        };
        // Intervals that don't quite meet still join.
        let late = 2 * HOUR + HEARTBEAT_GAP_MS;
        let contiguous = [hourly(late, 2.0), hourly(HOUR, 1.0)];
        assert_eq!(
            metric_history(&contiguous, "m"),
            vec![vec![(HOUR, 1.0), (late, 2.0)]]
        );
        // Off for two days.
        let back = 50 * HOUR;
        let outage = [
            hourly(back + HOUR, 4.0),
            hourly(back, 3.0),
            hourly(2 * HOUR, 2.0),
            hourly(HOUR, 1.0),
        ];
        assert_eq!(
            metric_history(&outage, "m"),
            vec![
                vec![(HOUR, 1.0), (2 * HOUR, 2.0)],
                vec![(back, 3.0), (back + HOUR, 4.0)]
            ]
        );
    }

    #[test]
    fn metric_units_only_for_documented_names() {
        assert_eq!(metric_value("cpu_used_pct", 42.34), "42.3%");
        assert_eq!(metric_value("temperature_max_c", 55.0), "55.0 °C");
        assert_eq!(metric_value("failed_units", 3.0), "3");
        assert_eq!(metric_value("queue_depth", 2.5), "2.5");
        assert_eq!(metric_value("error_rate", 0.04), "0.04");
        assert_eq!(metric_value("supply_volts", 3.72), "3.72");
    }

    #[test]
    fn sparkline_maps_runs_into_the_box() {
        // A dip reads as a dip: the low value sits at the bottom, the high
        // one at the top, both inside the padding.
        let dip = vec![vec![(0, 0.0), (1000, 10.0)]];
        assert_eq!(
            sparkline_points(&dip, 120.0, 24.0),
            vec![vec![(2.0, 22.0), (118.0, 2.0)]]
        );
        // Flat and single-valued histories sit in the middle.
        let flat = vec![vec![(0, 5.0), (1000, 5.0)]];
        assert_eq!(
            sparkline_points(&flat, 120.0, 24.0),
            vec![vec![(2.0, 12.0), (118.0, 12.0)]]
        );
        let single = vec![vec![(0, 5.0)]];
        assert_eq!(
            sparkline_points(&single, 120.0, 24.0),
            vec![vec![(60.0, 12.0)]]
        );
        assert!(sparkline_points(&[], 120.0, 24.0).is_empty());
    }

    #[test]
    fn target_health_shows_once_there_is_something_to_say() {
        let mut h = raptor_api_types::TargetHealthRest::default();
        assert!(!has_health(&h));
        h.last_crash_at = Some(0);
        assert!(has_health(&h));
        assert_eq!(
            target_crashes_note(7_200_000, &h),
            "nothing counted yet · last crash on any set 2h ago"
        );
        // Reports expire, the counts don't.
        h.last_crash_at = None;
        h.since = Some(0);
        h.abnormal_reboots = 1;
        assert!(has_health(&h));
        assert_eq!(target_crashes_note(0, &h), "1 abnormal reboot");
    }

    #[test]
    fn set_names_shorten() {
        let sets: Vec<_> = (0..5)
            .map(|id| raptor_api_types::DsRef {
                id,
                name: "fw".into(),
                version: format!("1.{id}"),
                ds_type: "os".into(),
            })
            .collect();
        assert_eq!(set_names(&[]), "—");
        assert_eq!(set_names(&sets[..2]), "fw 1.0, fw 1.1");
        assert_eq!(set_names(&sets), "fw 1.0, fw 1.1, fw 1.2 +2");
    }

    #[test]
    fn signals_are_named_or_numbered() {
        assert_eq!(signal_name(Some(11)), "SIGSEGV");
        assert_eq!(signal_name(Some(64)), "signal 64");
        assert_eq!(signal_name(None), "—");
    }

    #[test]
    fn reboot_reasons_read_as_words() {
        assert_eq!(reboot_reason("hardware_watchdog"), "hardware watchdog");
        assert_eq!(
            reboot_reason("firmware_update_failed"),
            "firmware update failed"
        );
        assert_eq!(reboot_reason("unknown"), "unknown");
    }

    #[test]
    fn stacktrace_size_is_never_the_cores() {
        let report = |kind: &str, stacktrace: Option<i64>| {
            serde_json::from_value::<raptor_api_types::CrashReportRest>(serde_json::json!({
                "id": 1, "program": "app", "bootId": "b", "time": 0, "createdAt": 0,
                "attachmentType": kind, "attachmentSize": 5000, "attachmentSha256": "",
                "stacktraceSize": stacktrace
            }))
            .unwrap()
        };
        assert_eq!(stacktrace_size(&report("coredump", None)), None);
        assert_eq!(stacktrace_size(&report("coredump", Some(70))), Some(70));
        assert_eq!(stacktrace_size(&report("stacktrace", None)), Some(5000));
    }

    #[test]
    fn crash_frames_reads_module_and_offset() {
        let trace = r#"{"threads": [
            {"frames": [{"module": "idle", "offset": 1}]},
            {"crashed": true, "frames": [
                {"module": "/usr/lib/libfoo.so.1", "offset": "0x1234"},
                {"pc": "0x10"},
                {"module": "/usr/bin/a\npp (deleted)", "offset": 64}
            ]}
        ]}"#;
        let want = "#0 libfoo.so.1+0x1234\n#1 ??\n#2 a?pp+0x40";
        assert_eq!(crash_frames(trace).as_deref(), Some(want));
    }

    #[test]
    fn crash_frames_looks_up_pc() {
        // No thread is marked, so the first one counts; `end` is exclusive.
        let trace = r#"{
            "threads": [{"frames": [{"pc": "0x5581c0a04040"}, {"pc": 94015770918912}]}],
            "modules": [
                {"path": "/usr/bin/app", "base": "0x5581c0a00000", "end": "0x5581c0a10000"}
            ]
        }"#;
        assert_eq!(crash_frames(trace).as_deref(), Some("#0 app+0x4040\n#1 ??"));
    }

    #[test]
    fn crash_frames_rejects_other_shapes() {
        for trace in [
            "",
            "{\"threads\": [",
            "[]",
            r#"{"backtrace": ["main", "abort"]}"#,
            r#"{"threads": []}"#,
            r#"{"threads": [{"frames": []}]}"#,
            r#"{"threads": [{"frames": [{"pc": "0x10", "symbol": "main"}]}]}"#,
            r#"{"threads": {"frames": "<script>"}}"#,
        ] {
            assert_eq!(crash_frames(trace), None, "{trace}");
        }
    }

    #[test]
    fn crash_frames_caps_a_deep_stack() {
        let frames = vec![serde_json::json!({"module": "app", "offset": 1}); 103];
        let trace = serde_json::json!({"threads": [{"frames": frames}]}).to_string();
        let shown = crash_frames(&trace).unwrap();
        assert_eq!(shown.lines().count(), 101);
        assert!(shown.ends_with("#99 app+0x1\n… 3 more in the download"));
    }
}
