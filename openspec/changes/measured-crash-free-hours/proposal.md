# Proposal: ingest heartbeats and measure crash-free hours

## Why

Crash-free hours are estimated from when devices contact raptor (#192). Short
outages count as uptime, long installs don't count at all, and a crash sent late
spoils the wrong hour. A device knows its own uptime (#269, part of #265).

## What Changes

- `POST /{tenant}/diag/v1/{controllerId}/heartbeats`: an interval the device was
  up, its crash count and a flat map of metrics, with an hourly limit and a
  retention period of its own under `[diagnostics]`.
- A target that sends heartbeats gets its uptime from them and not from its
  contacts, and goes back to the estimate after a few missed intervals.
- Set health adds `measuredHours` and `estimatedHours`.
- `GET /rest/v1/targets/{id}/heartbeats`, paged, with `q` and `sort`.

Out of scope: the agent that sends them (#272), the console (#295), fleet-wide
metric charts and alerts.

## Impact

- `migration` (table `heartbeat`, two columns on `target_uptime`, one on
  `ds_health`, indexes on `crash_report` and `reboot_report`), `raptor` (`api::diag`, `api::mgmt::diagnostics`,
  `domain::heartbeat`, `domain::health`, `domain::diagnostics`),
  `raptor-api-types`, docs.
- Additive and behind `[diagnostics] enabled`. No change to hawkBit wire formats;
  no new dependency.
- Specs: `diagnostics`, `set-health`. Archive after `device-diagnostics`,
  `crash-groups-health` and `repeatable-diagnostics-reports`.
