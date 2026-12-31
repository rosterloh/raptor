# Proposal: raptord sends heartbeats

## Why

raptor measures crash-free hours from heartbeats (#269), but only a shell script sends
them. It loses the hour in which the device is offline for too long or shuts down, and
knows no crashes (#272, part of #265).

## What Changes

- Every hour, and at a clean stop, `raptord` spools a heartbeat with uptime, crash
  count, software version and a fixed list of metrics.
- `[heartbeat] interval_secs` and `[heartbeat.disks]`. On by default.
- Heartbeats are the first to go when the spool is full, and at most 720 wait.

Out of scope: metrics from applications, per process or of the network.

## Impact

- `raptord` only. No new crate: `tokio` gets the `process` and `rustix` the `time`
  feature. It runs `systemctl`. The unit, the server and the wire formats are unchanged.
- Spec: `raptord`, after `raptord-spool-uploader` and `raptord-coredump`.
