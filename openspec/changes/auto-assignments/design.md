# Design: auto-assignments

## Upstream semantics (hawkBit 1.2.0)

Read from `JpaAutoAssignmentManagement`, `JpaAutoAssignHandler`,
`JpaTargetFilterQueryManagement`, `MgmtAutoAssignmentResource` and the
`V1_20_3__auto_assignment_approval` migration at tag 1.2.0:

- Statuses: `waiting_for_approval`, `approval_denied`, `ready`, `paused`,
  `running`. Initial is `waiting_for_approval` when the tenant flag
  `auto.assignment.approval.enabled` is set (default off), else `ready`.
- approve: `waiting_for_approval` → `ready`; deny → `approval_denied`
  (terminal). start: `ready` → `running`; pause: `running` → `paused`;
  resume: `paused` → `running`. A wrong state is `409`. All five answer `204`.
- The handler processes `ready` and `running` ones; a `ready` one whose
  `startAt` is unset or past is started first.
- PUT changes only `name` and `description`. DELETE is `204`.
- Action types: `forced` (default), `soft`, `downloadonly`; others `400`.
- Migration moves filter auto-assignments as `running`, named after the filter.
- Changing a filter's query deletes and re-creates its auto-assignment;
  renaming renames it.

## Decisions

- **Filter link is a `target_filter_id` column**, not hawkBit's
  name-and-query match. Same behaviour on the documented paths, but a
  standalone auto-assignment that happens to share a filter's name and query
  is not adopted by the filter. Name stays unique per tenant, as upstream.
- **Creation runs once immediately** when the new auto-assignment is `ready`
  and due (raptor's existing `autoAssignDS` behaviour), rather than waiting
  for the next sweep; the response then reports `running`.
- **`weight`** is validated (0–1000) and stored, but has no effect: raptor
  has no action weights.
- **`confirmationRequired`** defaults to `[ddi] confirmation_flow`. With the
  flow on, `false` creates actions straight in `running`. Migrated rows get
  `true`, which keeps today's behaviour whether the flow is on or off.
- The legacy `autoAssignDS` endpoints keep raptor's current responses
  (200 with the filter on DELETE, `forced`/`soft` only).
