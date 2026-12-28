//! Crash grouping (#192): a signature for each crash report, and the
//! `crash_group` rows that count reports sharing one.
//!
//! The signature is the program, the signal and the top frames of the crashed
//! thread as module + offset. A report without usable frames, such as a core
//! dump on its own, falls back to program + signal.

use crate::entity::{crash_group, crash_group_target, crash_report};
use crate::error::AppError;
use crate::state::AppState;
use futures::TryStreamExt;
use sea_orm::sea_query::{Expr, ExprTrait, Func, OnConflict, Query};
use sea_orm::{
    ActiveValue::Set, ColumnTrait, ConnectionTrait, EntityTrait, QueryFilter, QueryOrder,
    QuerySelect, TransactionTrait,
};
use serde_json::Value;
use sha2::{Digest, Sha256};

/// Enough to reach past the libc and panic frames an abort starts with.
const FRAMES: usize = 10;
/// Largest stacktrace parsed for frames.
const TRACE_MAX: i64 = 1024 * 1024;
const NAME_MAX: usize = 128;
/// Reports loaded at a time by [`group_pending`].
const BATCH: u64 = 200;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Signature {
    /// Hex sha256 identifying the group.
    pub hash: String,
    pub title: String,
    pub program: String,
}

/// `trace` is the report's stacktrace; anything not in raptor's documented
/// shape counts as having no frames.
pub fn signature(program: &str, signal: Option<i32>, trace: Option<&Value>) -> Signature {
    let program = file_name(program);
    let frames = trace.map(frames).unwrap_or_default();
    let what = signal.map_or_else(|| "crash".to_string(), signal_name);
    let title = match frames.first() {
        Some(top) => format!("{program}: {what} in {top}"),
        None => format!("{program}: {what}"),
    };
    let signal = signal.map(|s| s.to_string()).unwrap_or_default();
    let text = [&program, &signal]
        .into_iter()
        .chain(&frames)
        .map(String::as_str)
        .collect::<Vec<_>>()
        .join("\n");
    Signature {
        hash: hex::encode(Sha256::digest(text)),
        title,
        program,
    }
}

/// The crashed thread's top frames, or the first thread's if none is marked.
/// Empty when no frame lies in a known module.
fn frames(trace: &Value) -> Vec<String> {
    let threads = trace["threads"].as_array().map_or(&[][..], Vec::as_slice);
    let thread = threads
        .iter()
        .find(|t| t["crashed"] == true)
        .or_else(|| threads.first());
    let Some(list) = thread.and_then(|t| t["frames"].as_array()) else {
        return Vec::new();
    };
    let located: Vec<_> = list
        .iter()
        .take(FRAMES)
        .map(|f| locate(f, &trace["modules"]))
        .collect();
    if located.iter().all(Option::is_none) {
        return Vec::new();
    }
    located
        .into_iter()
        .map(|l| match l {
            Some((module, offset)) => format!("{}+{offset:#x}", file_name(module)),
            None => "??".into(),
        })
        .collect()
}

