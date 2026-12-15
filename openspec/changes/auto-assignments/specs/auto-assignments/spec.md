# Spec Delta

## ADDED Requirements

### Requirement: Auto-assignment CRUD
`POST /rest/v1/autoassignments` SHALL take `name`, `description`, `targetFilterQuery`, `distributionSetId`, `startAt`, `actionType` (`forced` default, `soft`, `downloadonly`), `weight` (0–1000) and `confirmationRequired`, and answer `201` adding `id`, `status`, `approvalDecidedBy`, `approvalRemark` and `_links`. `PUT` SHALL change only `name` and `description`. `DELETE` SHALL answer `204`.

#### Scenario: Create
- **WHEN** an operator creates an auto-assignment for a complete set with no `startAt`
- **THEN** the response is `201` and matching idle targets get actions for the set

#### Scenario: Rejected input
- **WHEN** the query, action type or weight is invalid, or the set is incomplete or invalidated
- **THEN** the response is `400`; an unknown set is `404` and a duplicate name `409`

### Requirement: Listing auto-assignments
`GET /rest/v1/autoassignments` SHALL list auto-assignments in hawkBit's paging envelope, with FIQL `q` and `sort` on `id`, `name`, `status`, `actionType`, `approvalDecidedBy` and `distributionSet.id`, and `GET .../{id}` SHALL read one or `404`.

#### Scenario: Paged
- **WHEN** three auto-assignments exist and an operator lists with `limit=2`
- **THEN** two are returned with `total` 3

#### Scenario: Filter by status
- **WHEN** an operator lists with `q=status==paused`
- **THEN** only paused auto-assignments are returned

### Requirement: Approval gate
With `auto_assignment_approval_enabled = true`, a new auto-assignment SHALL start in `waiting_for_approval` and assign nothing. `POST .../approve` SHALL move it to `ready`, `POST .../deny` to `approval_denied` (terminal); both SHALL record the caller as `approvalDecidedBy`, store an optional `remark` query parameter as `approvalRemark`, and answer `204`. Either SHALL be `409` from any other status. With the flag off (default) a new auto-assignment SHALL start in `ready`.

#### Scenario: Approve
- **WHEN** an operator approves a waiting auto-assignment with `remark=ok`
- **THEN** it is `ready` with `approvalDecidedBy` set and `approvalRemark` `ok`, and the next sweep assigns its set

#### Scenario: Deny
- **WHEN** an operator denies a waiting auto-assignment
- **THEN** it is `approval_denied` and never assigns

### Requirement: Lifecycle
`start` SHALL move `ready` → `running`, `pause` `running` → `paused`, `resume` `paused` → `running`, each answering `204` and `409` from any other status. The sweep and the per-target check SHALL act on `ready` auto-assignments whose `startAt` is unset or past (moving them to `running`) and on `running` ones, and on nothing else.

#### Scenario: Paused
- **WHEN** a matching target registers while its auto-assignment is `paused`
- **THEN** it gets no action until the auto-assignment is resumed

#### Scenario: Future start
- **WHEN** an auto-assignment's `startAt` is in the future
- **THEN** it stays `ready` and assigns nothing until then

### Requirement: Auto-assignments of a set
`GET /rest/v1/distributionsets/{id}/autoAssignments` SHALL list that set's auto-assignments (paged, same `q`), and `GET .../autoAssignTargetFilters` the target filters linked to them. An unknown set SHALL be `404`.

#### Scenario: By set
- **WHEN** two auto-assignments use set 1 and one uses set 2
- **THEN** set 1's listing has total 2

### Requirement: Migration of filter auto-assignments
Upgrading SHALL turn every target filter with an auto-assign set into a `running` auto-assignment named after the filter, with its query, set and action type, linked to the filter, and drop the columns from `target_filter`.

#### Scenario: Upgrade
- **WHEN** a database with a filter auto-assigning set 1 is migrated
- **THEN** `GET /rest/v1/autoassignments` returns one `running` auto-assignment for set 1 and the filter still reports set 1
