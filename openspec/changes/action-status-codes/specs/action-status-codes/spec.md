# Spec Delta

## ADDED Requirements

### Requirement: Status code catalogue
The Management API SHALL serve a per-tenant catalogue at `/rest/v1/action-status-codes` with get, create, update and delete. An entry SHALL carry `id`, `code`, `name`, `description`, `severity` (`TRACE`..`ERROR`), `createdAt`, `lastModifiedAt` and a `self` link. `code` SHALL be unique per tenant and fixed after create. Severity SHALL default to `INFO`.

#### Scenario: Duplicate code
- **WHEN** a client POSTs a code that is already catalogued
- **THEN** the response is `409`

### Requirement: Catalogue list
The catalogue list SHALL be paged and accept FIQL `q` and `sort` on `code`, `name` and `severity`. It SHALL sort by `code` ascending by default and order `severity` by level.

#### Scenario: Sort by severity
- **WHEN** a client lists with `sort=severity:DESC`
- **THEN** `ERROR` entries come before `WARN`, then `INFO`

### Requirement: Undocumented codes
`GET /rest/v1/action-status-codes/undocumented` SHALL list, paged and ascending, each distinct code recorded on an action status that has no catalogue entry. Feedback with an uncatalogued code SHALL still be accepted.

#### Scenario: Code documented later
- **WHEN** a device reports code `42` and an operator then catalogues `42`
- **THEN** `42` is listed as undocumented before, and not after; deleting the entry lists it again

### Requirement: Server-written status codes
When `[action_status_codes]` sets a code, the server SHALL write it on the matching status it creates and as the action's `lastStatusCode`: `assigned` on the initial `running` status, `wait_for_confirmation` on the initial waiting status, `auto_confirmation` when an assignment or a waiting action is auto-confirmed, `canceling` on every server-side cancel request and `canceled` on every server-side close. `offline_assigned` and `skipped` SHALL be accepted and reported but never written.

#### Scenario: Unset keys
- **WHEN** no `[action_status_codes]` key is set
- **THEN** server-written statuses carry no code

#### Scenario: Manual cancel
- **WHEN** `canceling = 3` and an operator cancels an action
- **THEN** its `canceling` status and `lastStatusCode` are `3`

### Requirement: Retrieved and download statuses
With `retrieved` set, fetching `deploymentBase` or `cancelAction` SHALL write a `retrieved` status unless the action's newest status already is one. With `download` set, a full artifact download by a target whose active action covers it SHALL write a `download` status that leaves `lastStatusCode` unchanged; a Range request SHALL write nothing. With the key unset, no such status SHALL be written.

#### Scenario: Download code
- **WHEN** `download = 7` and a device downloads an artifact of its active action without a Range header
- **THEN** a `download` status with code `7` is recorded and `lastStatusCode` is unchanged

#### Scenario: Retrieved unset
- **WHEN** `retrieved` is unset and a device fetches `deploymentBase`
- **THEN** no `retrieved` status is written
