# Spec Delta

## MODIFIED Requirements

### Requirement: Crash ingest
`POST …/crashes` SHALL take multipart parts `manifest` (JSON), at least one of `coredump` (gzip) and `stacktrace` (a JSON object), and optionally `log` (at most 1 MiB, else `429`), each at most once and in any order. It SHALL store the parts through the artifact store, record a `crash_report` with the set the crash counts against, and answer `201` with the report's `id`.

#### Scenario: Gzipped core with a log
- **WHEN** a device whose installed set is 7 posts a manifest, a gzipped core and a log tail
- **THEN** the response is `201` and the report names set 7, the manifest fields and both blobs

#### Scenario: Core and stacktrace
- **WHEN** a device posts a manifest, a core and a stacktrace, in any order
- **THEN** the response is `201` and one report holds both blobs

### Requirement: Crash manifest
The manifest SHALL carry `boot_id`, `time` (epoch milliseconds) and `program`, and MAY carry `uptime_ms`, `signal`, `software_version`, `build_ids` and `report_id`. Unknown keys SHALL be ignored. A malformed report SHALL be `400` and leave no row and no blob.

#### Scenario: Malformed report
- **WHEN** the manifest is missing or invalid, the core is not gzip, or a part is sent twice
- **THEN** the response is `400` and no blob is left in the store

### Requirement: Crash ingest limits
A report beyond `max_crashes_per_hour` (10) for its target, or with a core or a stacktrace larger than `max_attachment_size` (32 MiB), SHALL be `429` with error code `hawkbit.server.error.quota.tooManyEntries` and store nothing. The core and the stacktrace SHALL be measured separately. The hourly limit's `429` SHALL carry `Retry-After` with the seconds until there is room; the other SHALL NOT, as the report will never fit. `0` SHALL disable either limit. Other targets SHALL be unaffected.

#### Scenario: Too many crashes
- **WHEN** a target with `max_crashes_per_hour` reports stored in the last hour, the oldest 50 minutes ago, posts another
- **THEN** the response is `429` with a `Retry-After` of about 600

#### Scenario: Attachment too large
- **WHEN** an attachment is one byte over `max_attachment_size`, whether or not the report's other attachment fits
- **THEN** the response is `429` without `Retry-After`, and no blob is left in the store

#### Scenario: Both at the limit
- **WHEN** a core and a stacktrace of exactly `max_attachment_size` each are posted together
- **THEN** the response is `201`

### Requirement: Downloading crash data
`GET …/crashes/{crashId}/attachment`, `…/stacktrace` and `…/log` SHALL return the stored bytes, for roles that may see target security tokens only. `attachment` SHALL be the core, or the stacktrace of a report without a core. A report without a stacktrace or a log SHALL be `404` there, and one belonging to another target everywhere. The crash listing SHALL include `stacktraceSize`, `stacktraceSha256` and a `stacktrace` link only for a report with both.

#### Scenario: Read-only user
- **WHEN** a `read_only` user requests a crash attachment, stacktrace or log
- **THEN** the response is `403`, while the crash list is `200`

#### Scenario: Report with both
- **WHEN** an admin downloads `attachment` and `stacktrace` of a report with both
- **THEN** the first is the core and the second the stacktrace

### Requirement: Diagnostics retention
Every `interval_secs` (3600) the server SHALL delete crash and reboot reports received more than `retention_days` (30) ago, then the oldest crash reports until their cores, stacktraces and logs total at most `max_total_bytes` (1 GiB). `0` SHALL disable either rule. A blob SHALL be deleted only when no artifact and no other report references it.

#### Scenario: Expired report
- **WHEN** a crash was received 31 days ago
- **THEN** the next sweep deletes its row and its blobs, both attachments included

#### Scenario: Over the byte cap
- **WHEN** stored reports exceed `max_total_bytes`
- **THEN** the sweep deletes the oldest ones until the rest fit

#### Scenario: Shared blob
- **WHEN** an expired report's blob is also an artifact's, or an artifact is deleted whose bytes a report still references
- **THEN** the blob is kept
