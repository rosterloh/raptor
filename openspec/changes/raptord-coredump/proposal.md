# Proposal: raptord forwards crashes from systemd-coredump

## Why

The guide's script follows the journal from "now", so it misses crashes that happen
while it is not running, and it sends each crash only once, online or not. `raptord`
has the spool for this (#268) but collects nothing yet (#270, part of #265).

## What Changes

- `raptord` follows the journal for `systemd-coredump` entries from a saved
  position, across restarts and reboots.
- Each becomes a crash report with a manifest, the frames of every thread with the
  crashed one marked, and the core.
- `[coredump] attach_core = false` keeps cores on the device.
- At most 5 crashes an hour, counted across restarts.
- `software_version_file` for devices whose version is not in `/etc/os-release`.

Out of scope: devices without `systemd-coredump`, unwinding in `raptord`, build-ids
that systemd does not log, packages (#273).

## Impact

- `raptord` only. No new dependency; it runs `journalctl` and `coredumpctl`. The
  unit, the server and the wire formats are unchanged.
- Spec: `raptord`, after `raptord-spool-uploader`.
