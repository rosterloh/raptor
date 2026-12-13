# Proposal: check the running version a device reports

## Why

A controller that posts `closed`/`success` as soon as the image is written,
before it reboots, makes raptor record the target as `in_sync` with the new set
installed, and lets a rollout group advance on it. An A/B device that then
falls back to its old slot still shows as updated (#219, upstream
eclipse-hawkbit/hawkbit#3185, rauc/rauc-hawkbit-updater#161). raptor, like
hawkBit, takes the report at its word.

## What Changes

- Docs: a guide saying when a client should report success (after a good boot
  into the new slot), with RAUC, Zephyr/MCUboot and SWUpdate notes.
- Opt-in `[ddi] version_attribute = "<key>"`. Unset (the default) changes
  nothing.
- With it set, a target whose `configData` value for that key differs (exact,
  trimmed) from its installed set's `version` is mismatched. Computed on read;
  no schema change. A target without the attribute is never mismatched.
- A successful action re-arms `requestAttributes` for a target that has
  reported the attribute; a `configData` upload leaves it armed while the
  value still mismatches, so the post-reboot report is the one that counts.
- Target list and get add `versionMismatch {reported, expected}`, omitted
  otherwise. `updateStatus` keeps hawkBit's values. The console shows a badge,
  `raptorctl` a `≠ reports <version>` marker; a new mismatch logs a warning.
- Rollout evaluation counts a finished action on a mismatched target as
  neither success nor error, so its group waits.

## Impact

- `raptor` (config, `domain::version_check`, DDI `configData` and feedback,
  rollout evaluation, target endpoints), `raptor-api-types`
  (`VersionMismatch`), `raptor-ui`, `raptor-cli`, docs, `CHANGELOG.md`.
- Specs: `targets`, `ddi-polling`, `rollouts`.
