# Proposal: crash groups and crash-free hours per distribution set

## Why

raptor stores raw crash and reboot reports (#191) but does not answer the
questions operators have: which crashes are the same one, and does this release
crash more than the last (#192, part of #188).

## What Changes

- Each crash report gets a signature (program, signal, top 10 frames as module +
  offset) and joins a `crash_group`. Without usable frames, which includes every
  core dump, the signature is program + signal.
- A documented, optional frame format for `stacktrace`. Any JSON object is still
  accepted.
- `GET /rest/v1/crashgroups`, `/crashgroups/{id}` and `/crashgroups/{id}/crashes`.
- Uptime per target and set, estimated from when devices contact raptor, and
  `GET /rest/v1/distributionsets/{id}/health`.
- `CrashReportRest` gains optional `controllerId` and `crashGroupId`.
- Console: a crash-groups page, a target "Crashes" tab, set health.

Out of scope: symbolication, the rollout health gate, time-windowed health,
`raptorctl`.

## Impact

- `migration`, `raptor` (`domain::crash_group`, `domain::health`,
  `api::mgmt::crash_groups`, the DDI poll), `raptor-api-types`, `raptor-ui`, docs.
- No change to hawkBit DDI or Management API wire formats; no new dependency.
- With `[diagnostics]` off, polls do no extra database work.
- Specs: new `crash-groups` and `set-health`.
