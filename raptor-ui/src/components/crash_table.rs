use super::*;
use crate::{Route, api, logic};
use dioxus::prelude::*;

const LIMIT: u64 = 25;

/// Whose reports a [`CrashTable`] lists; the other side gets a column.
#[derive(Clone, PartialEq)]
pub enum CrashesOf {
    Target(String),
    Group(i64),
}

/// Crash reports, newest first, with their downloads for admins.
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
                                th { class: TH, "Reported version" }
                                th { class: TH, "Set" }
                                if is_admin {
                                    th { class: TH, "Download" }
                                }
                            }
                        }
                        tbody {
                            for c in page.content.clone() {
                                tr { key: "{c.id}",
                                    td { class: "{TD} font-mono text-xs", title: "{logic::format_ts(c.created_at)}",
                                        {logic::relative_age(now, Some(c.created_at))}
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
                            }
                        }
                    }
                }
                if page.total > LIMIT {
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
