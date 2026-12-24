# Rollouts

A **rollout** deploys a distribution set across many targets in stages, advancing
from one group to the next only when success thresholds are met — so a bad update
is caught on a small group before it reaches the whole fleet.

## How it works

1. You create a rollout from a **FIQL target filter**, a distribution set, and a
   number of groups. Matching targets are split evenly across the groups at
   creation time.
2. Each group has a **success threshold** and an **error threshold** (percentages).
3. Starting the rollout schedules the **first** group only — its targets get the
   DS assigned.
4. A background evaluator watches each running group:
   - When the error threshold is reached, the group and rollout **pause**.
   - When the success threshold is reached, the group **finishes** and the next
     group is scheduled.
5. When the last group finishes, the rollout is **finished**.

A group member that can no longer take the set when its group is scheduled —
its target type has become incompatible, say — is skipped with a warning in the
server log (and counted in the `raptor.sweep.skipped` metric when built with
`otel`); the rest of the group is deployed to as normal, and thresholds are
measured against the targets actually deployed to. A group left with nothing to
measure — every member skipped, or already carrying the set — finishes on the
next evaluation and the rollout moves on, as in hawkBit.

## Creating a rollout

```bash
curl -u admin:pw -X POST localhost:8088/rest/v1/rollouts \
  -H 'Content-Type: application/json' \
  -d '{
        "name": "fleet-1.1",
        "distributionSetId": 1,
        "targetFilterQuery": "controllerId==device-*",
        "amountGroups": 3,
        "successCondition": {"condition":"THRESHOLD","expression":"90"},
        "errorCondition":   {"condition":"THRESHOLD","expression":"20"}
      }'
```

