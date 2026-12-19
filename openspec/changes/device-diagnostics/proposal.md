# Proposal: ingest and store crash and reboot reports

## Why

raptor knows which release every device runs but not whether that release
crashes. Operators find out from a separate tool, or not at all. This is phase
1 of device diagnostics (#191, part of #188): the ingest, storage and retention
that crash grouping, logs, metrics and rollout health gates build on.

## What Changes

- Opt-in `[diagnostics]` section (`enabled = false` by default) with per-target
  ingest limits (`max_crashes_per_hour`, `max_attachment_size`) and retention by
  age (`retention_days`) and size (`max_total_bytes`).
- Device routes under a raptor-owned prefix, authenticated by `ddi_auth`:
  `POST /{tenant}/diag/v1/{controllerId}/crashes` (multipart: manifest, a
  gzipped core or a stacktrace JSON, optional log tail) and
  `POST /{tenant}/diag/v1/{controllerId}/reboots` (JSON).
- New tables `crash_report` and `reboot_report`. Attachments and log tails go
  through `storage/`, so both the fs and S3 backends work.
- `GET /rest/v1/targets/{id}/crashes` and `.../reboots` (paged, FIQL `q`),
  `GET .../crashes/{crashId}/attachment` and `.../log` (admin only).
- A background sweep deletes expired reports and the blobs nothing else
  references. Blob collection now counts crash reports as references too.

Out of scope: grouping, per-set crash metrics, symbolication, full log and
metric ingest, the console and `raptorctl`.

## Impact

- `migration`, `raptor` (config, entities, `domain::diagnostics`, `api::diag`,
  `api::mgmt::diagnostics`, blob collection, target and set deletion),
  `raptor-api-types`, docs, `packaging/config.toml`, `changelog.d/`.
- No change to hawkBit DDI or Management API wire formats. With the section
  absent the device routes do not exist.
- Specs: new `diagnostics`.
