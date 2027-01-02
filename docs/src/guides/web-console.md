# Web Console

raptor ships an optional web console — a [Dioxus](https://dioxuslabs.com/) WASM
single-page app — embedded directly in the binary.

## Enabling it

The console is behind the `embed-ui` Cargo feature. The Debian package and the
release binaries are built with it on; if you build from source, include the
feature (see [Installation](../getting-started/installation.md)):

```console
$ dx build --release --package raptor-ui
$ cargo build --release --features embed-ui
```

Without the feature the server runs identically but does not serve the UI routes.

## Developing the console

For UI work, `dx build` + `cargo build --features embed-ui` is too slow to
iterate with — every visual tweak pays a full wasm rebuild. Instead, run the
two halves of the app separately and let `dx serve` handle the frontend:

```console
$ cargo run -- serve --config raptor.toml     # the API, on :8088
$ dx serve --package raptor-ui                # the console, on its own port
```

`dx serve` hosts the console on its own port (`:8080` by default) rather than
`:8088`, but `raptor-ui/Dioxus.toml` already proxies `/rest/*` to
`http://localhost:8088/rest` (`[[web.proxy]]`), so the browser only ever talks
to the `dx serve` origin — the login flow's `SameSite=Strict` session cookie
and every other same-origin API call work unmodified, no extra config needed.
Browse to `http://localhost:<dx-port>/ui` and log in as usual. `dx serve`
already gives you rsx hot-reload (markup/style edits apply without a rebuild);
a `.rs` logic change triggers an incremental rebuild, faster than a `dx build`
but still a rebuild.

Dioxus 0.7 also ships `--hotpatch` (`dx serve --hotpatch --package raptor-ui`),
which is meant to patch Rust logic changes into the running app without any
rebuild via the Subsecond engine. As of the pinned `dioxus-cli` 0.7.10, this
did not work for this crate in testing: the initial build succeeds and serves,
but the browser fails to boot the app with
`TypeError: WebAssembly.instantiate(): Import #0 "__wbindgen_placeholder__": module is not an object or function`
— reproduced on repeated clean runs. Plain `dx serve` (no `--hotpatch`) has no
such issue. Until this is resolved upstream, use plain `dx serve` for the fast
loop and fall back to a full `dx build` for a release check. If `dx serve`
itself gets confused (stale rebuild, weird state), press `r` in its terminal
UI to force a full rebuild.

Colours, type, components and copy rules for the console (and `raptorctl tui`)
are in [`DESIGN.md`](https://github.com/rosterloh/raptor/blob/main/DESIGN.md)
at the repository root; read it before adding a page or a component.

## Accessing it

Browse to `/ui`:

```
http://localhost:8088/ui
```

Log in with the `[mgmt]` admin or any enabled
[user](authentication.md#users-and-roles). The console authenticates via
`POST /rest/v1/login` and holds a session cookie, so you don't re-enter
credentials on every request. With
[OIDC](authentication.md#single-sign-on-oidc) configured, the login page also
offers **Sign in with SSO**. For a `read_only` user it hides every control
that would change something; the server refuses such requests anyway.

## What it covers

The console surfaces the core read/observe workflow and common actions:

- a dashboard (fleet counters, the actions feed, active rollouts, and the
  server's configuration),
- targets and target detail,
- [target filters and auto-assignment](target-filters.md),
- [tags](tags.md) — create and edit target and distribution-set tags, tag an
  entity from its detail page, and filter the target and distribution lists by
  tag,
- distribution sets and detail,
- software modules and detail; both detail pages show the signing-key hash of
  an [MCUboot image](modules-artifacts.md#mcuboot-images-signing-key-and-version),
- rollouts and rollout detail,
- the actions feed,
- [crash groups](diagnostics.md#crash-groups), a target's crashes, reboots and
  heartbeats, and the [crash-free hours](diagnostics.md#crash-free-hours) of a
  distribution set or a target on its detail page; see [Diagnostics](#diagnostics),
- users (admins only).

### Live updates

The console subscribes to [`GET /rest/v1/events`](../reference/management-api.md#live-events-raptor-extension)
so changes appear without waiting for a poll: target status, action history,
rollout counters (which move with `action` events, not `rollout` ones) and the
list pages refresh as they happen. The target page also
shows per-artifact download bars while a device is fetching, and the device's
reported step ("step cnt / of") when it sends `result.progress`.

While the stream is connected, polling slows to 30 s (never faster than a page's
own interval) as a safety net. The Targets list is the exception: it keeps
polling every 5 s, because device polls and newly registered devices publish no
events and its poll ages would otherwise go stale. If the stream is unavailable or drops — older
server, a proxy that buffers responses, an expired session — the console falls
back to the 5 s polling described below and is never worse than without it.
Download and step progress are live only: they are held in memory, not stored,
and are gone after a server restart.

### Dashboard

The counter tiles — targets, in sync, pending, error, running actions — come
from `GET /rest/v1/system/statistics`, so the server counts the whole fleet and
the numbers stay correct however large it grows. The active-rollout and
recent-action lists below them are feeds rather than counts and read the
ordinary list endpoints. Everything refreshes on the console's 5s polling.

The **System configuration** card at the foot of the dashboard shows the tenant
configuration devices see (`GET /rest/v1/system/configs`): the polling interval,
whether the confirmation flow is on, and which authentication modes are enabled.
It is read-only — raptor takes its configuration from `raptor.toml`, and the API
answers writes to these keys with `403`. See
[Configuration](../reference/configuration.md) to change any of them.

### Targets

The list shows each target's group alongside its tags, state and installed set.
A `≠ reports <version>` badge beside the state marks a device that reports
another version than its installed set (see
[Checking the running version](reporting-success.md#checking-the-running-version)).
Clicking a group filters the list to it — the only way to discover which groups
are in use, as there is no endpoint that enumerates them. The group box beside
the search box takes a pattern as well as an exact path, so `plant-a/*` selects
a whole site; it compiles to a `group==` term that ANDs with the search, state
and tag filters, and the compiled query is shown under them.

Target detail shows the group and lets you edit it in place. A group can be
moved but not cleared: `PUT /rest/v1/targets/{id}` reads an omitted `group` as
"leave unchanged", so there is no way to express "unset" — see the
[Targets guide](targets.md).

### Diagnostics

The **Health** row at the top of a target's page shows its crash-free hours and
crashes on the **installed** set, its uptime, and its last reboot with the
reason. The uptime tile counts from the newest [heartbeat](diagnostics.md#send-heartbeats):
`up …` while the device beats, `last seen up …` once it has gone quiet, and
`was up …` while that heartbeat is from before the last reported reboot, with
the heartbeat's age under each. A `0` after an update means no crash on the new
set; the crash tile also says how long ago the device last crashed on any set.
That part is missing once `retention_days` has deleted the report. `—` means
nothing is counted or reported yet. The row is left out while raptor knows
nothing about the device's health. As on a set's page, the hours are
[marked as estimated](diagnostics.md#crash-free-hours) only while some of them
are estimated; the note under the tile says how many are measured.

The **Diagnostics** tab of a target lists its crashes, its reboots and its
heartbeats, and the page of a crash group its crashes. Under **Heartbeats**,
each metric the device sent has a tile with its latest value and a small
history line that breaks where the metric is missing or no heartbeat covers the
time; below, the recent heartbeats, newest first, with the device's time, its
uptime, the interval, the version and the crash count. All of this refreshes with the console's polling, as
reports publish no live event.

A crash shows its signal and the device's uptime at the crash. The `+` in front
of a report opens the rest: the device's own time, boot ID, attachment sizes and
build IDs.

For admins it also shows the first 100 frames of the crashed thread, as
`module+offset`, and the log. They are fetched only when the report is opened. A
stacktrace over 1 MiB, or without
[frames raptor understands](../reference/ddi-api.md#stacktrace-frames), can only
be downloaded, as can core dumps. A `read_only` user sees neither these
nor the downloads.

Reboots are listed in the order raptor received them, the latest first, with the
reason, the time on the device's clock and the boot ID. That clock may say 1970
after a power loss. An `abnormal` badge marks a reboot for a
[fault](diagnostics.md#estimated), such as a watchdog or a kernel panic. Both
roles see all of it.

### Rollouts

The rollouts list shows each rollout's status and a progress bar of its targets;
the detail page adds the deploy groups, each with its own bar and a legend of
targets per status (finished / running / error / cancelled / scheduled / not
started), refreshed by the same 5s polling as the rest of the console.

Lifecycle buttons — **Start**, **Pause**, **Resume**, **Delete** — appear for the
transitions the rollout's current status allows, so an operator can drive a
rollout end to end without touching the API. Creating a rollout is still
API-only; see the [Rollouts guide](rollouts.md).

When `rollout_approval_enabled` is on, a rollout held in *waiting for approval*
offers **Approve** and **Deny** instead. Both prompt for an optional remark —
the audit note stored with the decision — and the detail page then shows who
decided and what they wrote. Deny is terminal: a denied rollout can never be
started, only replaced by a fresh one.

> **Note:** The console tracks the API and lags it slightly. A page for the
> confirmation flow is planned (tracked as an issue on GitHub). Anything not yet
> in the UI is always available through the
> [Management API](../reference/management-api.md).
