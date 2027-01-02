//! A target's heartbeats: each metric's latest value with a small history
//! line, and the recent heartbeats themselves (#295).

use super::*;
use crate::{api, logic};
use dioxus::prelude::*;

/// Rows fetched for the history lines: enough to cover a few days at the
/// hourly beat raptord sends.
const HISTORY_ROWS: u64 = 100;
/// Rows per page of the table, as the crash and reboot tables use.
const LIMIT: u64 = 25;
/// The history line's box, in SVG units.
const SPARK_W: f64 = 120.0;
const SPARK_H: f64 = 24.0;

/// A target's heartbeats: one tile per metric seen — its latest value and a
/// small history line that breaks where the metric is missing — and the
/// recent heartbeats, newest first.
#[component]
pub fn HeartbeatPanel(cid: ReadSignal<String>) -> Element {
    let mut history =
        use_resource(move || async move { api::target_heartbeats(&cid(), 0, HISTORY_ROWS).await });
    use_polling(history);
    let now = now_ms();
    rsx! {
        match &*history.read_unchecked() {
            Some(Ok(page)) if page.content.is_empty() => rsx! {
                p { class: "text-sm text-muted-foreground", "No heartbeats." }
            },
            Some(Ok(page)) => {
                let beats = page.content.clone();
                // One tile per metric seen, in name order; the latest value
                // is the newest beat that carries it.
                let mut names: Vec<&str> = Vec::new();
                for b in &beats {
                    for n in b.metrics.keys() {
                        if !names.contains(&n.as_str()) {
                            names.push(n);
                        }
                    }
                }
                names.sort_unstable();
                rsx! {
                    div { class: "grid grid-cols-1 gap-px border border-border-soft bg-border-soft sm:grid-cols-2 lg:grid-cols-3",
                        for name in names {
                            MetricTile {
                                key: "{name}",
                                name: name.to_string(),
                                value: beats
                                    .iter()
                                    .find(|b| b.metrics.contains_key(name))
                                    .and_then(|b| b.metrics.get(name).copied()),
                                runs: logic::metric_history(&beats, name),
                            }
                        }
                    }
                    HeartbeatTable { cid, now }
                }
            }
            Some(Err(e)) => rsx! { ErrorPane { message: e.to_string(), on_retry: move |_| history.restart() } },
            None => rsx! { p { class: "text-sm text-muted-foreground", "Loading…" } },
        }
    }
}

/// One metric: its latest value and its history as a small line that breaks
/// where the metric is missing — a gap is missing data, never zero.
#[component]
fn MetricTile(name: String, value: Option<f64>, runs: Vec<Vec<(i64, f64)>>) -> Element {
    let points = logic::sparkline_points(&runs, SPARK_W, SPARK_H);
    rsx! {
        div { class: "bg-card p-4",
            p { class: "mono-label text-muted-foreground break-all", "{name}" }
            p { class: "mt-1.5 font-display text-xl font-bold tabular-nums text-foreground",
                {value.map_or_else(|| "—".to_string(), |v| logic::metric_value(&name, v))}
            }
            if !points.is_empty() {
                svg {
                    view_box: "0 0 120 24",
                    class: "mt-2 block h-6 w-full text-muted-foreground",
                    for run in &points {
                        if run.len() >= 2 {
                            polyline {
                                points: run
                                    .iter()
                                    .map(|(x, y)| format!("{x:.1},{y:.1}"))
                                    .collect::<Vec<_>>()
                                    .join(" "),
                                fill: "none",
                                stroke: "currentColor",
                                "stroke-width": "1.5",
                            }
                        } else if let Some((x, y)) = run.first() {
                            // A single beat: a dot, not a line.
                            circle {
                                cx: format!("{x:.1}"),
                                cy: format!("{y:.1}"),
                                r: "1.5",
                                fill: "currentColor",
                            }
                        }
                    }
                }
            }
        }
    }
}

/// The recent heartbeats, the last to arrive first, paginated as the crash
/// and reboot tables are.
#[component]
fn HeartbeatTable(cid: ReadSignal<String>, now: i64) -> Element {
    let mut offset = use_signal(|| 0u64);
    let mut page =
        use_resource(move || async move { api::target_heartbeats(&cid(), offset(), LIMIT).await });
    use_polling(page);
    rsx! {
        match &*page.read_unchecked() {
            Some(Ok(page)) => rsx! {
                div { class: "{PANEL} mt-4 overflow-x-auto",
                    table { class: TABLE,
                        thead {
                            tr {
                                th { class: TH, "Received" }
                                th { class: TH, "Device time" }
                                th { class: TH, "Uptime" }
                                th { class: TH, "Interval" }
                                th { class: TH, "Version" }
                                th { class: TH, "Crashes" }
                            }
                        }
                        tbody {
                            for b in page.content.clone() {
                                tr { key: "{b.id}",
                                    td {
                                        class: "{TD} font-mono text-xs",
                                        title: "{logic::format_ts(b.created_at)}",
                                        {logic::relative_age(now, Some(b.created_at))}
                                    }
                                    td { class: "{TD} font-mono text-xs whitespace-nowrap",
                                        {logic::format_ts(b.time)}
                                    }
                                    td { class: "{TD} font-mono text-xs",
                                        {b.uptime_ms.map_or_else(|| "—".to_string(), logic::format_duration)}
                                    }
                                    td { class: "{TD} font-mono text-xs",
                                        {logic::format_duration(b.duration_ms)}
                                    }
                                    td { class: "{TD} font-mono text-xs",
                                        {b.software_version.as_deref().unwrap_or("—")}
                                    }
                                    td { class: "{TD} font-mono text-xs", "{b.crashes}" }
                                }
                            }
                        }
                    }
                }
                // Retention can leave fewer pages than the one shown.
                if page.total > LIMIT || offset() > 0 {
                    Paginator {
                        offset: offset(),
                        limit: LIMIT,
                        total: page.total,
                        on_change: move |o| offset.set(o),
                    }
                }
            },
            Some(Err(e)) => rsx! { ErrorPane { message: e.to_string(), on_retry: move |_| page.restart() } },
            None => rsx! { p { class: "text-sm text-muted-foreground", "Loading…" } },
        }
    }
}
