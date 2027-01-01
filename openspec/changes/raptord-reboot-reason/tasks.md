# Tasks

## 1. Agent

- [x] 1.1 Settle how systemd, SWUpdate and RAUC expose a shutdown and a fallback
- [x] 1.2 The sources and their order
- [x] 1.3 One report per boot, also after a kill or a power cut
- [x] 1.4 Mark a clean shutdown
- [x] 1.5 `raptord reboot-reason`

## 2. Tests

- [x] 2.1 Each source, their order, the first boot, a service restart, a soft reboot
- [x] 2.2 Reused, moved and foreign pstore records; unknown, unreadable and undeletable reason files
- [x] 2.3 A full spool and an interrupted report use nothing up or twice
- [x] 2.4 Against an in-process raptor: a panic counts against the version that went down
- [x] 2.5 In a VM under the unit: clean reboot, `sysrq` panic, watchdog, power cut, soft reboot, the fallback recipe

## 3. Docs and changelog

- [x] 3.1 `docs/src/reference/raptord.md`, the diagnostics guide, `changelog.d/`
