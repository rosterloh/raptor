# Spec Delta

## ADDED Requirements

### Requirement: Reboot reports
`raptord` SHALL spool one reboot report per boot, with the boot id, the time and the software version that was running before the restart. A restart of `raptord` in the same boot, and a kill or a power cut at any time, SHALL NOT lead to a second one. The first boot with `raptord` SHALL NOT be reported. `[reboot] enabled = false` SHALL turn this off.

#### Scenario: Service restart
- **WHEN** `raptord` is restarted in a boot it has reported
- **THEN** no report is spooled

#### Scenario: First boot
- **WHEN** `raptord` starts for the first time on a device with an old panic record
- **THEN** no report is spooled, and the record does not count later

#### Scenario: Panic in a new release
- **WHEN** release 2 panics and the device comes back with release 1
- **THEN** the report has version 2

### Requirement: Reboot reason sources
The reason SHALL be the first that matches: `kernel_panic` for a new panic record in pstore or where `systemd-pstore` moves it; the reason in the reason file; `hardware_watchdog` if a watchdog's `bootstatus` says that it caused the reset; after a clean shutdown `firmware_update` if the software version changed, else `software_reset`; else `unknown`. A source that can't be read, or a reason raptor does not know, SHALL be logged and count as no match.

#### Scenario: Several sources
- **WHEN** there are a new panic record, a reason file and a clean shutdown
- **THEN** the reason is `kernel_panic`, and the next boot uses none of them again

### Requirement: Evidence is used once
A panic record SHALL count once, also after it was moved or was gone for some boots, and another record with the same name SHALL count again. The reason file SHALL count for one start. Neither SHALL be deleted or marked as used before the report is safely spooled, and `raptord` SHALL NOT delete panic records. `raptord` SHALL remember the 1024 panic records it saw last, and all that are there now.

#### Scenario: Full spool
- **WHEN** the report can't be spooled and `raptord` is started again with room
- **THEN** the same panic record and reason file are used

#### Scenario: Reused name
- **WHEN** a device panics twice and both records are named `dmesg-ramoops-0`
- **THEN** both restarts are reported as `kernel_panic`

#### Scenario: Fallback to a slot with an old record
- **WHEN** a panic was reported on slot A, the device updates to slot B, whose archive is empty, and falls back to A
- **THEN** the old record on A does not count again

### Requirement: Clean shutdown
`raptord` SHALL remember a clean shutdown only if systemd says that the system is shutting down when `raptord` is stopped.

#### Scenario: Only the service is stopped
- **WHEN** `raptord` is stopped, and the power is cut later
- **THEN** the reason is `unknown`

#### Scenario: Soft reboot
- **WHEN** a soft reboot is followed by a power cut
- **THEN** the reason is `unknown`

### Requirement: Reason command
`raptord reboot-reason <name>` SHALL write the reason file so that it survives a power cut once the command returns, and SHALL refuse a name raptor does not know.

#### Scenario: Application shuts down
- **WHEN** an application runs `raptord reboot-reason over_temperature` and powers the device off
- **THEN** the next boot is reported as `over_temperature`

### Requirement: Failed updates are not guessed
`raptord` SHALL NOT report `firmware_update_failed` unless the reason file says so, and the documentation SHALL say that a fallback can look like `firmware_update` or `software_reset`.

#### Scenario: Fallback with the recipe
- **WHEN** an update was installed and the old slot boots again
- **THEN** the recipe's unit leaves the reason, and `firmware_update_failed` is reported

## MODIFIED Requirements

### Requirement: Heartbeats
`raptord` SHALL spool a heartbeat every `[heartbeat] interval_secs`, 3600 by default, and one when it is stopped; `0` SHALL turn them off. Each SHALL have the boot id, the time, the time since boot, the software version as for a crash, and the time since the last heartbeat of the same boot, or since boot, up to 24 hours. Both times SHALL come from a clock that includes suspends and that setting the time does not change. Nothing SHALL be written to disk between heartbeats.

#### Scenario: Clock jump
- **WHEN** the wall clock is set a day back or 50 years ahead between two hourly heartbeats
- **THEN** the later one still covers one hour

#### Scenario: Suspend
- **WHEN** a device is suspended for 8 hours
- **THEN** the first heartbeat after it covers them

#### Scenario: Restart
- **WHEN** `raptord` is stopped or killed, and started again in the same boot
- **THEN** the next heartbeat starts where the last one ended

#### Scenario: Shutdown while offline
- **WHEN** the device shuts down and neither the server nor `systemctl` answers
- **THEN** a last heartbeat is spooled within a second or two, and `raptord` exits right after it with `[reboot] enabled = false`, or else within the unit's stop timeout

### Requirement: Running under systemd
The unit SHALL be `Type=notify`, sandboxed and memory limited, and SHALL start without waiting for the network. On SIGTERM `raptord` SHALL exit at once, also during an upload, and keep the report. With reboot reports on, it SHALL first wait up to 5 seconds for systemd to say whether the system is shutting down.

#### Scenario: Stop during an upload
- **WHEN** SIGTERM arrives while the server has not answered
- **THEN** `raptord` exits within a second or two, if systemd answers, and the report is still spooled