/// A frame's module and its offset there: given, or worked out from `pc` so
/// the load address drops out.
fn locate<'a>(frame: &'a Value, modules: &'a Value) -> Option<(&'a str, u64)> {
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

/// A JSON integer or a `"0x..."` string, which survives tools that keep
/// numbers as doubles.
fn address(v: &Value) -> Option<u64> {
    v.as_u64()
        .or_else(|| u64::from_str_radix(v.as_str()?.strip_prefix("0x")?, 16).ok())
}

/// The last path component, so `/lib` and `/usr/lib` or two A/B slots agree.
/// Control characters go because Postgres can't store a NUL.
fn file_name(path: &str) -> String {
    let path = path.strip_suffix(" (deleted)").unwrap_or(path);
    let name = path.rsplit('/').find(|p| !p.is_empty()).unwrap_or(path);
    name.chars()
        .take(NAME_MAX)
        .map(|c| if c.is_control() { '?' } else { c })
        .collect()
}

/// Linux numbering, as `core_pattern` reports it on x86 and ARM.
fn signal_name(n: i32) -> String {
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

/// The report's stacktrace, `None` if it has none or it is too large or not JSON.
async fn stacktrace(st: &AppState, r: &crash_report::Model) -> Result<Option<Value>, AppError> {
    let Some((sha256, size)) = super::diagnostics::stacktrace_blob(r) else {
        return Ok(None);
    };
    if size > TRACE_MAX {
        return Ok(None);
    }
    let bytes = st
        .store
        .open(sha256, None)
        .await?
        .try_fold(Vec::new(), |mut all, chunk| async move {
            all.extend_from_slice(&chunk);
            Ok(all)
        })
        .await?;
    Ok(serde_json::from_slice(&bytes).ok())
}

/// Files a report under its group, creating the group if needed. A report
/// that already has one is left alone.
pub async fn group_report(st: &AppState, r: &crash_report::Model) -> Result<(), AppError> {
    use crash_group::Column as G;
    use crash_group_target::Column as T;

    let trace = stacktrace(st, r).await?;
    let sig = signature(&r.program, r.signal, trace.as_ref());
    let seen = r.created_at;

    let txn = st.db.begin().await?;
    // The no-op update locks an existing group, so concurrent reports can't
    // both compute its totals from half the rows.
    crash_group::Entity::insert(crash_group::ActiveModel {
        signature: Set(sig.hash.clone()),
        title: Set(sig.title),
        program: Set(sig.program),
        signal: Set(r.signal),
        count: Set(0),
        affected_targets: Set(0),
        first_seen: Set(seen),
        last_seen: Set(seen),
        ..Default::default()
    })
    .on_conflict(
        OnConflict::columns([G::Tenant, G::Signature])
            .update_column(G::Title)
            .to_owned(),
    )
    .exec_without_returning(&txn)
    .await?;
    let group = crash_group::Entity::find()
        .filter(G::Signature.eq(&sig.hash))
        .one(&txn)
        .await?
        .ok_or(AppError::NotFound("crash group"))?;
    let claimed = crash_report::Entity::update_many()
        .col_expr(crash_report::Column::GroupId, Expr::value(group.id))
        .filter(crash_report::Column::Id.eq(r.id))
        .filter(crash_report::Column::GroupId.is_null())
        .exec(&txn)
        .await?;
    if claimed.rows_affected == 0 {
        // Grouped or deleted meanwhile; dropping the transaction undoes the rest.
        return Ok(());
    }
    // Safe to read first, as the group is locked. An upsert would need a
    // two-argument MIN/MAX, which SQLite and Postgres spell differently.
    let ds_id = r.ds_id.unwrap_or(0);
    let row = crash_group_target::Entity::find()
        .filter(T::GroupId.eq(group.id))
        .filter(T::TargetId.eq(r.target_id))
        .filter(T::DsId.eq(ds_id))
        .one(&txn)
        .await?;
    match row {
        Some(row) => {
            crash_group_target::Entity::update_many()
                .col_expr(T::Count, Expr::value(row.count + 1))
                .col_expr(T::FirstSeen, Expr::value(Ord::min(row.first_seen, seen)))
                .col_expr(T::LastSeen, Expr::value(Ord::max(row.last_seen, seen)))
                .filter(T::Id.eq(row.id))
                .exec(&txn)
                .await?;
        }
        None => {
            crash_group_target::Entity::insert(crash_group_target::ActiveModel {
                group_id: Set(group.id),
                target_id: Set(r.target_id),
                ds_id: Set(ds_id),
                count: Set(1),
                first_seen: Set(seen),
                last_seen: Set(seen),
                ..Default::default()
            })
            .exec_without_returning(&txn)
            .await?;
        }
    }
    refresh(&txn, group.id).await?;
    txn.commit().await?;
    Ok(())
}

/// Recomputes a group's totals, or deletes it once nothing is left to count.
async fn refresh<C: ConnectionTrait>(conn: &C, group_id: i64) -> Result<(), AppError> {
    use crash_group::Column as G;
    use crash_group_target::Column as T;
    type Totals = (Option<i64>, i64, Option<i64>, Option<i64>);
    let totals: Option<Totals> = crash_group_target::Entity::find()
        .select_only()
        // Postgres sums bigints to a numeric.
        .expr(T::Count.into_expr().sum().cast_as("BIGINT"))
        .expr(Func::count_distinct(T::TargetId.into_expr()))
        .expr(T::FirstSeen.into_expr().min())
        .expr(T::LastSeen.into_expr().max())
        .filter(T::GroupId.eq(group_id))
        .into_tuple()
        .one(conn)
        .await?;
    let Some((Some(count), targets, Some(first), Some(last))) = totals else {
        crash_group::Entity::delete_by_id(group_id)
            .exec(conn)
            .await?;
        return Ok(());
    };
    crash_group::Entity::update_many()
        .col_expr(G::Count, Expr::value(count))
        .col_expr(G::AffectedTargets, Expr::value(targets))
        .col_expr(G::FirstSeen, Expr::value(first))
        .col_expr(G::LastSeen, Expr::value(last))
        .filter(G::Id.eq(group_id))
        .exec(conn)
        .await?;
    Ok(())
}

/// Groups every report that has no group: those from before grouping existed,
/// and any whose grouping failed. Returns how many it filed.
pub async fn group_pending(st: &AppState) -> Result<u64, AppError> {
    let (mut after, mut grouped) = (0, 0);
    loop {
        let rows = crash_report::Entity::find()
            .filter(crash_report::Column::GroupId.is_null())
            .filter(crash_report::Column::Id.gt(after))
            .order_by_asc(crash_report::Column::Id)
            .limit(BATCH)
            .all(&st.db)
            .await?;
        let Some(last) = rows.last() else {
            return Ok(grouped);
        };
        after = last.id;
        for r in &rows {
            // One unreadable attachment must not hold up the rest.
            match group_report(st, r).await {
                Ok(()) => grouped += 1,
                Err(e) => tracing::warn!(error = ?e, crash_id = r.id, "crash not grouped"),
            }
        }
    }
}

/// Deletes groups last seen before `cutoff`, returning how many.
pub async fn expire(st: &AppState, cutoff: i64) -> Result<u64, AppError> {
    use crash_group::Column as G;
    let old = || {
        Query::select()
            .column(G::Id)
            .from(crash_group::Entity)
            .and_where(G::LastSeen.lt(cutoff))
            .to_owned()
    };
    let txn = st.db.begin().await?;
    // Locks them first, so a report arriving now waits and then starts a new
    // group instead of joining one that is half deleted.
    let locked = crash_group::Entity::update_many()
        .col_expr(G::LastSeen, G::LastSeen.into_expr())
        .filter(G::LastSeen.lt(cutoff))
        .exec(&txn)
        .await?;
    if locked.rows_affected == 0 {
        return Ok(0);
    }
    crash_group_target::Entity::delete_many()
        .filter(crash_group_target::Column::GroupId.in_subquery(old()))
        .exec(&txn)
        .await?;
    crash_report::Entity::update_many()
        .col_expr(crash_report::Column::GroupId, Expr::value(None::<i64>))
        .filter(crash_report::Column::GroupId.in_subquery(old()))
        .exec(&txn)
        .await?;
    let gone = crash_group::Entity::delete_many()
        .filter(G::LastSeen.lt(cutoff))
        .exec(&txn)
        .await?;
    txn.commit().await?;
    Ok(gone.rows_affected)
}

/// Takes a target that is being deleted out of every group's totals.
pub(crate) async fn delete_for_target<C: ConnectionTrait>(
    conn: &C,
    target_id: i64,
) -> Result<(), AppError> {
    use crash_group::Column as G;
    use crash_group_target::Column as T;
    let ids: Vec<i64> = crash_group_target::Entity::find()
        .select_only()
        .column(T::GroupId)
        .distinct()
        .filter(T::TargetId.eq(target_id))
        .order_by_asc(T::GroupId)
        .into_tuple()
        .all(conn)
        .await?;
    for id in ids {
        // Locks the group, as in `group_report`.
        crash_group::Entity::update_many()
            .col_expr(G::Title, G::Title.into_expr())
            .filter(G::Id.eq(id))
            .exec(conn)
            .await?;
        crash_group_target::Entity::delete_many()
            .filter(T::GroupId.eq(id))
            .filter(T::TargetId.eq(target_id))
            .exec(conn)
            .await?;
        refresh(conn, id).await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// A crash of `/usr/bin/app` at these offsets into its two modules, both
    /// loaded `slide` bytes higher than usual.
    fn trace(slide: u64, offsets: &[(usize, u64)]) -> Value {
        let base = [0x5500_0000_0000 + slide, 0x7f00_0000_0000 + slide];
        let frames: Vec<Value> = offsets
            .iter()
            .map(|&(m, o)| json!({"pc": format!("{:#x}", base[m] + o)}))
            .collect();
        json!({
            "modules": [
                {"path": "/usr/bin/app", "base": base[0], "end": base[0] + 0x10000},
                {"path": "/usr/lib/libc.so.6", "base": base[1], "end": base[1] + 0x20000}
            ],
            "threads": [
                {"frames": [{"pc": base[1] + 0x99}]},
                {"crashed": true, "frames": frames}
            ]
        })
    }

    fn sig(t: &Value) -> Signature {
        signature("/usr/bin/app", Some(11), Some(t))
    }

    const STACK: [(usize, u64); 3] = [(1, 0x1234), (0, 0x40), (0, 0x80)];

    #[test]
    fn load_address_does_not_matter() {
        let a = sig(&trace(0, &STACK));
        assert_eq!(a, sig(&trace(0x7000, &STACK)));
        assert_eq!(a.title, "app: SIGSEGV in libc.so.6+0x1234");
        // The same frames, already resolved by the device.
        let resolved = json!({"threads": [{"frames": [
            {"module": "/lib/libc.so.6", "offset": 0x1234},
            {"module": "/mnt/slot-b/usr/bin/app (deleted)", "offset": "0x40"},
            {"module": "app", "offset": 128}
        ]}]});
        assert_eq!(a, sig(&resolved));
    }

    #[test]
    fn every_part_of_the_signature_counts() {
        let base = trace(0, &STACK);
        let a = sig(&base);
        for other in [
            sig(&trace(0, &[(1, 0x1235), (0, 0x40), (0, 0x80)])),
            sig(&trace(0, &[(0, 0x1234), (0, 0x40), (0, 0x80)])),
            sig(&trace(0, &[(1, 0x1234), (0, 0x40), (0, 0x88)])),
            signature("/usr/bin/app", Some(6), Some(&base)),
            signature("/usr/bin/other", Some(11), Some(&base)),
        ] {
            assert_ne!(a.hash, other.hash, "{}", other.title);
        }
    }

    #[test]
    fn only_the_top_frames_count() {
        let deep = |last| {
            let mut s = vec![(0, 0x40); FRAMES];
            s.push((0, last));
            sig(&trace(0, &s))
        };
        assert_eq!(deep(1), deep(2));
    }

    #[test]
    fn a_frame_outside_every_module_has_no_address() {
        let jit = |pc: u64| json!({"threads": [{"frames": [{"pc": pc}, {"module": "app", "offset": 1}]}]});
        assert_eq!(sig(&jit(0xdead)), sig(&jit(0xbeef)));
        assert_eq!(sig(&jit(1)).title, "app: SIGSEGV in ??");
    }

    #[test]
    fn falls_back_to_program_and_signal() {
        let plain = signature("/usr/bin/app", Some(11), None);
        assert_eq!(plain.title, "app: SIGSEGV");
        for unusable in [
            json!({}),
            json!([]),
            json!({"threads": 3}),
            json!({"threads": [{"frames": []}]}),
            json!({"threads": [{"frames": [{"pc": 5}, {"offset": 1}, 7]}]}),
            json!({"threads": [{"frames": [{"pc": -5}]}], "modules": [{"path": "a"}]}),
        ] {
            assert_eq!(plain, sig(&unusable), "{unusable}");
        }
        assert_eq!(signature("app", None, None).title, "app: crash");
        assert_eq!(signature("app", Some(42), None).title, "app: signal 42");
    }

    #[test]
    fn names_are_safe_to_store() {
        assert_eq!(file_name("/a/b\u{0}c"), "b?c");
        assert_eq!(file_name("/a/dir/"), "dir");
        assert_eq!(file_name("/"), "/");
        assert_eq!(file_name(&"é".repeat(500)).chars().count(), NAME_MAX);
    }
}
