# Domain Model

The entities below are the nouns of raptor. Understanding how they relate makes
the API and the update lifecycle straightforward.

```text
SoftwareModuleType        DistributionSetType
        │                         │
        ▼                         ▼
  SoftwareModule ──< DsModule >── DistributionSet
        │                              │
        ▼                              │ assigned / installed
    Artifact                          ▼
   (blob on disk)     Target ──< Action >── (a deployment)
        ▲                │            │
        │                ▼            ▼
   content-addressed  TargetAttribute  ActionStatus
                                        (+ messages)
              Rollout ──< RolloutGroup >── RolloutTargetGroup
              TargetFilter ──? AutoAssignment ──> DistributionSet
```

## Core entities

- **Target** — a device, keyed by unique `controllerId`. Holds a security token,
  an `updateStatus` (`unknown` → `registered` → `pending` → `in_sync` / `error`),
  the last poll time and request address, an `auto_confirm` flag, and pointers to
  its assigned and installed distribution sets.
- **TargetAttribute** — key/value pairs a device reports via DDI `configData`.
- **CrashReport** / **RebootReport** — what a device sent under
  [`[diagnostics]`](../guides/diagnostics.md). A crash's core, stacktrace and log are
  blobs in the artifact store, counted as references alongside artifact rows.
- **Heartbeat** — a device's account of an interval it was up, with its metrics.
- **CrashGroup** — crash reports with the same signature. Its totals outlive the
  reports. Next to it, raptor keeps one row of uptime and crash counts
  per target and set, for a set's
  [crash-free hours](../guides/diagnostics.md#crash-free-hours).
- **SoftwareModule** — a named, versioned unit of a seeded type (`os`,
  `firmware`, `runtime`, `application`). Owns artifacts.
- **Artifact** — a file (filename, size, sha1/md5/sha256) belonging to one
  module. The **blob** is stored once per sha256 on disk; artifact rows are
  references to it.
- **DistributionSet** — a named, versioned bundle of modules of a seeded type
  (`os`, `os_app`, `app`). `complete` when it has the modules its type requires;
  only complete sets are assignable.
- **Action** — one deployment of a DS to a target. Carries a `status` (the action
  state machine), an `active` flag, and a `forced`/soft indicator. May belong to
  a rollout group. **Invariant: at most one active action per target.**
- **ActionStatus** — an append-only history row (with optional messages) written
  on every device feedback and every server-side transition.

## Rollout entities

- **Rollout** — a staged deployment of a DS to the targets matched by a FIQL
  filter, split into groups, with success/error thresholds.
- **RolloutGroup** — one stage; has its own status and thresholds.
- **RolloutTargetGroup** — the membership join: which targets are in which group
  (a static snapshot taken at creation).

## Target filters

- **TargetFilter** — a saved FIQL query.
- **AutoAssignment** — a FIQL query and distribution set assigned to every
  matching target, with an approval gate and start/pause/resume. A filter's
  auto-assign DS is an auto-assignment linked to it. See
  [auto-assignment](../guides/target-filters.md).

## Seeded types

The initial migration seeds these types. Operators can create, update and
delete their own through the Management API; a type still in use cannot be
deleted.

- Software-module types: `os`, `firmware`, `runtime`, `application`
- Distribution-set types: `os`, `os_app`, `app`

Target types are not seeded. A target type lists the distribution-set types a
target of that type may be assigned.

## Tenancy

raptor is single-tenant: every query-root table carries a `tenant` column
(default `DEFAULT`), but nothing filters on it yet — it exists so real
isolation can land later without a schema migration, not to isolate data
today. The DDI tenant URL segment must match the configured `tenant` (default
`DEFAULT`) or the request is rejected. See
[the design doc](https://github.com/rosterloh/raptor/blob/main/openspec/changes/archive/2026-08-26-multi-tenancy/design.md)
for the full rationale.
