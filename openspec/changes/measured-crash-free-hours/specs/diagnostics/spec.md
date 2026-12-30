# Spec Delta

## ADDED Requirements

### Requirement: Heartbeat ingest
`POST …/heartbeats` SHALL take JSON with `report_id` (a hyphenated UUID), `boot_id`, `time` (epoch milliseconds, the end of the interval), `duration_ms` (0 to 86400000) and `crashes`, and optionally `software_version`, `uptime_ms` and `metrics`, store it and answer `201` with its `id`. `metrics` SHALL be an object of at most 32 names of 1 to 64 characters to finite numbers. Unknown keys SHALL be ignored. Anything else SHALL be `400` and store nothing.

#### Scenario: Valid heartbeat
- **WHEN** a device posts an hour's heartbeat with `metrics` `{"memory_used_pct": 41.5}`
- **THEN** the response is `201` and the heartbeat is listed on the target with that metric

#### Scenario: Metric that is not a finite number
- **WHEN** a metric is a string, `null` or `1e999`
- **THEN** the response is `400` and nothing is stored

### Requirement: Repeated heartbeats
A heartbeat whose `report_id` the target already used for one SHALL be answered `201` with the first one's `id`, also at the hourly limit, and SHALL store and count nothing.

#### Scenario: Racing repeats
- **WHEN** a device sends one heartbeat several times at once
- **THEN** all responses have the same `id` and its interval counts once

### Requirement: Heartbeat limit
A heartbeat beyond `max_heartbeats_per_hour` (200) for its target SHALL be `429` with `Retry-After` and store nothing. `0` SHALL disable the limit.

#### Scenario: A week offline
- **WHEN** a device sends 168 hourly heartbeats at once
- **THEN** all are stored and counted

### Requirement: Heartbeat retention
The sweep SHALL delete heartbeats received more than `heartbeat_retention_days` (14) ago; `0` SHALL keep them. The hours they counted for SHALL stay. Deleting a target SHALL delete its heartbeats; deleting a set SHALL keep them and clear their set.

#### Scenario: Expired heartbeat
- **WHEN** a heartbeat was received 15 days ago
- **THEN** the next sweep deletes it and the set's hours do not change

### Requirement: Listing heartbeats
`GET /rest/v1/targets/{id}/heartbeats` SHALL list one target's heartbeats in hawkBit's paging envelope, newest first by default, with `sort` and FIQL `q`, also while `[diagnostics]` is off. An unknown target SHALL be `404`.

#### Scenario: Filter by crashes
- **WHEN** an operator lists heartbeats with `q=crashes=gt=0`
- **THEN** only that target's heartbeats with crashes are returned
