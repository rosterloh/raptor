# Target Filters & Auto-Assignment

A **target filter** is a saved FIQL query. On its own it's a convenient, named
way to select devices. An **auto-assignment** is a query plus a distribution
set: matching targets receive that DS automatically — now, and as new matching
devices appear. Auto-assignments are their own resource (hawkBit 1.2.0), and
attaching a DS to a filter creates one linked to it.

## Creating a filter

```bash
curl -u admin:pw -X POST localhost:8088/rest/v1/targetfilters \
  -H 'Content-Type: application/json' \
  -d '{"name":"beta-ring","query":"controllerId==beta-*"}'
```

The `query` is validated against the target field map at write time — an invalid
FIQL expression returns `400 Bad Request`, and a duplicate name returns `409
Conflict`. Update, fetch, list, and delete follow the usual REST shape:

```bash
curl -u admin:pw -X PUT    localhost:8088/rest/v1/targetfilters/1 \
  -H 'Content-Type: application/json' -d '{"query":"name==beta-*"}'
curl -u admin:pw           localhost:8088/rest/v1/targetfilters
curl -u admin:pw -X DELETE localhost:8088/rest/v1/targetfilters/1
```

## Attaching an auto-assign distribution set

```bash
curl -u admin:pw -X POST localhost:8088/rest/v1/targetfilters/1/autoAssignDS \
  -H 'Content-Type: application/json' \
  -d '{"id":1,"type":"forced"}'
```

- `id` — the distribution set to assign. It must be **complete** (`400` otherwise).
- `type` — `forced` (default) or `soft`.

Attaching replaces the filter's auto-assignment with one named after the filter,
using its query, and immediately assigns the DS to every currently-matching
target (unless [approval](#approval) holds it back). Read or detach the
attachment with:

```bash
curl -u admin:pw           localhost:8088/rest/v1/targetfilters/1/autoAssignDS   # -> the DS, or 204
curl -u admin:pw -X DELETE localhost:8088/rest/v1/targetfilters/1/autoAssignDS
```

hawkBit 1.2.0 deprecates these endpoints in favour of `/rest/v1/autoassignments`;
raptor keeps them working. Changing a filter carries over to its auto-assignment:

- **Rename**, or an update that leaves the query unchanged — the auto-assignment
  keeps its id and status, and is renamed with the filter.
- **Query change** — the auto-assignment is deleted and re-created with the new
  query and the same set, action type and other fields, in the initial status
  (so it needs approving again when approval is on).
- **Delete** — the auto-assignment goes with the filter.

`GET /rest/v1/distributionsets/{id}/autoAssignTargetFilters` lists the filters
whose auto-assignment uses a set.

## Auto-assignments

```bash
curl -u admin:pw -X POST localhost:8088/rest/v1/autoassignments \
  -H 'Content-Type: application/json' \
  -d '{"name":"beta-ring","targetFilterQuery":"controllerId==beta-*",
       "distributionSetId":1,"actionType":"soft"}'
```

| Field | |
|---|---|
| `name` | required, unique |
| `description` | optional |
| `targetFilterQuery` | FIQL over targets, validated on create (`400`) |
| `distributionSetId` | a complete, valid set (`400`; unknown `404`) |
| `actionType` | `forced` (default), `soft` or `downloadonly` |
| `startAt` | epoch millis; the auto-assignment does nothing before then |
| `weight` | 0–1000; stored and returned, but raptor has no action weights, so it has no effect |
| `confirmationRequired` | defaults to `[ddi] confirmation_flow`; with the flow on, `false` creates actions already confirmed |

The response adds `id`, `status`, `approvalDecidedBy`, `approvalRemark` and
`_links` (`self`, `distributionset`, and the lifecycle call the status allows).
Only `name` and `description` can be changed with `PUT`; to change the query or
set, create a new one. `DELETE` answers `204`.

A new auto-assignment is `ready`. It starts — moves to `running` and assigns —
straight away if `startAt` is unset or past, otherwise on the first sweep after
`startAt`, or when you `POST .../start`. `POST .../pause` stops it assigning;
`POST .../resume` picks up again on the next sweep. These answer `204`, or `409`
from the wrong status.

List with paging, `sort` and `q` on `id`, `name`, `status`, `actionType`,
`approvalDecidedBy`, `distributionSet.id`, `createdAt` and `lastModifiedAt`, or
per set with `GET /rest/v1/distributionsets/{id}/autoAssignments`. Invalidating
or deleting a set deletes its auto-assignments.

### Approval

With `auto_assignment_approval_enabled = true` a new auto-assignment (including
one created through `autoAssignDS`) is `waiting_for_approval` and assigns
nothing until an operator decides:

```bash
curl -u admin:pw -X POST 'localhost:8088/rest/v1/autoassignments/3/approve?remark=ok'
curl -u admin:pw -X POST  localhost:8088/rest/v1/autoassignments/3/deny
```

Approving makes it `ready`, so the next sweep starts it; denying makes it
`approval_denied`, which is final. Both record the caller as
`approvalDecidedBy` and the optional `remark` as `approvalRemark`.

### Upgrading

On upgrade, every filter with an auto-assign DS becomes a `running`
auto-assignment named after the filter, with the same query, set and action
type. Nothing changes for devices.

## From the web console

Everything above is also available under **Target filters** in the
[web console](web-console.md):

- **New filter** / **Edit** — name plus FIQL query. The query is checked against
  the live target list as you type, so the form shows how many targets it matches
  (or the parser's complaint) before you save; the API's `400`/`409` messages are
  shown against the query and name fields.
- **Auto-assign…** — pick a distribution set and the action type (`forced` or
  `soft`), or **Detach** to remove the attachment. An incomplete set is reported
  inline rather than as a raw failure.
- The **Auto-assign** column names the attached set, so you can see which filters
  are live rules at a glance.

## When auto-assignment runs

A `running` auto-assignment (or a `ready` one whose `startAt` has passed)
assigns its DS to a matching target:

- **On registration** — a device auto-registering via DDI that matches
  is assigned in the same poll (its very first poll can already return a
  `deploymentBase`).
- **On attribute change** — updating a target via `configData` re-evaluates the
  auto-assignments.
- **Periodically** — a background sweep (sharing the rollout evaluator's task)
  catches targets created through other paths.

## Non-disruptive by design

Auto-assignment never disturbs work in flight. A matching target is **skipped** if
it already has that DS assigned, if it has any active action, or if it has ever
had an action for that DS (as in hawkBit). So a device mid-deployment is never
clobbered by an auto-assign rule; it's picked up on a later sweep once it's
idle. And an auto-assignment an operator cancels stays cancelled: the next sweep
does not hand the same DS back.

A matching target that *cannot* take the DS — typically because its target type
is not compatible with the set's type — is skipped with a warning in the server
log, on every sweep until it is fixed, and counted in the `raptor.sweep.skipped`
metric (`kind="auto_assign_target"`) when built with `otel`. It never blocks
other targets or other auto-assignments, and never fails the device's poll or
the request creating the auto-assignment.

> **Note:** FIQL auto-assignment matches on the standard target fields
> (`controllerId`, `name`, `updateStatus`, …). Matching on device-reported
> *attributes* is not yet supported.
