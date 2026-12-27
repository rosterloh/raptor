# Proposal: make diagnostics reports safe to retry and credit the right set

## Why

An agent that spools and retries reports (#265) would make today's inaccuracies
common (#266). A device that loses the `201` sends again, and raptor stores and
counts the report twice. A new image that crashes before it reports success is
blamed on the old set, which is the case a rollout gate must catch. The hourly
limit and an oversized part both answer a bare `429`, so a client can't tell
"later" from "never".

## What Changes

- Optional `report_id` (UUID) in the crash manifest and the reboot body. A repeat
  from the same target returns the first report's id and stores and counts nothing.
- Optional `software_version` in the reboot body, listed as `softwareVersion`.
- Both report types count against whichever of the installed set and the open
  action's set has the reported version, falling back to the installed set.
- `Retry-After` on the hourly-limit `429` only.
- Blob collection skips blobs a running upload is using.

Out of scope: crediting a late crash to the hour it happened in (#269).

## Impact

- `migration` (two nullable columns with unique indexes, one for the version),
  `raptor` (`api::diag`, `domain::diagnostics`, `domain::health`,
  `domain::artifact`, artifact upload), `raptor-api-types`, docs.
- Additive: requests without the new fields give the same results. No change to
  hawkBit wire formats; no new dependency.
- Specs: `diagnostics`, `set-health`, `artifact-storage`. Archive after
  `device-diagnostics` and `crash-groups-health`, which add the first two.
