# Tasks

## 1. Agent

- [x] 1.1 Metrics from `/proc`, `/sys`, `statvfs` and `systemctl`
- [x] 1.2 Intervals across restarts, reboots, suspends and clock changes
- [x] 1.3 Crash count from the coredump collector
- [x] 1.4 The last heartbeat at shutdown
- [x] 1.5 Heartbeats give way to other reports in the spool

## 2. Tests

- [x] 2.1 Fixture files for each source, and missing sources
- [x] 2.2 Injected clocks: jumps both ways, suspend, restart, new boot
- [x] 2.3 Against an in-process raptor: crash-free hours match the uptime; a `404` holds back heartbeats only
- [x] 2.4 The binary: SIGTERM while neither the server nor `systemctl` answers
- [x] 2.5 In a VM under the unit: restart, kill, suspend, reboot

## 3. Docs and changelog

- [x] 3.1 `docs/src/reference/raptord.md`, the diagnostics guide, `changelog.d/`
