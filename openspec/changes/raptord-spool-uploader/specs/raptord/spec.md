# Spec Delta

## ADDED Requirements

### Requirement: Agent configuration
`raptord` SHALL read a TOML file, `/etc/raptord/config.toml` by default, with the server URL, the tenant, the controller id, a `TargetToken` or a `GatewayToken`, and the spool and upload limits. The controller id and the token SHALL each be given directly or as the path of a file. An unknown key, or two values for one setting, SHALL stop it at start. An identity file that is missing or empty SHALL NOT: reports are kept and the upload is tried again.

#### Scenario: Provisioned later
- **WHEN** the token file appears after `raptord` has started
- **THEN** the next attempt uses it, without a restart

### Requirement: Crash-safe spool
A report SHALL be written under a temporary name, synced and then renamed, so the uploader sees whole reports only. Leftovers of an interrupted write SHALL be deleted at start.

#### Scenario: Kill between write and rename
- **WHEN** the process is killed after writing a report's files and before renaming it
- **THEN** after a restart that report is gone, its space is free and the others are intact

### Requirement: Spool limits
The spool SHALL be bounded by total bytes, report age and the filesystem's minimum available space. `0` SHALL turn a limit off. To make room it SHALL delete reports with a core first, oldest first, and then the other reports, oldest first. A new core SHALL NOT displace a report without one, and a core that is refused SHALL NOT have displaced any report for the total size.

#### Scenario: Full spool
- **WHEN** a small report is written to a spool full of cores
- **THEN** the oldest core's report is deleted and every small report is kept

#### Scenario: Core too large
- **WHEN** a core does not fit within the total size beside the small reports
- **THEN** writing it fails, every earlier report is kept, and the report can still be stored without it

### Requirement: Report age
A report over the age limit SHALL be deleted only after an upload of that report, started while it was over the limit, has failed; such reports SHALL be tried before others.

#### Scenario: Clock jump
- **WHEN** the clock jumps past the age limit of every report and the next upload fails
- **THEN** only the report that was tried is deleted

#### Scenario: Offline for longer than the age limit
- **WHEN** a device stays offline and several reports are over the age limit
- **THEN** each failed upload deletes one of them, until none is left

### Requirement: Part limits
A core SHALL be bounded by its compressed size, 32 MiB by default to match the server's `max_attachment_size`; `0` SHALL turn the limit off. A core over it SHALL be refused, leaving the rest of its report usable. Of a log only the last 1 MiB SHALL be kept.

#### Scenario: Core over the limit
- **WHEN** a collector writes a core that compresses to more than the limit
- **THEN** writing it fails, and the report can still be sent with a stacktrace

#### Scenario: Long log
- **WHEN** a collector writes a log of more than 1 MiB
- **THEN** the report has its last 1 MiB

### Requirement: Damaged spool entries
An entry in the spool that is not a readable report SHALL NOT stop other reports from being written or sent. It SHALL be logged once per start, count towards the size limit and be deleted before any report. An entry that disappears while it is read SHALL NOT count as damaged.

#### Scenario: Report without its body
- **WHEN** a report directory has no `report.json`
- **THEN** other reports are written and sent, and it is deleted when its space is needed

### Requirement: Upload retries
One uploader SHALL post reports to `/{tenant}/diag/v1/{controllerId}`, each with a `report_id` that never changes and with the same parts every time. The first upload after a start SHALL wait a random time. Network errors, `5xx`, `401` and `404` SHALL keep the report and be retried with exponential backoff, or after `Retry-After` where the response has one. The backoff SHALL reach at most an hour, or a day for a report with a core that keeps timing out. Only `201` SHALL count as delivered.

#### Scenario: Offline, then online
- **WHEN** reports are written while the server can't be reached, and it comes back
- **THEN** all of them are delivered and the spool is empty

#### Scenario: Lost response
- **WHEN** the server stores a report but its answer never arrives
- **THEN** the report is sent again and the server counts it once

#### Scenario: Hourly limit
- **WHEN** the server answers a crash with `429` and `Retry-After`
- **THEN** no crash is sent until then, and reboot reports still are

#### Scenario: Core too slow for the timeout
- **WHEN** uploads of a report with a core time out again and again
- **THEN** the report is kept, and tried once or twice a day in the end

### Requirement: Dropped reports
`raptord` SHALL delete a report answered with `400`, `413`, or `429` without `Retry-After`, and log why.

#### Scenario: Core over the server's limit
- **WHEN** the server answers `429` without `Retry-After`
- **THEN** the report is deleted, the reason is logged and the next report is sent

### Requirement: Independent reports
A report that keeps failing SHALL NOT stop others from being sent.

#### Scenario: One stuck report
- **WHEN** the server answers `500` to one report only
- **THEN** the others are delivered and that one stays in the spool

### Requirement: Agent status
`raptord status` SHALL print the spooled reports, the last upload and the last error, whether or not the daemon is running, and SHALL change nothing.

#### Scenario: Server refuses the token
- **WHEN** an operator runs `raptord status` after a `401`
- **THEN** it lists the waiting reports and shows the `401` as the last error

### Requirement: Running under systemd
The unit SHALL be `Type=notify`, sandboxed and memory limited, and SHALL start without waiting for the network. On SIGTERM `raptord` SHALL exit at once, also during an upload, and keep the report.

#### Scenario: Stop during an upload
- **WHEN** SIGTERM arrives while the server has not answered
- **THEN** `raptord` exits within a second or two and the report is still spooled
