# Spec Delta

## ADDED Requirements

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
- **THEN** a last heartbeat is spooled, and `raptord` exits within a second or two

### Requirement: Heartbeat crash count
A heartbeat SHALL have the number of crashes that `systemd-coredump` logged in this boot since the last heartbeat, whether they were forwarded or not. A restart SHALL NOT make a crash count twice.

#### Scenario: Crash loop
- **WHEN** a program crashes 12 times and 5 are forwarded
- **THEN** the next heartbeat has 12 crashes

### Requirement: Heartbeat metrics
A heartbeat SHALL have `cpu_used_pct`, the average over the interval; `memory_used_pct` and `temperature_max_c`, the highest seen in it; `disk_used_pct_<name>` for each mount point in `[heartbeat.disks]`; and `failed_units`, except in the one at the stop. A source that is missing, fails or takes too long SHALL leave out its metric only.

#### Scenario: Disk not mounted
- **WHEN** nothing is mounted at a configured path
- **THEN** the heartbeat has the other metrics

### Requirement: Room for heartbeats
Heartbeats SHALL be deleted before any other report to make room, and a new one SHALL displace only other heartbeats. At most 720 SHALL wait. The time of a heartbeat that could not be written SHALL be in the next one.

#### Scenario: Server without heartbeats
- **WHEN** the server answers `404` to heartbeats for months
- **THEN** crashes and reboots are delivered, and at most 720 heartbeats wait

#### Scenario: Spool full of crashes
- **WHEN** a heartbeat is due and the spool is full of other reports
- **THEN** none of them is deleted

## MODIFIED Requirements

### Requirement: Spool limits
The spool SHALL be bounded by total bytes, report age and the filesystem's minimum available space. `0` SHALL turn a limit off. To make room it SHALL delete heartbeats first, then reports with a core, and then the other reports, each oldest first. A new core SHALL NOT displace a report without one other than a heartbeat, and a core that is refused SHALL NOT have displaced any report for the total size.

#### Scenario: Full spool
- **WHEN** a small report is written to a spool full of cores
- **THEN** the oldest core's report is deleted and every small report is kept

#### Scenario: Core too large
- **WHEN** a core does not fit within the total size beside the small reports
- **THEN** writing it fails, every earlier report is kept, and the report can still be stored without it
