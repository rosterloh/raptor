use super::*;
use crate::{Route, api, logic};
use dioxus::prelude::*;
use raptor_api_types::CrashReportRest;

const LIMIT: u64 = 25;
/// Text from a device: boxed, wrapped and scrolled.
const DEVICE_TEXT: &str = "max-h-80 overflow-auto border border-border-soft p-3 font-mono text-xs whitespace-pre-wrap break-all text-fg-dim";

/// Whose reports a [`CrashTable`] lists; the other side gets a column.
#[derive(Clone, PartialEq)]
pub enum CrashesOf {
    Target(String),
    Group(i64),
}

/// Crash reports, newest first. A row opens for its details; admins also get
/// the stacktrace, the log and the downloads.
#[component]
pub fn CrashTable(of: CrashesOf) -> Element {
    let is_admin = use_is_admin();
    let mut offset = use_signal(|| 0u64);
    let on_target = matches!(of, CrashesOf::Target(_));
    let mut crashes = use_resource(use_reactive!(|of| async move {
        match of {
            CrashesOf::Target(cid) => api::target_crashes(&cid, offset(), LIMIT).await,
            CrashesOf::Group(id) => api::group_crashes(id, offset(), LIMIT).await,
        }
    }));
    use_polling(crashes);
    let now = now_ms();
    rsx! {
        match &*crashes.read_unchecked() {
            Some(Ok(page)) if page.total == 0 => rsx! {
                p { class: "text-sm text-muted-foreground",
                    if on_target { "No crash reports." } else { "Every report has expired; the totals remain." }
                }
            },
            Some(Ok(page)) => rsx! {
                div { class: "overflow-x-auto",
                    table { class: TABLE,
                        thead {
                            tr {
                                th { class: TH, "Received" }
                                th { class: TH, if on_target { "Crash" } else { "Target" } }
                                th { class: TH, "Signal" }
                                th { class: TH, "Uptime" }
                                th { class: TH, "Reported version" }
                                th { class: TH, "Set" }
                                if is_admin {
                                    th { class: TH, "Download" }
                                }
                            }
                        }
                        tbody {
                            for c in page.content.clone() {
                                CrashRow { key: "{c.id}", crash: c, on_target, now }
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
            Some(Err(e)) => rsx! { ErrorPane { message: e.to_string(), on_retry: move |_| crashes.restart() } },
            None => rsx! { p { class: "text-sm text-muted-foreground", "Loading…" } },
        }
    }
}

#[component]
fn CrashRow(crash: CrashReportRest, on_target: bool, now: i64) -> Element {
    let is_admin = use_is_admin();
    let mut open = use_signal(|| false);
    let c = crash;
    let age = logic::relative_age(now, Some(c.created_at));
    rsx! {
        tr {
            td { class: "{TD} font-mono text-xs", title: "{logic::format_ts(c.created_at)}",
                button {
                    r#type: "button",
                    class: "flex items-center gap-2 rounded hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring focus-visible:outline-none",
                    aria_expanded: open(),
                    aria_label: "{age} ago, details of crash {c.id}",
                    onclick: move |_| open.toggle(),
                    span { class: "inline-block w-3 text-muted-foreground",
                        if open() { "−" } else { "+" }
                    }
                    "{age}"
                }
            }
            td { class: "{TD} font-mono text-xs",
                if on_target {
                    if let Some(id) = c.crash_group_id {
                        Link { to: Route::CrashGroupDetail { id }, class: LINK_CELL, "{c.program}" }
                    } else {
                        "{c.program}"
                    }
                } else if let Some(cid) = c.controller_id.clone() {
                    Link { to: Route::TargetDetail { cid: cid.clone() }, class: LINK_CELL, "{cid}" }
                }
            }
            td { class: "{TD} font-mono text-xs", {logic::signal_name(c.signal)} }
            td { class: "{TD} font-mono text-xs",
                // How long after boot, so the boot is the start to measure from.
                {c.uptime_ms.map_or_else(|| "—".into(), |up| logic::relative_age(up, Some(0)))}
            }
            td { class: "{TD} font-mono text-xs",
                {c.software_version.clone().unwrap_or_else(|| "—".into())}
            }
            td { class: "{TD} font-mono text-xs",
                if let Some(id) = c.distribution_set_id {
                    Link { to: Route::DsDetail { id }, class: LINK_CELL, "#{id}" }
                } else {
                    "—"
                }
            }
            if is_admin {
                td { class: "{TD} space-x-3",
                    if let Some(cid) = c.controller_id.clone() {
                        a {
                            class: "text-primary hover:underline",
                            href: api::crash_download_url(&cid, c.id, "attachment"),
                            "{c.attachment_type}"
                        }
                        if c.stacktrace_size.is_some() {
                            a {
                                class: "text-primary hover:underline",
                                href: api::crash_download_url(&cid, c.id, "stacktrace"),
                                "stacktrace"
                            }
                        }
                        if c.log_size.is_some() {
                            a {
                                class: "text-primary hover:underline",
                                href: api::crash_download_url(&cid, c.id, "log"),
                                "log"
                            }
                        }
                    }
                }
            }
        }
        if open() {
            tr {
                td { class: TD, colspan: if is_admin { 7 } else { 6 },
                    CrashDetails { crash: c.clone(), is_admin }
                }
            }
        }
    }
}

#[component]
fn CrashDetails(crash: CrashReportRest, is_admin: bool) -> Element {
    let c = crash;
    let sizes = [
        (c.attachment_type.as_str(), Some(c.attachment_size)),
        ("stacktrace", c.stacktrace_size),
        ("log", c.log_size),
    ]
    .into_iter()
    .filter_map(|(what, size)| Some(format!("{what} {} B", size?)))
    .collect::<Vec<_>>()
    .join(" · ");
    rsx! {
        dl { class: "grid grid-cols-[9rem_1fr] gap-x-4 gap-y-2 text-sm",
            dt { class: "text-muted-foreground", "Device time" }
            dd { class: "font-mono text-xs", {logic::format_ts(c.time)} }
            dt { class: "text-muted-foreground", "Boot ID" }
            dd { class: "font-mono text-xs break-all", "{c.boot_id}" }
            dt { class: "text-muted-foreground", "Size" }
            dd { class: "font-mono text-xs", "{sizes}" }
            dt { class: "text-muted-foreground", "Build IDs" }
            dd { class: "font-mono text-xs",
                if c.build_ids.is_empty() {
                    "—"
                } else {
                    pre { class: DEVICE_TEXT, {c.build_ids.join("\n")} }
                }
            }
            if is_admin && let Some(cid) = c.controller_id.clone() {
                if let Some(size) = logic::stacktrace_size(&c) {
                    dt { class: "text-muted-foreground", "Crashed thread" }
                    dd {
                        if size > logic::STACKTRACE_MAX {
                            p { class: "text-muted-foreground", "Too large to show. Download the stacktrace instead." }
                        } else {
                            CrashText { cid: cid.clone(), crash: c.id, what: "stacktrace" }
                        }
                    }
                }
                if c.log_size.is_some() {
                    dt { class: "text-muted-foreground", "Log" }
                    dd {
                        CrashText { cid, crash: c.id, what: "log" }
                    }
                }
            }
        }
    }
}

/// A crash's `stacktrace`, as frames, or `log`, fetched when mounted. Both come
/// from the device, so they are only ever text nodes.
#[component]
fn CrashText(cid: String, crash: i64, what: &'static str) -> Element {
    let mut text = use_resource(use_reactive!(|cid, crash, what| async move {
        let text = api::crash_text(&cid, crash, what).await?;
        Ok::<_, api::ApiError>(match what {
            "stacktrace" => logic::crash_frames(&text),
            _ => Some(text),
        })
    }));
    rsx! {
        match &*text.read_unchecked() {
            Some(Ok(Some(text))) if text.is_empty() => rsx! { p { class: "text-muted-foreground", "Empty." } },
            Some(Ok(Some(text))) => rsx! { pre { class: DEVICE_TEXT, "{text}" } },
            Some(Ok(None)) => rsx! {
                p { class: "text-muted-foreground", "No frames raptor can read. Download the stacktrace instead." }
            },
            Some(Err(e)) => rsx! { ErrorPane { message: e.to_string(), on_retry: move |_| text.restart() } },
            None => rsx! { p { class: "text-muted-foreground", "Loading…" } },
        }
    }
}
