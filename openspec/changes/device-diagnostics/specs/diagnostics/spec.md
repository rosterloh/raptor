# Spec Delta

## ADDED Requirements

### Requirement: Diagnostics are opt-in
`[diagnostics] enabled` SHALL default to `false`. While it is off the device diagnostics routes SHALL NOT exist and the retention sweep SHALL NOT run; the Management API listings SHALL still serve what is stored. An unknown key in the section SHALL stop startup.

#### Scenario: Off by default
- **WHEN** a device posts a crash or a reboot and `[diagnostics]` is absent
- **THEN** the response is `404` and nothing is stored

### Requirement: Diagnostics reuse DDI authentication
`/{tenant}/diag/v1/{controllerId}/…` SHALL authenticate exactly as DDI does: tenant segment, target token, gateway token, certificate headers or anonymous mode. A report for a `controllerId` with no target SHALL be refused and SHALL NOT register one.

#### Scenario: Wrong token
- **WHEN** a device posts with another target's token
- **THEN** the response is `401` and nothing is stored

#### Scenario: Unknown target
- **WHEN** a report with a valid gateway token names an unknown `controllerId`
- **THEN** the response is `404` and no target is created

### Requirement: Crash ingest
`POST …/crashes` SHALL take multipart parts `manifest` (JSON), exactly one of `coredump` (gzip) or `stacktrace` (a JSON object), and optionally `log` (at most 1 MiB, else `429`). It SHALL store the parts through the artifact store, record a `crash_report` with the target's installed set, and answer `201` with the report's `id`.

#### Scenario: Gzipped core with a log
- **WHEN** a device whose installed set is 7 posts a manifest, a gzipped core and a log tail
- **THEN** the response is `201` and the report names set 7, the manifest fields and both blobs

### Requirement: Crash manifest
The manifest SHALL carry `boot_id`, `time` (epoch milliseconds) and `program`, and MAY carry `uptime_ms`, `signal`, `software_version` and `build_ids`. Unknown keys SHALL be ignored. A malformed report SHALL be `400` and leave no row and no blob.

#### Scenario: Malformed report
- **WHEN** the manifest is missing or invalid, the core is not gzip, or both attachment types are sent
- **THEN** the response is `400` and no blob is left in the store

### Requirement: Crash ingest limits
A report beyond `max_crashes_per_hour` (10) for its target, or with an attachment larger than `max_attachment_size` (32 MiB), SHALL be `429` with error code `hawkbit.server.error.quota.tooManyEntries` and store nothing. `0` SHALL disable either limit. Other targets SHALL be unaffected.

#### Scenario: Too many crashes
- **WHEN** a target with `max_crashes_per_hour` reports stored in the last hour posts another
- **THEN** the response is `429`

#### Scenario: Attachment too large
- **WHEN** an attachment is one byte over `max_attachment_size`
- **THEN** the response is `429` and no blob is left in the store

### Requirement: Reboot ingest
`POST …/reboots` SHALL take JSON `{reason, boot_id, time}`, store a `reboot_report` and answer `201` with its `id`. `reason` SHALL be one of raptor's reason names; any other is `400`. Reboots SHALL NOT be rate limited.

#### Scenario: Watchdog reboot
- **WHEN** a device posts `{"reason": "hardware_watchdog", "boot_id": "b1", "time": 1}`
- **THEN** the response is `201` and the reboot is listed on the target

#### Scenario: Unknown reason
- **WHEN** `reason` is not a known name
- **THEN** the response is `400`

### Requirement: Listing reports
`GET /rest/v1/targets/{id}/crashes` and `GET /rest/v1/targets/{id}/reboots` SHALL list one target's reports in hawkBit's paging envelope, newest first by default, with `sort` and FIQL `q`. An unknown target SHALL be `404`.

#### Scenario: Filter by program
- **WHEN** an operator lists crashes with `q=program==/usr/bin/app*`
- **THEN** only that target's crashes of matching programs are returned

### Requirement: Downloading crash data
`GET …/crashes/{crashId}/attachment` and `…/log` SHALL return the stored bytes, for roles that may see target security tokens only. A report without a log, or belonging to another target, SHALL be `404`.

#### Scenario: Read-only user
- **WHEN** a `read_only` user requests a crash attachment or log
- **THEN** the response is `403`, while the crash list is `200`

### Requirement: Diagnostics retention
Every `interval_secs` (3600) the server SHALL delete crash and reboot reports received more than `retention_days` (30) ago, then the oldest crash reports until their attachments and logs total at most `max_total_bytes` (1 GiB). `0` SHALL disable either rule. A blob SHALL be deleted only when no artifact and no other report references it.

#### Scenario: Expired report
- **WHEN** a crash was received 31 days ago
- **THEN** the next sweep deletes its row and its blobs

#### Scenario: Over the byte cap
- **WHEN** stored reports exceed `max_total_bytes`
- **THEN** the sweep deletes the oldest ones until the rest fit

#### Scenario: Shared blob
- **WHEN** an expired report's blob is also an artifact's, or an artifact is deleted whose bytes a report still references
- **THEN** the blob is kept

### Requirement: Reports follow their target and set
Deleting a target SHALL delete its reports and their unreferenced blobs. Deleting a distribution set SHALL clear it from crash reports and keep them.

#### Scenario: Target deleted
- **WHEN** a target with crash and reboot reports is deleted
- **THEN** the delete succeeds and neither rows nor blobs remain
