# Tasks

## 1. Schema and config

- [x] 1.1 Migration `action_status_code` with named `(tenant, code)` unique index; entity
- [x] 1.2 `[action_status_codes]` config section, reported on `/rest/v1/system/configs`

## 2. Catalogue API

- [x] 2.1 DTOs in `raptor-api-types` with round-trip tests
- [x] 2.2 List/get/create/update/delete and `/undocumented` handlers and routes
- [x] 2.3 Integration tests: CRUD, duplicate code, filter and sort, undocumented list

## 3. Server-written codes

- [x] 3.1 Codes on assignment, confirmation, cancel and close statuses
- [x] 3.2 `retrieved` on deploymentBase/cancelAction, `download` on full artifact GET, only when configured
- [x] 3.3 Integration tests for each written code, and none when unset

## 4. Docs and changelog

- [x] 4.1 Management API reference, configuration reference, guide; `CHANGELOG.md`
