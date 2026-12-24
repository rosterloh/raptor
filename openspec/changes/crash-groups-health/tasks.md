# Tasks

## 1. Server

- [x] 1.1 Migration and entities: `crash_group`, `crash_group_target`, `target_uptime`, `ds_health`, `crash_report.group_id`
- [x] 1.2 `domain::crash_group`: signature with stability tests, grouping, backfill in the sweep, expiry
- [x] 1.3 `domain::health`: uptime accounting with unit tests, hooked into polls, attribute uploads, reports and install feedback
- [x] 1.4 DTOs with round-trip tests; `api::mgmt::crash_groups`
- [x] 1.5 Target and set deletion

## 2. Tests

- [x] 2.1 `mgmt_crash_groups.rs`: grouping, FIQL and sorting, roles, backfill, retention, deletion, concurrency
- [x] 2.2 `mgmt_ds_health.rs`: hours, set change, simultaneous contacts, a failing and a blocked tracking write, no extra SQL while off
- [x] 2.3 Suite passes on SQLite, Postgres and S3

## 3. Console

- [x] 3.1 Crash-groups pages, target "Crashes" tab, set health tiles

## 4. Docs and changelog

- [x] 4.1 Diagnostics and console guides, DDI, Management API and configuration references, `changelog.d/`
