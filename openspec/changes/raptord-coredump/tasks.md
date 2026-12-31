# Tasks

## 1. Agent

- [x] 1.1 Settle `COREDUMP_TID` and the Yocto output from systemd's source and the recipes
- [x] 1.2 Parse a journal entry: manifest, frames, crashed thread
- [x] 1.3 Follow the journal from a saved position, across reboots
- [x] 1.4 Attach the core; `attach_core`, size limit, ELF check
- [x] 1.5 Hourly limit that survives restarts
- [x] 1.6 Skip an entry that is too large to read
- [x] 1.7 Keep dropped crashes dropped after a restart

## 2. Tests

- [x] 2.1 Parser tests on entries from real crashes: several threads, stripped, truncated, missing
- [x] 2.2 Collector tests: limit, restart, earlier boots, no core, no backtrace
- [x] 2.3 In VMs with systemd 257 and 262, under the unit: two groups, a crash while stopped, a reboot, a forged entry
- [x] 2.4 Follow a fake `journalctl`: first start, restart, new boot, failure, entries too large

## 3. Docs and changelog

- [x] 3.1 `docs/src/reference/raptord.md`, the diagnostics guide, `changelog.d/`
