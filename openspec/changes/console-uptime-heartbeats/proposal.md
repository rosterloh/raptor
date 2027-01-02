# Proposal: a target's uptime and heartbeat metrics in the console

## Why

A target's page says how much crash-free time it has, but not whether the
device is up now, nor what the device has been reporting about itself. The
hours are called estimated even when heartbeats measured every one of them
(#295; builds on #294's Health row and the heartbeats raptord sends).

## What Changes

- The target's Health row gets an uptime tile: the time since boot from the
  newest heartbeat, running while the device beats and `last seen up …` once
  it has gone quiet, with the heartbeat's age under it.
- The Diagnostics tab gets a Heartbeats section: a tile per metric with its
  latest value and a small history line that breaks where the metric is
  missing, and a table of the recent heartbeats.
- Crash-free hours say how much is measured and how much estimated; the `~`
  and the `(estimated)` label go when every hour is measured. On the target's
  page and the set's.

## Impact

- `raptor-ui` only: the API already serves what the tiles need.
- Console guide, diagnostics guide and changelog fragments.
- Specs: `web-console`. No migration, config or API change. Archive after
  `console-target-health`: this change modifies the Health row it adds.