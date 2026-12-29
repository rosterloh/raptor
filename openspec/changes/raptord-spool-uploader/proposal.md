# Proposal: raptord, a device agent that spools and uploads reports

## Why

Devices send crashes to raptor with shell scripts, which lose a report when the
device is offline, killed or refused (#265). The collectors planned in #270 to
#272 need one place that keeps their reports safe on disk and gets them to the
server. This change (#268) is that base; it collects nothing by itself.

## What Changes

- New workspace crate `raptord`: a daemon for Linux with systemd, and
  `raptord status`.
- A TOML config with the server, the device's identity and the limits. The
  controller id and token can come from files, as fleet images are identical.
- A disk spool with a small write interface for the collectors, bounded by
  bytes, age and free space.
- An uploader that retries with the `report_id` of #266.
- A sandboxed `Type=notify` systemd unit.

Out of scope: the collectors (#270, #271, #272), and the `.deb`, the Yocto recipe
and the device guide (#273).

## Impact

- New crate `raptord`; new dependency `flate2`, and `rustix` (already in the lock
  file) for free disk space. Docs and changelog.
- No server change and no change to any wire format.
- Spec: new capability `raptord`.
