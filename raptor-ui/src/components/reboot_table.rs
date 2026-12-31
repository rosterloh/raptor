use super::*;
use crate::{api, logic};
use dioxus::prelude::*;

const LIMIT: u64 = 25;

/// A target's reboot reports, the last to arrive first.
#[component]
pub fn RebootTable(cid: ReadSignal<String>) -> Element {
    let mut offset = use_signal(|| 0u64);
    let mut reboots =
        use_resource(move || async move { api::target_reboots(&cid(), offset(), LIMIT).await });
    use_polling(reboots);
    let now = now_ms();
    rsx! {
        match &*reboots.read_unchecked() {
            Some(Ok(page)) if page.total == 0 => rsx! {
                p { class: "text-sm text-muted-foreground", "No reboot reports." }
            },
            Some(Ok(page)) => rsx! {
                div { class: "overflow-x-auto",
                    table { class: TABLE,
                        thead {
                            tr {
                                th { class: TH, "Received" }
                                th { class: TH, "Reason" }
                                th { class: TH, "Device time" }
                                th { class: TH, "Boot ID" }
                            }
                        }
                        tbody {
                            for r in page.content.clone() {
                                tr { key: "{r.id}",
                                    td {
                                        class: "{TD} font-mono text-xs",
                                        title: "{logic::format_ts(r.created_at)}",
                                        {logic::relative_age(now, Some(r.created_at))}
                                    }
                                    td { class: TD,
                                        div { class: "flex flex-wrap items-center gap-2",
                                            {logic::reboot_reason(&r.reason)}
                                            if r.abnormal {
                                                StatusBadge { status: "abnormal" }
                                            }
                                        }
                                    }
                                    td { class: "{TD} font-mono text-xs whitespace-nowrap", {logic::format_ts(r.time)} }
                                    td { class: "{TD} font-mono text-xs whitespace-nowrap", "{r.boot_id}" }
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
            Some(Err(e)) => rsx! { ErrorPane { message: e.to_string(), on_retry: move |_| reboots.restart() } },
            None => rsx! { p { class: "text-sm text-muted-foreground", "Loading…" } },
        }
    }
}
