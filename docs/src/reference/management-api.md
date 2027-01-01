# Management API Reference

Operator-facing REST API under `/rest/v1`, authenticated with HTTP Basic (or a
session cookie). All list endpoints accept `offset`, `limit`, `sort=field:ASC|DESC`,
and `q=<FIQL>`, and return the hawkBit paged envelope `{content, total, size}`.

Base URL examples assume `localhost:8088`.

As in hawkBit 1.2.1, every endpoint is also served under `/{tenant}/rest/v1`,
where `{tenant}` is the [`tenant`](configuration.md) config key, matched
case-insensitively; any other tenant segment gets `404`. A response to such a
request keeps the prefix in its `_links`, in the configured spelling.

Handlers live under `raptor/src/api/mgmt/`, one module per resource family,
each exposing a `routes()` that `mod.rs` merges — e.g. target endpoints in
`targets.rs`, distribution-set/software-module/target *type* endpoints in
`types/`.

## Auth & session

| Method | Path | Description |
|---|---|---|
| `POST` | `/rest/v1/login` | exchange credentials for a session cookie (not for OIDC users) |
| `POST` | `/rest/v1/logout` | clear the session |
| `GET` | `/rest/v1/oidc/login` | with `[mgmt.oidc]`: redirect to the provider (`503` while it is unavailable); `?probe` answers `204`. `404` without OIDC |
| `GET` | `/rest/v1/oidc/callback` | provider redirect target: checks `state`, sets the session cookie, redirects to `/ui` (`401` bad state or token, `403` no role) |
| `GET` | `/rest/v1/session` | 204 if the request is authenticated, 401 if not |
| `GET` | `/rest/v1/userinfo` | hawkBit `MgmtUserInfo`: `tenant`, `username`, `permissions`, plus raptor's `role` |
| `GET` | `/health` | liveness probe (returns `ok`) |

## Users (raptor extension)

