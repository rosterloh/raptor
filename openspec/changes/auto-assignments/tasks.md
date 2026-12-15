# Tasks

## 1. Schema

- [x] 1.1 Migration: `auto_assignment` table with `(tenant, name)` unique index, copy filter auto-assignments as `running`, drop `target_filter.auto_assign_*`; `down` reverses
- [x] 1.2 `auto_assignment` entity; drop the two fields from `target_filter`

## 2. Server

- [x] 2.1 `auto_assignment_approval_enabled` config, reported as `auto.assignment.approval.enabled`
- [x] 2.2 `domain::auto_assignment`: create/validate, approve/deny, start/pause/resume, sweep and per-target check over `ready`/`running`, filter-link helpers
- [x] 2.3 `confirmationRequired` honoured by `assign_ds`
- [x] 2.4 DTOs in `raptor-api-types` with round-trip tests
- [x] 2.5 `/rest/v1/autoassignments` handlers and routes; `distributionsets/{id}/autoAssignments` and `/autoAssignTargetFilters`
- [x] 2.6 Target filter handlers backed by the new entity: autoAssignDS, rename, query change, delete
- [x] 2.7 Set invalidation and delete remove auto-assignments

## 3. Tests

- [x] 3.1 `mgmt_auto_assignments.rs`: CRUD, paging and `q`, approval, lifecycle, startAt, by-set listings
- [x] 3.2 `mgmt_target_filters.rs`: rename keeps, query change re-creates, delete removes
- [x] 3.3 `migrations.rs`: existing filter auto-assignment migrates and the old endpoints still report it

## 4. Docs and changelog

- [x] 4.1 Management API reference, target-filters guide, configuration reference, compatibility table; `CHANGELOG.md`
