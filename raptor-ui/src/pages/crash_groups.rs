use crate::components::*;
use crate::{Route, api, logic};
use dioxus::prelude::*;

const LIMIT: u64 = 25;

/// `ds` narrows the list to groups seen on that set; `0` is all of them.
#[component]
pub fn CrashGroups(query: String, ds: i64, sort: String, offset: u64) -> Element {
    let nav = use_navigator();
    let goto = move |query: String, ds: i64, sort: String, offset: u64| {
        nav.replace(Route::CrashGroups {
            query,
            ds,
            sort,
            offset,
        });
    };
    let api_sort = logic::api_sort(
        &sort,
        &[
            ("count", "count"),
            ("targets", "affectedTargets"),
            ("last", "lastSeen"),
        ],
    );
    let fiql = logic::fiql_and(&[
        logic::fiql_contains(&["title"], &query),
        (ds > 0).then(|| format!("distributionSetId=={ds}")),
    ]);
    let filtered = fiql.is_some();
    let mut groups = use_resource(use_reactive!(|fiql, api_sort, offset| async move {
        api::crash_groups(offset, LIMIT, fiql.as_deref(), api_sort.as_deref()).await
    }));
    use_polling(groups);
    let now = now_ms();
    let header = |label: &'static str, key: &'static str| {
        let (query, sort) = (query.clone(), sort.clone());
        let mark = logic::sort_mark(&sort, key);
        rsx! {
            th { class: TH,
                button {
                    onclick: move |_| goto(query.clone(), ds, logic::next_sort(&sort, key), 0),
                    "{label}{mark}"
                }
            }
        }
    };
    rsx! {
        document::Title { "Crash groups — raptor" }
        div { class: "mb-5",
            h1 { class: PAGE_TITLE, "Crash groups" }
            p { class: PAGE_CAPTION,
                match &*groups.read_unchecked() {
                    Some(Ok(page)) => rsx! { "{page.total} groups" },
                    _ => rsx! { "…" },
                }
            }
        }
        div { class: "mb-4 flex flex-wrap items-center gap-2",
            SearchBox {
                placeholder: "Search crashes…",
                initial: query.clone(),
                on_search: {
                    let sort = sort.clone();
                    move |q| goto(q, ds, sort.clone(), 0)
                },
            }
            if ds > 0 {
                Chip {
                    label: "set #{ds}",
                    pressed: true,
                    onclick: {
                        let (query, sort) = (query.clone(), sort.clone());
                        move |_| goto(query.clone(), 0, sort.clone(), 0)
                    },
                }
            }
        }
        match &*groups.read_unchecked() {
            Some(Ok(page)) if page.content.is_empty() => rsx! {
                div { class: "{PANEL} p-8 text-center",
                    p { class: "text-sm text-muted-foreground",
                        if filtered { "No crash groups match." } else { "No crashes reported." }
                    }
                }
            },
            Some(Ok(page)) => rsx! {
                div { class: "{PANEL} overflow-x-auto",
                    table { class: TABLE,
                        thead {
                            tr {
                                th { class: TH, "Crash" }
                                {header("Count", "count")}
                                {header("Targets", "targets")}
                                th { class: TH, "Sets" }
                                th { class: TH, "First seen" }
                                {header("Last seen", "last")}
                            }
                        }
                        tbody {
                            for g in page.content.clone() {
                                tr { key: "{g.id}",
                                    td { class: "{TD} font-mono text-xs",
                                        Link { to: Route::CrashGroupDetail { id: g.id }, class: LINK_CELL, "{g.title}" }
                                    }
                                    td { class: TD, "{g.count}" }
                                    td { class: TD, "{g.affected_targets}" }
                                    td { class: "{TD} font-mono text-xs",
                                        {logic::set_names(&g.distribution_sets)}
                                    }
                                    td { class: "{TD} font-mono text-xs", title: "{logic::format_ts(g.first_seen)}",
                                        {logic::relative_age(now, Some(g.first_seen))}
                                    }
                                    td { class: "{TD} font-mono text-xs", title: "{logic::format_ts(g.last_seen)}",
                                        {logic::relative_age(now, Some(g.last_seen))}
                                    }
                                }
                            }
                        }
                    }
                }
                Paginator {
                    offset,
                    limit: LIMIT,
                    total: page.total,
                    on_change: {
                        let (query, sort) = (query.clone(), sort.clone());
                        move |o| goto(query.clone(), ds, sort.clone(), o)
                    },
                }
            },
            Some(Err(e)) => rsx! { ErrorPane { message: e.to_string(), on_retry: move |_| groups.restart() } },
            None => rsx! { p { class: "text-muted-foreground", "Loading…" } },
        }
    }
}

#[component]
pub fn CrashGroupDetail(id: ReadSignal<i64>) -> Element {
    let mut group = use_resource(move || async move { api::crash_group(id()).await });
    rsx! {
        document::Title { "Crash group #{id} — raptor" }
        match &*group.read_unchecked() {
            Some(Ok(g)) => rsx! {
                // The signature is machine text; a page title would uppercase it.
                h1 { class: PAGE_TITLE, "Crash group #{g.id}" }
                p { class: "break-all font-mono text-sm text-foreground", "{g.title}" }
                p { class: PAGE_CAPTION,
                    "{g.count} crashes · {g.affected_targets} targets · first {logic::format_ts(g.first_seen)} · last {logic::format_ts(g.last_seen)}"
                }
                SectionRule { label: "Distribution sets" }
                if g.distribution_sets.is_empty() {
                    p { class: "text-sm text-muted-foreground", "None installed when it crashed, or since deleted." }
                } else {
                    ul { class: "space-y-1 text-sm",
                        for ds in g.distribution_sets.clone() {
                            li { key: "{ds.id}",
                                Link { to: Route::DsDetail { id: ds.id }, class: LINK_CELL, "{ds.name} {ds.version}" }
                            }
                        }
                    }
                }
                SectionRule { label: "Reports" }
                div { class: "{PANEL} p-4",
                    CrashTable { of: CrashesOf::Group(g.id) }
                }
            },
            Some(Err(e)) => rsx! { ErrorPane { message: e.to_string(), on_retry: move |_| group.restart() } },
            None => rsx! { p { class: "text-muted-foreground", "Loading…" } },
        }
    }
}