- `amountGroups` splits matching targets into that many groups. `0` is only
  accepted for a [pure dynamic rollout](#pure-dynamic-rollouts).
- `successCondition.expression` / `errorCondition.expression` are percentages
  (0–100). If `errorCondition` is omitted, the error threshold never trips.
- `type` is the [action type](./actions.md) every action the rollout creates
  inherits — `forced` (default), `soft`, `timeforced` or `downloadonly` — with
  `forcetime` alongside it for `timeforced`. A staged download-then-install is
  therefore a `downloadonly` rollout followed by a `forced` one over the same
  filter. A `downloadonly` action closed as `downloaded` counts as a success
  (and as `finished` in `totalTargetsPerStatus`). An unknown type is rejected
  with `400`.

The rollout starts in `ready` — or in `waiting_for_approval` when the
[approval gate](#approval-workflow) is on.

## Lifecycle operations

```bash
curl -u admin:pw -X POST localhost:8088/rest/v1/rollouts/1/start
curl -u admin:pw -X POST localhost:8088/rest/v1/rollouts/1/pause
curl -u admin:pw -X POST localhost:8088/rest/v1/rollouts/1/resume
curl -u admin:pw -X POST localhost:8088/rest/v1/rollouts/1/stop
curl -u admin:pw -X DELETE localhost:8088/rest/v1/rollouts/1
```

- **start** — `ready` → `running`; schedules the first group.
- **pause** — `running` → `paused`; the evaluator ignores paused rollouts.
- **resume** — `paused` → `running`; re-evaluates immediately.
- **stop** — any non-terminal status → `stopping` → `stopped`; see below.
- **delete** — cancels any active actions in the rollout and removes it.

### Stopping a rollout

Pause only stops raptor from scheduling *more* groups — the updates already sent
out keep running on the devices that have them. Stop is the abort: it cancels
those in-flight updates as well, and is terminal (a stopped rollout cannot be
resumed; create a new one).

The cancellation is soft, so devices are told rather than cut off:

1. Every active action the rollout issued moves to `canceling` and is served to
   the device as `cancelAction` on its next poll. Groups that had not finished
   are marked `stopped`; ones that already finished keep their outcome.
2. The rollout reports `stopping` while those cancels are outstanding.
3. As each device acknowledges over DDI, its action becomes `canceled`. Once
   none are left active the rollout settles to `stopped`.

A rollout with nothing left in flight — every device it reached is already
finished — goes straight to `stopped`.

A device that is offline holds the rollout in `stopping` until it polls again.
That is the honest state: the update has not been called off out in the fleet
yet. To close one out without waiting, force-cancel its action
(`DELETE /rest/v1/targets/{cid}/actions/{aid}?force=true`).

Stop is accepted from any status that is not already terminal or draining —
`ready`, `waiting_for_approval`, `approval_denied`, `running` and `paused`,
matching hawkBit's `ROLLOUT_STATUS_STOPPABLE`. A rollout that never started has
no actions to cancel, but stopping it is how you retire it while keeping the
record; deleting it throws that record away. It is rejected with `400` from
`stopping`, `stopped` and `finished`, so a second stop is an error.

## Approval workflow

By default a rollout is created `ready` and an operator can start it straight
away. Set `rollout_approval_enabled = true` to put a second pair of eyes in
front of that:

```toml
rollout_approval_enabled = true
```

A rollout created with the gate on lands in `waiting_for_approval` instead.
`start` on it is refused until someone decides:

```bash
# Approve — the rollout moves to `ready` and can now be started.
curl -u admin:pw -X POST \
  "localhost:8088/rest/v1/rollouts/1/approve?remark=checked+with+ops"

# Or deny it, permanently.
curl -u admin:pw -X POST \
  "localhost:8088/rest/v1/rollouts/1/deny?remark=fleet+is+frozen"
```

Both take an optional `remark` query parameter and answer `204 No Content`, so
re-read the rollout to see the outcome. The decision is reported on the rollout
as `approveDecidedBy` and `approvalRemark` — the asymmetric spelling is
hawkBit's own, and raptor matches it.

Denial is terminal: `approval_denied` is not a startable status and nothing
transitions out of it, so a denied rollout can only be deleted. There is no
"undeny" — create a fresh rollout instead. `approveDecidedBy` is the username
of the operator who approved or denied it.

The flag is reported to clients as hawkBit's `rollout.approval.enabled` tenant
config key on `GET /rest/v1/system/configs`.

## Inspecting groups

```bash
# deploy groups with per-group status and target counts
curl -u admin:pw localhost:8088/rest/v1/rollouts/1/deploygroups

# one group
curl -u admin:pw localhost:8088/rest/v1/rollouts/1/deploygroups/5

# the controllerIds in a group
curl -u admin:pw localhost:8088/rest/v1/rollouts/1/deploygroups/5/targets
```

## Tracking progress

Rollouts and groups both carry `totalTargetsPerStatus`, hawkBit's breakdown of
their targets by deployment outcome:

```json
{
  "id": 1, "name": "fleet-1.1", "status": "running", "totalTargets": 9,
  "totalTargetsPerStatus": {
    "notstarted": 0, "scheduled": 3, "running": 3,
    "error": 1, "finished": 2, "cancelled": 0
  }
}
```

- `notstarted` — the rollout has not been started, so nothing is deployed yet.
- `scheduled` — the group is waiting its turn; raptor creates actions only when a
  group is scheduled, so these targets have no action yet.
- `running` — an action is in flight (including `canceling` and, with the
  confirmation flow on, `wait_for_confirmation`).
- `finished` / `error` / `cancelled` — the action's terminal state.

A rollout's counts are the sum of its groups'. The web console renders both as
progress bars — see the [Web Console guide](web-console.md).

With [`[ddi] version_attribute`](../reference/configuration.md#ddi--device-facing-api)
set, a finished target whose reported version differs from the rollout's set
counts toward neither the success nor the error threshold, so its group
waits until the device reports the new version. It still shows as `finished`
in these counts. See
[Checking the running version](reporting-success.md#checking-the-running-version).

## Evaluator cadence

The background evaluator runs every `rollout_eval_interval_secs` seconds
(default 5). Lower it for snappier progression in testing, raise it to reduce
load on large fleets. See the
[Configuration Reference](../reference/configuration.md).

## Dynamic rollouts

By default a rollout's membership is a snapshot: the targets matching the filter
at creation time, and no others. A device that registers an hour later is not
part of it, however well it matches.

Setting `dynamic: true` appends a **trailing dynamic group** that keeps
absorbing targets as they start matching:

```bash
curl -u admin:pw -X POST localhost:8088/rest/v1/rollouts \
  -H 'Content-Type: application/json' \
  -d '{
        "name": "fleet-1.1",
        "distributionSetId": 1,
        "targetFilterQuery": "controllerId==device-*",
        "amountGroups": 3,
        "successCondition": {"condition":"THRESHOLD","expression":"90"},
        "dynamic": true,
        "dynamicGroupTemplate": {"nameSuffix": "-dynamic", "targetCount": 20}
      }'
```

That creates `group-1`, `group-2`, `group-3` as usual plus `group-4-dynamic`,
which is empty at first. The static groups run in order exactly as before; when
the last of them finishes, the dynamic group starts and begins taking in
newcomers. A target absorbed while the group is running is deployed to
immediately, on the same action type and forced time as every other target of
the rollout.

`dynamicGroupTemplate` is optional and only allowed when `dynamic` is true
(otherwise the request is rejected, rather than silently ignored):

| Field | Meaning | Default |
|---|---|---|
| `targetCount` | how many targets one dynamic group takes before the next is opened | the size of the last static group; required when `amountGroups` is `0` |
| `nameSuffix` | appended to the generated `group-<n>` name | none |

### What to expect

- **A dynamic rollout never finishes on its own.** There may always be another
  device about to match, so the trailing group stays `running` no matter how
  many of its targets succeed. Ending one is an operator action:
  [`POST /rest/v1/rollouts/{id}/stop`](../reference/management-api.md), or
  [`raptorctl rollout stop`](cli.md#rollouts).
- **Groups do not reopen.** Newcomers only ever land in the trailing group;
  a group that has finished stays finished.
- **Full groups roll over.** Once the trailing group holds `targetCount`
  targets, a new dynamic group opens behind it and the full one completes on
  its own thresholds. Numbering and the name suffix carry on (`group-4-dynamic`,
  `group-5-dynamic`, …), up to the `max_rollout_groups_per_rollout`
  [quota](../reference/configuration.md) — at which point absorbing stops and a
  warning is logged.
- **Thresholds are measured against the group's capacity**, not against however
  many targets have landed in it so far. Otherwise a single early success would
  cross a 50% threshold in a group of one.
- **Absorbing stops if the distribution set is invalidated.** Withdrawing a
  release with [`ds invalidate`](cli.md#withdrawing-a-release) keeps it from
  being drawn onto further devices; use `cancelRollouts` to stop the rollout
  itself as well.
- A target that cannot take the set — an incompatible target type — is skipped
  with a warning rather than failing the sweep, as for static groups.

Absorbing starts as soon as the rollout does, not when the trailing group's turn
comes: while the static groups ahead of it are still running, newcomers join the
dynamic group and count towards its `totalTargets`, but no action is issued
until the group itself starts. That is the same deal a target in `group-3` gets
while `group-1` is running.

### Pure dynamic rollouts

With `amountGroups: 0` there are no static groups at all: the rollout is just
the dynamic group, `group-1<nameSuffix>`, and the groups it rolls over into. It
can be created before any device matches the filter, so a rollout can be staged
for a fleet that does not exist yet:

```bash
curl -u admin:pw -X POST localhost:8088/rest/v1/rollouts \
  -H 'Content-Type: application/json' \
  -d '{
        "name": "fleet-rolling",
        "distributionSetId": 1,
        "targetFilterQuery": "controllerId==device-*",
        "amountGroups": 0,
        "successCondition": {"condition":"THRESHOLD","expression":"90"},
        "dynamic": true,
        "dynamicGroupTemplate": {"nameSuffix": "-dynamic", "targetCount": 20}
      }'
```

- It reports `totalTargets: 0` at creation, even if devices already match;
  those are absorbed with any newcomers once it starts, and the total grows as
  they join.
- `start` runs the empty dynamic group straight away. Each evaluator sweep then
  absorbs matching devices and deploys to them; no further operator action is
  needed.
- `dynamic: true` and a `dynamicGroupTemplate` with `targetCount` are required:
  without a template the request is `400` with hawkBit's message ("When amount
  of groups is 0, the rollouts shall be dynamic and a dynamic group template
  must be provided"), and without `targetCount` it is `400` too, as there is no
  static group to take the size from. (hawkBit answers that last case with a
  `500`.)
- With `amountGroups` of 1 or more, a filter that matches nothing is still
  rejected.
