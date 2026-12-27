# Tasks

## 1. Server

- [x] 1.1 Migration `report_id` and entities
- [x] 1.2 `report_id` on both bodies: validation, repeats, mismatch warning
- [x] 1.3 Attribution by version; `Contact` carries the set that failed
- [x] 1.4 `Retry-After` on the hourly limit
- [x] 1.5 Blob claims for crash and artifact uploads
- [x] 1.6 `softwareVersion` on `RebootReportRest`, with a round-trip test

## 2. Tests

- [x] 2.1 `ddi_diagnostics_retry.rs`: repeats, parallel repeats, attribution, the installed set's clock, both `429`s, claims and the two blob races
- [x] 2.2 Migration keeps existing reports, up and down
- [x] 2.3 Suite passes on SQLite, Postgres and S3

## 3. Docs and changelog

- [x] 3.1 DDI and Management API references, diagnostics guide, `changelog.d/`
