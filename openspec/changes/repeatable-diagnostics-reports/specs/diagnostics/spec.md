# Spec Delta

## ADDED Requirements

### Requirement: Repeatable reports
A crash manifest and a reboot body MAY carry a `report_id`, a hyphenated UUID in any case; anything else SHALL be `400`. If the target already has a report of that kind with that id, the response SHALL be `201` with the first report's `id`, and nothing SHALL be stored, grouped or counted. Reports without a `report_id` SHALL never be repeats.

#### Scenario: Lost answer
- **WHEN** a device posts the same crash or reboot twice with one `report_id`
- **THEN** both responses are `201` with the same `id`, and one report is stored and counted

#### Scenario: Racing uploads
- **WHEN** several uploads of one crash run at once
- **THEN** they all get the same `id`, the stored report's blobs exist, and no other blob is left

#### Scenario: Other target
- **WHEN** another target uses the same `report_id`
- **THEN** its report is stored

### Requirement: Repeats and the hourly limit
A repeat SHALL NOT count towards the hourly limit. At the limit, a repeat whose first part is the manifest SHALL still get the first report's `id`.

#### Scenario: Repeat at the limit
- **WHEN** a target at its hourly limit sends one of its reports again, manifest first
- **THEN** the response is `201` with the first report's `id`

### Requirement: Reused ids are logged
When a repeat's content differs from the first report, the server SHALL log a warning with the `report_id`, the first report's `id` and the controller id.

#### Scenario: Client reuses an id
- **WHEN** a device sends a different crash under an id it already used
- **THEN** the response is the first report's `id` and a warning is logged

### Requirement: Reports count against the running set
A report whose `software_version` equals, ignoring surrounding whitespace, the `version` of the target's installed set or of its open action's set SHALL count against that set, preferring the installed one. Any other report SHALL count against the installed set.

#### Scenario: Crash before reporting success
- **WHEN** version 1.0 is installed, 2.0 is assigned and open, and the device reports a crash with `software_version` 2.0
- **THEN** the crash is filed under the 2.0 set

#### Scenario: Unknown version
- **WHEN** the reported version matches neither set, or none is reported
- **THEN** the crash is filed under the installed set

## MODIFIED Requirements

### Requirement: Crash ingest
`POST …/crashes` SHALL take multipart parts `manifest` (JSON), exactly one of `coredump` (gzip) or `stacktrace` (a JSON object), and optionally `log` (at most 1 MiB, else `429`). It SHALL store the parts through the artifact store, record a `crash_report` with the set the crash counts against, and answer `201` with the report's `id`.

#### Scenario: Gzipped core with a log
- **WHEN** a device whose installed set is 7 posts a manifest, a gzipped core and a log tail
- **THEN** the response is `201` and the report names set 7, the manifest fields and both blobs

### Requirement: Crash manifest
The manifest SHALL carry `boot_id`, `time` (epoch milliseconds) and `program`, and MAY carry `uptime_ms`, `signal`, `software_version`, `build_ids` and `report_id`. Unknown keys SHALL be ignored. A malformed report SHALL be `400` and leave no row and no blob.

#### Scenario: Malformed report
- **WHEN** the manifest is missing or invalid, the core is not gzip, or both attachment types are sent
- **THEN** the response is `400` and no blob is left in the store

### Requirement: Crash ingest limits
A report beyond `max_crashes_per_hour` (10) for its target, or with an attachment larger than `max_attachment_size` (32 MiB), SHALL be `429` with error code `hawkbit.server.error.quota.tooManyEntries` and store nothing. The hourly limit's `429` SHALL carry `Retry-After` with the seconds until there is room; the other SHALL NOT, as the report will never fit. `0` SHALL disable either limit. Other targets SHALL be unaffected.

#### Scenario: Too many crashes
- **WHEN** a target with `max_crashes_per_hour` reports stored in the last hour, the oldest 50 minutes ago, posts another
- **THEN** the response is `429` with a `Retry-After` of about 600

#### Scenario: Attachment too large
- **WHEN** an attachment is one byte over `max_attachment_size`
- **THEN** the response is `429` without `Retry-After`, and no blob is left in the store

### Requirement: Reboot ingest
`POST …/reboots` SHALL take JSON `{reason, boot_id, time}` with optional `software_version` and `report_id`, store a `reboot_report` and answer `201` with its `id`. `reason` SHALL be one of raptor's reason names; any other is `400`. Reboots SHALL NOT be rate limited. The reboot listing SHALL include `softwareVersion` when it was sent.

#### Scenario: Watchdog reboot
- **WHEN** a device posts `{"reason": "hardware_watchdog", "boot_id": "b1", "time": 1}`
- **THEN** the response is `201` and the reboot is listed on the target

#### Scenario: Unknown reason
- **WHEN** `reason` is not a known name
- **THEN** the response is `400`
