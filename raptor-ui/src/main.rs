//! Dioxus web app entry point: the `Route` enum (client-side routing) and
//! `main`/`App` bootstrap. Route components live in `pages`, HTTP calls in
//! `api`, and framework-independent logic in `logic`.

use dioxus::prelude::*;

mod api;
mod components;
mod logic;
mod pages;
#[cfg(test)]
mod theme_tests;

use pages::{
    Actions, CrashGroupDetail, CrashGroups, Dashboard, Distributions, DsDetail, Login,
    ModuleDetail, Modules, NotFound, RolloutDetail, Rollouts, Shell, Tags, TargetDetail,
    TargetFilters, Targets, Types, Users,
};

const TAILWIND: Asset = asset!("/assets/tailwind.css");
const FAVICON: Asset = asset!("/assets/favicon.ico");

// rustc 1.100 flags code the Routable derive (dioxus 0.7.10) expands to. The
// allow sits on a module because one on the enum doesn't reach the derive's output.
#[allow(unreachable_code)]
mod route {
    use super::*;

    #[rustfmt::skip]
    #[derive(Clone, Debug, PartialEq, Routable)]
    pub enum Route {
        #[route("/login")]
        Login {},
        #[layout(Shell)]
            #[route("/")]
            Dashboard {},
            #[route("/targets?:query&:state&:tag&:group&:sort&:offset")]
            Targets { query: String, state: String, tag: String, group: String, sort: String, offset: u64 },
            #[route("/targets/:cid")]
            TargetDetail { cid: String },
            #[route("/targetfilters?:query&:offset")]
            TargetFilters { query: String, offset: u64 },
            #[route("/tags?:kind&:query&:offset")]
            Tags { kind: String, query: String, offset: u64 },
            #[route("/types")]
            Types {},
            #[route("/distributions?:query&:tag&:offset")]
            Distributions { query: String, tag: String, offset: u64 },
            #[route("/distributions/:id")]
            DsDetail { id: i64 },
            #[route("/modules?:query&:offset")]
            Modules { query: String, offset: u64 },
            #[route("/modules/:id")]
            ModuleDetail { id: i64 },
            #[route("/rollouts?:query&:sort&:offset")]
            Rollouts { query: String, sort: String, offset: u64 },
            #[route("/rollouts/:id")]
            RolloutDetail { id: i64 },
            #[route("/actions?:filter&:sort&:offset")]
            Actions { filter: String, sort: String, offset: u64 },
            #[route("/crashgroups?:query&:ds&:sort&:offset")]
            CrashGroups { query: String, ds: i64, sort: String, offset: u64 },
            #[route("/crashgroups/:id")]
            CrashGroupDetail { id: i64 },
            #[route("/users")]
            Users {},
            #[route("/:..route")]
            NotFound { route: Vec<String> },
    }
}
pub use route::Route;

impl Route {
    // Every field falls back to `Default` via `FromQueryArgument`, so these
    // just spell out the bare-route form once instead of at every
    // nav-link/deep-link call site.
    pub fn targets() -> Self {
        Route::Targets {
            query: String::new(),
            state: String::new(),
            tag: String::new(),
            group: String::new(),
            sort: String::new(),
            offset: 0,
        }
    }
    pub fn target_filters() -> Self {
        Route::TargetFilters {
            query: String::new(),
            offset: 0,
        }
    }
    pub fn tags() -> Self {
        Route::Tags {
            kind: String::new(),
            query: String::new(),
            offset: 0,
        }
    }
    pub fn distributions() -> Self {
        Route::Distributions {
            query: String::new(),
            tag: String::new(),
            offset: 0,
        }
    }
    pub fn modules() -> Self {
        Route::Modules {
            query: String::new(),
            offset: 0,
        }
    }
    pub fn rollouts() -> Self {
        Route::Rollouts {
            query: String::new(),
            sort: String::new(),
            offset: 0,
        }
    }
    pub fn crash_groups() -> Self {
        Self::crash_groups_on(0)
    }
    /// The groups seen on one distribution set; `0` for all.
    pub fn crash_groups_on(ds: i64) -> Self {
        Route::CrashGroups {
            query: String::new(),
            ds,
            sort: String::new(),
            offset: 0,
        }
    }
    pub fn actions() -> Self {
        Route::Actions {
            filter: String::new(),
            sort: String::new(),
            offset: 0,
        }
    }
}

fn main() {
    console_error_panic_hook::set_once();
    dioxus::launch(App);
}

#[component]
fn App() -> Element {
    rsx! {
        document::Stylesheet { href: TAILWIND }
        document::Link { rel: "icon", href: FAVICON }
        Router::<Route> {}
    }
}
