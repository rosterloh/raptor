# Tasks

## 1. Server

- [x] 1.1 Migration and entity: `stacktrace_sha256`, `stacktrace_size`, index
- [x] 1.2 Ingest takes both parts, each up to `max_attachment_size`
- [x] 1.3 Grouping reads the stacktrace wherever it is
- [x] 1.4 Blob references, `max_total_bytes` and deletion count the second blob
- [x] 1.5 `GET …/crashes/{id}/stacktrace`; `CrashReportRest` fields with a round-trip test

## 2. Console

- [x] 2.1 Both downloads on the Crashes tab

## 3. Tests

- [x] 3.1 Integration tests: either order, limits per part, cleanup after a rejected upload, repeats, grouping, downloads and roles, the sweep
- [x] 3.2 Migration keeps existing reports, up and down
- [x] 3.3 Suite passes on SQLite, Postgres and S3

## 4. Docs and changelog

- [x] 4.1 DDI and Management API references, configuration, diagnostics guide, `changelog.d/`
- [x] 4.2 The guide's `systemd-coredump` script sends the core and the stacktrace in one report
