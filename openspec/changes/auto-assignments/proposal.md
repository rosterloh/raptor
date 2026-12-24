# Proposal: auto-assignments as their own resource

## Why

hawkBit 1.2.0 split auto-assignment out of target filter queries into its own
entity and `/rest/v1/autoassignments` resource, with an approval gate and a
start/pause/resume lifecycle (#211, upstream eclipse-hawkbit/hawkbit#3225).
raptor stores auto-assignment on `target_filter` (`auto_assign_ds_id`,
`auto_assign_action_type`), so a 1.2.0 client gets 404s, and renaming a filter
cannot be told apart from changing what it assigns.

## What Changes

- New `auto_assignment` table: name (unique per tenant), description, query,
  set, action type, weight, `confirmationRequired`, `startAt`, status,
  approval decider and remark, and the target filter it belongs to, if any.
- Migration copies every filter's auto-assign set into a `running`
  auto-assignment named after the filter, then drops the two `target_filter`
  columns. `down` copies them back.
- `POST/GET /rest/v1/autoassignments`, `GET/PUT/DELETE .../{id}` (paged, FIQL
  `q` on `id`, `name`, `status`, `actionType`, `approvalDecidedBy`,
  `distributionSet.id`), `POST .../{id}/approve|deny` (`?remark=`),
  `.../{id}/start|pause|resume`, and `GET /rest/v1/distributionsets/{id}/autoAssignments`.
- Opt-in `auto_assignment_approval_enabled` (default `false`): new
  auto-assignments start in `waiting_for_approval` instead of `ready`.
  Reported as hawkBit's `auto.assignment.approval.enabled`.
- The sweep runs `ready` (once `startAt` has passed, moving it to `running`)
  and `running` auto-assignments; `paused`, `waiting_for_approval` and
  `approval_denied` ones assign nothing.
- `targetfilters/{id}/autoAssignDS` keeps its wire format, backed by the new
  entity. `GET /rest/v1/distributionsets/{id}/autoAssignTargetFilters` is added.
  Renaming a filter renames its auto-assignment; only a query change
  re-creates it.
- Invalidating or deleting a set deletes its auto-assignments (hawkBit).

## Impact

- `migration`, `raptor` (entity, `domain::auto_assignment`, mgmt handlers,
  config, system configs), `raptor-api-types` (DTOs), docs, `CHANGELOG.md`.
- Specs: new `auto-assignments`; `target-filters`, `distribution-sets`.