Admin only; `read_only` users get `403`. See
[Authentication](../guides/authentication.md#users-and-roles).

| Method | Path | Description |
|---|---|---|
| `GET` | `/rest/v1/users` | list; `q` over `username`, `role`, `enabled`, `source` |
| `POST` | `/rest/v1/users` | create a local user: `{"username", "password", "role"}` |
| `GET` | `/rest/v1/users/{id}` | one user |
| `PUT` | `/rest/v1/users/{id}` | change `role`, `enabled` or `password` |
| `DELETE` | `/rest/v1/users/{id}` | delete; ends the user's sessions |

`role` is `admin` or `read_only`; `source` is `local` or `oidc`. Responses never
include a password or hash. Creating a duplicate username, or the `[mgmt]`
username, is `409`. Deleting, disabling or demoting your own account is `400`.

## Targets

| Method | Path | Description |
|---|---|---|
| `POST` | `/rest/v1/targets` | create targets (JSON array) |
| `GET` | `/rest/v1/targets` | list (paging/sort/FIQL) |
| `GET` | `/rest/v1/targets/{cid}` | get one |
| `PUT` | `/rest/v1/targets/{cid}` | update name/description/token/`requestAttributes`/`group` |
| `DELETE` | `/rest/v1/targets/{cid}` | delete, with its actions, attributes, metadata, tag links, rollout membership and crash and reboot reports |
| `GET` | `/rest/v1/targets/{cid}/attributes` | device-reported attributes |
| `POST` / `DELETE` | `/rest/v1/targets/{cid}/targettype` | assign / unassign the target type |
| `GET` | `/rest/v1/targets/{cid}/crashes` | crash reports ([raptor extension](#crash-and-reboot-reports-raptor-extension)) |
| `GET` | `/rest/v1/targets/{cid}/crashes/{crashId}/attachment` | download the core, or the stacktrace of a report without a core; admin only |
| `GET` | `/rest/v1/targets/{cid}/crashes/{crashId}/stacktrace` | download the stacktrace; admin only |
| `GET` | `/rest/v1/targets/{cid}/crashes/{crashId}/log` | download the log tail; admin only |
| `GET` | `/rest/v1/targets/{cid}/reboots` | reboot reports |
| `GET` | `/rest/v1/targets/{cid}/heartbeats` | heartbeats |
| `GET` | `/rest/v1/targets/{cid}/health` | crashes and crash-free hours on the installed set, latest reboot and crash ([raptor extension](#target-health-raptor-extension)) |
| `POST` / `GET` | `/rest/v1/targets/{cid}/metadata` | create (JSON array) / list metadata |

| `GET` / `PUT` / `DELETE` | `/rest/v1/targets/{cid}/metadata/{key}` | get / update / delete one entry |
| `POST` | `/rest/v1/targets/{cid}/assignedDS` | assign a DS (creates an action); optional `maintenanceWindow` and `externalRef` |
| `GET` | `/rest/v1/targets/{cid}/assignedDS` | currently assigned DS (or 204) |
| `GET` | `/rest/v1/targets/{cid}/installedDS` | last installed DS (or 204) |
| `GET` | `/rest/v1/targets/{cid}/actions` | actions for this target |
| `GET` | `/rest/v1/targets/{cid}/actions/{aid}` | one action |
| `PUT` | `/rest/v1/targets/{cid}/actions/{aid}` | escalate the force type, `{"forceType":"forced"}` |
| `GET` | `/rest/v1/targets/{cid}/actions/{aid}/status` | action status history (paging/sort) |
| `DELETE` | `/rest/v1/targets/{cid}/actions/{aid}` | cancel (`?force=true` to force) |
| `GET` | `/rest/v1/targets/{cid}/autoConfirm` | auto-confirm state |
| `POST` | `/rest/v1/targets/{cid}/autoConfirm/activate` | enable auto-confirm |
| `POST` | `/rest/v1/targets/{cid}/autoConfirm/deactivate` | disable auto-confirm |

A target's `requestAttributes` flag controls whether its DDI poll advertises the
`configData` link. It is set when the target is created and cleared once the
device uploads its attributes; re-arm it to ask for a fresh upload:

```bash
curl -u admin:pw -X PUT localhost:8088/rest/v1/targets/device-42 \
  -H 'Content-Type: application/json' -d '{"requestAttributes": true}'
```

### Embedded set and tag references

`GET /rest/v1/targets` and `GET /rest/v1/targets/{cid}` include the target's
installed and assigned distribution sets, and its tags, inline:

```jsonc
{
  "controllerId": "dev-a91f3c",
  "updateStatus": "pending",
  "installedDs": { "id": 4, "name": "gw-linux", "version": "2026.05", "type": "os_app" },
  "assignedDs":  { "id": 7, "name": "gw-linux", "version": "2026.07", "type": "os_app" },
  "tags": [{ "id": 2, "name": "linux-gw", "colour": "#4f9cf9" }]
}
```

A raptor extension, and additive: hawkBit exposes these only as `installedDS`,
`assignedDS` and per-tag reverse lookups, so a list view could otherwise only
fetch them one request per row. The fields are **omitted** when absent — no
installed set is different from an empty one — and every other endpoint that
returns a target (create, tag assignment) serialises exactly as before.

Resolved in a fixed number of queries for the whole page regardless of page size,
because `assigned_ds_id` and `installed_ds_id` are columns on the target row.

The set `type` is the type *key* (`os`, `app`, `os_app`), not its id: it is what
says whether a given device class can install that set at all.

### Version mismatch

With [`[ddi] version_attribute`](configuration.md#ddi--device-facing-api) set,
the same two endpoints add `versionMismatch` when the version the device
reports in that attribute is not its installed set's `version`:

```jsonc
{
  "controllerId": "dev-a91f3c",
  "updateStatus": "in_sync",
  "installedDs": { "id": 7, "name": "gw-linux", "version": "2026.07", "type": "os_app" },
  "versionMismatch": { "reported": "2026.05", "expected": "2026.07" }
}
```

Also a raptor extension, and omitted when the versions match, when the device
does not report the attribute, or when the check is off. `updateStatus` keeps
hawkBit's values. See
[Checking the running version](../guides/reporting-success.md#checking-the-running-version).

### Crash and reboot reports (raptor extension)

What a device sent with [`[diagnostics]`](configuration.md#diagnostics--crash-and-reboot-reports)
on. The lists work with it off too, so earlier reports stay readable.

```jsonc
// GET /rest/v1/targets/device-42/crashes
{
  "content": [{
    "id": 17,
    "program": "/usr/bin/app",
    "signal": 11,
    "bootId": "5f0c2b1e-...",
    "uptimeMs": 81234,
    "time": 1700000000000,              // the device's clock
    "softwareVersion": "1.4.0",         // as the device states it
    "distributionSetId": 7,             // the set it counts against, see below
    "buildIds": ["9f3a..."],
    "attachmentType": "coredump",       // or "stacktrace", if there is no core
    "attachmentSize": 482133,
    "attachmentSha256": "...",
    "stacktraceSize": 2210,             // only next to a core
    "stacktraceSha256": "...",
    "logSize": 5120,
    "logSha256": "...",
    "controllerId": "device-42",
    "crashGroupId": 3,                  // see Crash groups
    "createdAt": 1700000003000,         // when raptor received it
    "_links": {
      "attachment": { "href": ".../crashes/17/attachment" },
      "stacktrace": { "href": ".../crashes/17/stacktrace" },
      "log": { "href": ".../crashes/17/log" },
      "distributionset": { "href": ".../distributionsets/7" }
    }
  }],
  "total": 1, "size": 1
}
```

`attachment*` describes the core if there is one, and otherwise the stacktrace.
`stacktrace*` and its link are there only for a report with both, so
`q=attachmentType==stacktrace` finds reports with no core.

Fields the device left out (`signal`, `uptimeMs`, `softwareVersion`, the log)
are omitted, and so is `distributionSetId` when nothing was installed or the set
has since been deleted. It is the installed set, or the one being installed if
[`softwareVersion` says so](ddi-api.md#which-set-a-report-counts-against). `crashGroupId` is missing until the report is grouped,
normally at once. A reboot has `id`, `reason`, `abnormal`, `bootId`, `time`,
`createdAt` and, if the device sent it, `softwareVersion`. `abnormal` is `true`
if the reason is one of the
[faults that count against a set](../guides/diagnostics.md#estimated). `q` and
`sort` don't take it; filter on `reason`.

```jsonc
// one entry of GET /rest/v1/targets/device-42/heartbeats
{
  "id": 91,
  "bootId": "5f0c",
  "time": 1700000000000,              // end of the interval on the device's clock
  "durationMs": 3600000,              // how long the device was up in it
  "uptimeMs": 86400000,               // time since boot, if sent
  "softwareVersion": "1.4.0",         // if sent
  "distributionSetId": 7,             // the set it counts for
  "crashes": 0,                       // as the device counted them
  "metrics": { "memory_used_pct": 41.5 },
  "createdAt": 1700000001000
}
```

The lists are newest first unless `sort` says otherwise. `q` and `sort` take
`id`, `bootId`, `time`, `softwareVersion` and `createdAt`; crashes add `program`,
`signal`, `distributionSetId` and `attachmentType`, reboots add `reason`, and heartbeats
`durationMs`, `uptimeMs`, `distributionSetId` and `crashes`. Metrics can't be
filtered on.

A core is `application/gzip` named `crash-{id}.core.gz`, a stacktrace
`application/json` named `crash-{id}.json`. All downloads need the `admin` role,
since a core can contain the device's security token; `read_only` users get
`403`. `stacktrace` also works for a report with only a stacktrace. A crash sent
without a log answers `404` on `log`, and one without a stacktrace on
`stacktrace`.

### Target health (raptor extension)

```jsonc
// GET /rest/v1/targets/device-42/health
{
  "crashCount": 2,
  "abnormalReboots": 1,
  "operationalHours": 310.5,
  "measuredHours": 300.0,
  "estimatedHours": 10.5,
  "crashFreeHours": 308.5,
  "crashFreePercent": 99.36,          // omitted until there is uptime
  "since": 1700000000000,             // omitted before anything is counted
  "lastReboot": {                     // as in GET .../reboots; omitted without one
    "id": 12, "reason": "kernel_panic", "abnormal": true,
    "bootId": "5f0c", "time": 1700000000000, "createdAt": 1700000003000
  },
  "lastCrashAt": 1700000003000        // when raptor received it; omitted without one
}
```

The fields up to `since` mean the same as in a
[set's health](#set-health-raptor-extension), for this target on the set it has
installed. They start again when that set changes, and are `0` without one.
`lastReboot` and `lastCrashAt` are the last reports to arrive, on any set. They
go when `retention_days` deletes the reports; the counts stay. Both roles can
read all of it.

### Crash groups (raptor extension)

Reports with the same signature, see
[Crash groups](../guides/diagnostics.md#crash-groups). Both roles can read them,
with `[diagnostics]` on or off.

| Method | Path | Description |
|---|---|---|
| `GET` | `/rest/v1/crashgroups` | list (paging/sort/FIQL), last seen first by default |
| `GET` | `/rest/v1/crashgroups/{id}` | one group |
| `GET` | `/rest/v1/crashgroups/{id}/crashes` | its reports, as in [a target's list](#crash-and-reboot-reports-raptor-extension), without those retention deleted |

```jsonc
{
  "id": 3,
  "title": "app: SIGSEGV in libfoo.so.1+0x1234",
  "program": "app",                   // file name, not the path
  "signal": 11,                       // omitted if never given
  "count": 42,                        // includes reports deleted since
  "affectedTargets": 5,
  "firstSeen": 1700000003000,         // raptor's clock
  "lastSeen": 1700090003000,
  "distributionSets": [{ "id": 7, "name": "gw-linux", "version": "2026.07", "type": "os_app" }],
  "_links": {
    "self": { "href": ".../crashgroups/3" },
    "crashes": { "href": ".../crashgroups/3/crashes" }
  }
}
```

`q` and `sort` take `id`, `title`, `program`, `signal`, `count`,
`affectedTargets`, `firstSeen` and `lastSeen`. `q` also takes
`distributionSetId`: groups with a crash on that set, or with `!=` and `=out=`,
groups without one.

## Software modules & artifacts

| Method | Path | Description |
|---|---|---|
| `POST` / `GET` | `/rest/v1/softwaremodules` | create / list |
| `GET` / `PUT` / `DELETE` | `/rest/v1/softwaremodules/{id}` | get / update / delete (`409` if the module belongs to a distribution set) |
| `POST` / `GET` | `/rest/v1/softwaremodules/{id}/artifacts` | upload (multipart; `400` if the filename contains `"`, `\`, `/` or a control character; with `[artifacts] inspect_mcuboot`, a signed MCUboot image also sets the module's `mcuboot.keyhash` and `mcuboot.version` [metadata](../guides/modules-artifacts.md#mcuboot-images-signing-key-and-version); `400` if the module's type has [signing keys](../guides/modules-artifacts.md#rejecting-images-not-signed-by-a-registered-key) and the file is not an MCUboot image signed by one of them) / list |
| `GET` / `DELETE` | `/rest/v1/softwaremodules/{id}/artifacts/{aid}` | get / delete |
| `GET` | `/rest/v1/softwaremodules/{id}/artifacts/{aid}/download` | download |
| `POST` / `GET` | `/rest/v1/softwaremodules/{id}/metadata` | create (JSON array) / list metadata |
| `GET` / `PUT` / `DELETE` | `/rest/v1/softwaremodules/{id}/metadata/{key}` | get / update / delete one entry (`targetVisible` surfaces to devices) |

## Distribution sets

| Method | Path | Description |
|---|---|---|
| `POST` / `GET` | `/rest/v1/distributionsets` | create / list |
| `GET` / `PUT` / `DELETE` | `/rest/v1/distributionsets/{id}` | get / update / delete |
| `POST` | `/rest/v1/distributionsets/{id}/invalidate` | invalidate (stops rollouts, deletes its auto-assignments, cancels actions) |
| `GET` | `/rest/v1/distributionsets/{id}/autoAssignments` | its auto-assignments (paging/sort/FIQL) |
| `GET` | `/rest/v1/distributionsets/{id}/autoAssignTargetFilters` | target filters whose auto-assignment uses it (deprecated in hawkBit 1.2) |
| `POST` / `GET` | `/rest/v1/distributionsets/{id}/assignedSM` | add / list modules |
| `GET` | `/rest/v1/distributionsets/{id}/health` | crashes and crash-free hours ([raptor extension](#set-health-raptor-extension)) |
| `POST` / `GET` | `/rest/v1/distributionsets/{id}/metadata` | create (JSON array) / list metadata |
| `GET` / `PUT` / `DELETE` | `/rest/v1/distributionsets/{id}/metadata/{key}` | get / update / delete one entry |

### Set health (raptor extension)

```jsonc
// GET /rest/v1/distributionsets/7/health
{
  "crashCount": 42,
  "abnormalReboots": 3,               // watchdog, kernel panic and other faults
  "affectedTargets": 6,               // with either of the two
  "operationalHours": 1204.5,
  "measuredHours": 1100.0,            // the part from heartbeats
  "estimatedHours": 104.5,            // the part from contacts
  "crashFreeHours": 1190.25,
  "crashFreePercent": 98.81,          // omitted until there is uptime
  "since": 1700000000000              // start of the earliest time counted; omitted before
}
```

The hours are measured for devices that send
[heartbeats](ddi-api.md#heartbeat-body) and **estimated** for others, from when
they contact raptor. How, and where that is off, is in
[Crash-free hours](../guides/diagnostics.md#crash-free-hours). The totals cover
everything since `since`, whatever `retention_days` is. Both roles can read them.

## Actions (fleet-wide)

| Method | Path | Description |
|---|---|---|
| `GET` | `/rest/v1/actions` | list all actions (paging/sort/FIQL) |
| `GET` | `/rest/v1/system/configs` | tenant configuration (read-only; file-driven) |
| `GET` / `PUT` / `DELETE` | `/rest/v1/system/configs/{key}` | one config key (writes → 403) |
| `GET` | `/rest/v1/system/statistics` | fleet counters (targets/actions/…), optional `q=` |

Every action carries `deploymentFetchCount` (raptor extension, not in hawkBit):
`deploymentBase` fetches since the last feedback report of any kind. A device
stuck re-fetching without ever reporting progress back looks identical to a
slow install otherwise — the web console flags an active action once this
passes a small threshold with a "fetched N×, no feedback" badge, distinguishing
a client-side reinstall loop from a healthy in-progress update at a glance.

As in hawkBit, an action also carries `lastStatusCode`, the `status.code` of
the device's last feedback report (cleared by a report without one), and
`externalRef`, whatever the assignment request passed. Each entry of an
action's status history carries the `code` it was reported with. All three are
omitted when unset. Action FIQL accepts `lastStatusCode==`, `externalRef==` and
the deployed set's `distributionSet.id`/`.name`/`.version`/`.type` alongside
`id`, `active`, `detailStatus`, `createdAt` and `lastModifiedAt` (see
[Filtering with FIQL](../guides/fiql.md#referenced-distribution-sets)).

### Scoping statistics to a filter

`/rest/v1/system/statistics` accepts an optional FIQL `q=`, the same query the
target list and saved target filters take:

```
curl -u admin:pw 'localhost:8088/rest/v1/system/statistics?q=tag%3D%3Dlinux-gw'
```

`q` narrows the **target** counters — `totalTargets` and `targetsByStatus` — to
the matching targets. It lets a caller read one saved filter's in-sync /
pending / error split in a single request rather than one request per status.

The catalogue and action counters (`totalDistributionSets`,
`totalSoftwareModules`, `totalActions`, `totalRollouts`, `activeActions`) stay
fleet-wide whether or not `q` is set: scoping "how many distribution sets exist"
to a set of targets has no meaning, and reporting them as `0` would read as
missing data. An unparseable or unknown-field query returns `400`.

## Action status codes

A per-tenant catalogue naming the numeric `status.code`s devices report, as in
hawkBit 1.2.1. Codes and statuses are linked by value only: feedback with a code
that has no entry is still accepted, and deleting an entry leaves the history
alone.

| Method | Path | Description |
|---|---|---|
| `GET` | `/rest/v1/action-status-codes` | list (paging; FIQL and `sort` on `code`, `name`, `severity`; default `code:ASC`) |
| `POST` | `/rest/v1/action-status-codes` | create one: `code`, `name`, optional `description`, `severity` (default `INFO`) → `201` |
| `GET` / `PUT` / `DELETE` | `/rest/v1/action-status-codes/{id}` | get / update (`name`, `description`, `severity`; `code` is fixed) / delete → `204` |
| `GET` | `/rest/v1/action-status-codes/undocumented` | reported codes with no entry, `[{"code": 100}]`, ascending, paged |

`severity` is one of `TRACE`, `DEBUG`, `INFO`, `WARN`, `ERROR`. Sorting and
comparisons follow that order, so `q=severity=ge=WARN` finds warnings and
errors. A `code` already catalogued is `409`; a blank name, or a name over 128 or
description over 512 characters, is `400`.

```json
{"id": 1, "code": 1234, "name": "DOWNLOAD_HASH_MISMATCH",
 "description": "Hash mismatch during download", "severity": "ERROR",
 "createdAt": 1682408568812, "lastModifiedAt": 1682408568812,
 "_links": {"self": {"href": "https://raptor.example/rest/v1/action-status-codes/1"}}}
```

The codes raptor writes on its own statuses are set under
[`[action_status_codes]`](configuration.md#action_status_codes--server-written-status-codes).

## Types

Software-module, distribution-set and target types support full CRUD. The
default `os` / `firmware` / `runtime` / `application` module types and `os` /
`os_app` / `app` DS types are seeded, and a DS type's mandatory module types
drive whether a distribution set is `complete`. Deleting a type that is still in
use returns `409`.

| Method | Path | Description |
|---|---|---|
| `POST` / `GET` | `/rest/v1/softwaremoduletypes` | create / list module types |
| `GET` / `PUT` / `DELETE` | `/rest/v1/softwaremoduletypes/{id}` | get / update (description) / delete (also deletes its signing keys) |
| `GET` / `POST` | `/rest/v1/softwaremoduletypes/{id}/keys` | list / register a [signing key](../guides/modules-artifacts.md#rejecting-images-not-signed-by-a-registered-key) (raptor extension): body `{"pem": "..."}`, returns `id`, `algorithm`, `keyHash`, `pem`, `createdAt`; `400` for an unsupported key, `409` if already registered |
| `DELETE` | `/rest/v1/softwaremoduletypes/{id}/keys/{keyId}` | remove a signing key (`204`) |
| `POST` | `/rest/v1/softwaremoduletypes/{id}/keys/verify` | run the upload signature check on a multipart `file` without storing it: `200` with `{"keyHash": ...}` (`null` when the type has no keys), or the upload's `400` |
| `POST` / `GET` | `/rest/v1/distributionsettypes` | create (with mandatory/optional module types) / list |
| `GET` / `PUT` / `DELETE` | `/rest/v1/distributionsettypes/{id}` | get / update (description) / delete |
| `GET` / `POST` | `/rest/v1/distributionsettypes/{id}/mandatorymoduletypes` | list / add mandatory module type |
| `DELETE` | `/rest/v1/distributionsettypes/{id}/mandatorymoduletypes/{mid}` | remove mandatory module type |
| `GET` / `POST` | `/rest/v1/distributionsettypes/{id}/optionalmoduletypes` | list / add optional module type |
| `DELETE` | `/rest/v1/distributionsettypes/{id}/optionalmoduletypes/{mid}` | remove optional module type |
| `POST` / `GET` | `/rest/v1/targettypes` | create (with compatible DS types) / list |
| `GET` / `PUT` / `DELETE` | `/rest/v1/targettypes/{id}` | get / update / delete |
| `GET` / `POST` | `/rest/v1/targettypes/{id}/compatibledistributionsettypes` | list / add compatible DS type |
| `DELETE` | `/rest/v1/targettypes/{id}/compatibledistributionsettypes/{dsid}` | remove compatible DS type |

## Tags

Target and distribution-set tags are free-form labels (name, description,
`colour`) used for fleet organisation and as the `tag==` FIQL term on the target
and distribution-set lists. Deleting a tag removes its assignments; the tagged
targets and sets are untouched. Assignment is idempotent — re-assigning an
already-tagged entity succeeds without creating a duplicate.

Every `TagRest` carries `assignedCount` (raptor extension, not in hawkBit's
`MgmtTag`) — how many targets (or distribution sets) carry that tag, computed
with a `GROUP BY` over the assignment table so the tag list stays a single
request regardless of page size.

| Method | Path | Description |
|---|---|---|
| `POST` / `GET` | `/rest/v1/targettags` | create (array body) / list |
| `GET` / `PUT` / `DELETE` | `/rest/v1/targettags/{id}` | get / update / delete |
| `GET` | `/rest/v1/targettags/{id}/assigned` | list tagged targets (paging, `sort=`, `q=`) |
| `GET` | `/rest/v1/targets/{cid}/tags` | tags carried by one target (raptor extension) |
| `POST` / `DELETE` | `/rest/v1/targettags/{id}/assigned` | bulk assign / unassign, body `["dev-1","dev-2"]` |
| `POST` / `DELETE` | `/rest/v1/targettags/{id}/assigned/{cid}` | assign / unassign one target |
| `POST` / `GET` | `/rest/v1/distributionsettags` | create (array body) / list |
| `GET` / `PUT` / `DELETE` | `/rest/v1/distributionsettags/{id}` | get / update / delete |
| `GET` | `/rest/v1/distributionsettags/{id}/assigned` | list tagged distribution sets |
| `GET` | `/rest/v1/distributionsets/{id}/tags` | tags carried by one set (raptor extension) |
| `POST` / `DELETE` | `/rest/v1/distributionsettags/{id}/assigned` | bulk assign / unassign, body `[1,2]` |
| `POST` / `DELETE` | `/rest/v1/distributionsettags/{id}/assigned/{dsid}` | assign / unassign one set |

## Rollouts

| Method | Path | Description |
|---|---|---|
| `POST` / `GET` | `/rest/v1/rollouts` | create / list |
| `GET` / `DELETE` | `/rest/v1/rollouts/{id}` | get / delete |
| `POST` | `/rest/v1/rollouts/{id}/approve` | approve (`?remark=`) — `waiting_for_approval` → `ready` |
| `POST` | `/rest/v1/rollouts/{id}/deny` | deny (`?remark=`) — terminal |
| `POST` | `/rest/v1/rollouts/{id}/start` | start (schedules first group) |
| `POST` | `/rest/v1/rollouts/{id}/pause` | pause |
| `POST` | `/rest/v1/rollouts/{id}/resume` | resume |
| `POST` | `/rest/v1/rollouts/{id}/stop` | stop (cancels the updates it issued) |
| `GET` | `/rest/v1/rollouts/{id}/deploygroups` | list groups |
| `GET` | `/rest/v1/rollouts/{id}/deploygroups/{gid}` | one group |
| `GET` | `/rest/v1/rollouts/{id}/deploygroups/{gid}/targets` | controllerIds in a group |

Rollout and group payloads carry `totalTargetsPerStatus` (notstarted, scheduled,
running, error, finished, cancelled) — see the
[Rollouts guide](../guides/rollouts.md#tracking-progress).

Both also carry `dynamic`. On a rollout it reports whether a trailing group
keeps absorbing newly-matching targets; on a group, whether it is that trailing
group. Creation takes `dynamic` plus an optional `dynamicGroupTemplate`
(`{nameSuffix, targetCount}`), which is rejected unless `dynamic` is true — see
[Dynamic rollouts](../guides/rollouts.md#dynamic-rollouts). A dynamic rollout
does not finish on its own; it runs until stopped. `amountGroups: 0` creates a
[pure dynamic rollout](../guides/rollouts.md#pure-dynamic-rollouts), with no
static groups and `totalTargets: 0`, even against a filter matching nothing; it
requires `dynamic` and a template with `targetCount`, and is `400` otherwise.

## Live events (raptor extension)

| Method | Path | Description |
|---|---|---|
| `GET` | `/rest/v1/events` | server-sent event stream (`text/event-stream`); `?target={controllerId}`, `?rollout={id}` |

This endpoint is a raptor extension; hawkBit has no equivalent. It uses the
normal Management API auth — Basic, or the session cookie (the console relies on
the cookie because browser `EventSource` cannot send `Authorization`). An
unknown `target` returns `404`.

`target` and `rollout` are optional and combinable. `rollout={id}` delivers that
rollout's `rollout` events plus `action` events whose `rolloutId` matches. Each message has an
`event:` type and camelCase JSON `data:`:

| `event:` | `data:` | Meaning |
|---|---|---|
| `target` | `{"controllerId"}` | update status, assigned or installed set changed |
| `action` | `{"controllerId","actionId","rolloutId"?}` | action status changed, status-history entry added, cancel/confirm |
| `rollout` | `{"rolloutId"}` | rollout or group state transition (counters move with `action` events) |
| `download` | `{"controllerId","actionId","filename","sent","total"}` | artifact bytes streamed to the device |
| `progress` | `{"controllerId","actionId","cnt","of"}` | DDI `result.progress` reported by the device |
| `resync` | `{}` | the subscriber lagged; refetch everything shown |

- `target`, `action` and `rollout` are change notices: refetch the resource
  over REST, which stays the source of truth.
- `download` and `progress` carry data and are sent **only** to subscriptions
  with a `target` filter, so a fleet-wide stream is never flooded.
- On connect the server first sends a snapshot: the latest `download` /
  `progress` for each in-flight action matching the filter.
- A keep-alive comment is sent every 15 s. There are no event ids and no
  `Last-Event-ID` replay; treat a reconnect as a resync.
- Events are in-process: they cover one raptor instance only.
- Behind a reverse proxy, disable response buffering for `/rest/v1/events`,
  or events arrive in bursts. raptor sends `X-Accel-Buffering: no`, which
  covers nginx; other proxies need it configured.
- Over plain HTTP/1.1 each open console tab holds one of the browser's ~6
  connections per origin. If many tabs are expected, serve the console through
  an HTTP/2 (TLS) proxy.

## Target filters

| Method | Path | Description |
|---|---|---|
| `POST` / `GET` | `/rest/v1/targetfilters` | create / list |
| `GET` / `PUT` / `DELETE` | `/rest/v1/targetfilters/{id}` | get / update / delete |
| `GET` / `POST` / `DELETE` | `/rest/v1/targetfilters/{id}/autoAssignDS` | read / attach / detach auto-assign DS (deprecated in hawkBit 1.2; backed by the filter's auto-assignment) |

## Auto-assignments

hawkBit 1.2.0's `MgmtAutoAssignmentResource`. Statuses: `waiting_for_approval`,
`approval_denied`, `ready`, `paused`, `running`. FIQL/sort fields: `id`,
`name`, `status`, `actionType`, `approvalDecidedBy`, `distributionSet.id`,
`createdAt`, `lastModifiedAt`.

| Method | Path | Description |
|---|---|---|
| `POST` / `GET` | `/rest/v1/autoassignments` | create (`201`) / list |
| `GET` / `PUT` / `DELETE` | `/rest/v1/autoassignments/{id}` | get / update `name` and `description` only / delete (`204`) |
| `POST` | `/rest/v1/autoassignments/{id}/approve` | `waiting_for_approval` → `ready`; optional `?remark=`; `204` |
| `POST` | `/rest/v1/autoassignments/{id}/deny` | `waiting_for_approval` → `approval_denied`; optional `?remark=`; `204` |
| `POST` | `/rest/v1/autoassignments/{id}/start` | `ready` → `running`; `204` |
| `POST` | `/rest/v1/autoassignments/{id}/pause` | `running` → `paused`; `204` |
| `POST` | `/rest/v1/autoassignments/{id}/resume` | `paused` → `running`; `204` |

A lifecycle call from the wrong status is `409`, as in hawkBit.

## Common status codes

| Code | When |
|---|---|
| `200` / `201` | success / created |
| `204` | no content (e.g. no assigned DS) |
| `400` | invalid FIQL or malformed body |
| `401` | bad or missing credentials |
| `403` | the caller's role does not allow the request |
| `404` | unknown entity |
| `409` | duplicate key (e.g. module name+version+type) |
| `410` | feedback for a non-active action |
| `429` | a configured cap would be exceeded |

See [Error Codes](./errors.md) for the response body shape.
