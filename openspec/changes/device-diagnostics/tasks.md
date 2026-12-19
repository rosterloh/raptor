# Tasks

## 1. Schema and config

- [x] 1.1 Migration and entities for `crash_report` and `reboot_report`, named indexes including `tenant`
- [x] 1.2 `[diagnostics]` config, off by default

## 2. Server

- [x] 2.1 `domain::diagnostics`: limits, recording, deletion, retention sweep; blob collection counts crash reports
- [x] 2.2 `api::diag`: `POST …/crashes` and `…/reboots` behind `ddi_auth`
- [x] 2.3 DTOs in `raptor-api-types` with round-trip tests
- [x] 2.4 `api::mgmt::diagnostics`: lists, attachment and log downloads
- [x] 2.5 Target deletion removes reports; set deletion clears the reference

## 3. Tests

- [x] 3.1 `ddi_diagnostics.rs`: disabled, auth, each ingest type, rejections, `429`
- [x] 3.2 `mgmt_diagnostics.rs`: lists, `q`, downloads, roles, retention, deletion
- [x] 3.3 Suite passes on SQLite, Postgres and S3

## 4. Docs and changelog

- [x] 4.1 Configuration, DDI and Management API references, diagnostics guide with upload recipes, `packaging/config.toml`, `changelog.d/`
