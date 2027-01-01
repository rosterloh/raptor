# Proposal: a target's health at the top of its page

## Why

To learn whether a device is healthy you open a tab and count rows. Crash-free
hours are shown per set only, though raptor keeps them per target and set (#294,
part of #188).

## What Changes

- `GET /rest/v1/targets/{cid}/health`: the set's health figures for one target on
  its installed set, plus its latest reboot report and the time of its latest
  crash on any set. `affectedTargets` is left out: it says nothing about one target.
- The target page gets a Health row under Delivery state: crash-free hours,
  crashes and last reboot. It is left out when there is nothing to show.

Not included: uptime, metrics and telling measured from estimated hours in the
console (#295).

## Impact

- `raptor-api-types`, `raptor` (`domain::health`, `api::mgmt::diagnostics`),
  `raptor-ui`, the console and diagnostics guides, the Management API reference
  and changelog fragments.
- Specs: `set-health`, `web-console`. No migration or config change. Archive after
  `crash-groups-health` and `measured-crash-free-hours`.
