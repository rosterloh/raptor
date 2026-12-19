# Proposal: pure dynamic rollouts

## Why

Dynamic rollouts (#18) always split the targets matching at creation into one
or more static groups, and reject a filter that matches nothing. hawkBit also
accepts `amountGroups: 0` with a `dynamicGroupTemplate`: a rollout with no
static groups that can be staged before any matching device exists, and that
devices join as they register (#147).

## What Changes

- `amountGroups: 0` is accepted when `dynamic: true` and a
  `dynamicGroupTemplate` with a `targetCount` are given. The rollout starts with
  `totalTargets: 0` and a single dynamic group, `group-1<nameSuffix>`, at order
  index 0; the "matches no targets" rejection is skipped on this path only.
- `amountGroups: 0` without a template is `400` with hawkBit's message ("When
  amount of groups is 0, the rollouts shall be dynamic and a dynamic group
  template must be provided"); with a template but no `dynamic`, the existing
  `400` applies.
- On this path a template without `targetCount` is `400`: there is no static
  group to take the capacity from. hawkBit has no defined behaviour here (a
  missing count fails with a `500`), so this is a deliberate difference.
- Starting it runs the empty dynamic group; the evaluator's existing fill loop
  absorbs and deploys to matching devices from then on.
- Rollouts with `amountGroups >= 1` are unchanged, dynamic or not.

## Impact

- `raptor` (`domain::rollout::create_rollout`), `raptorctl rollout create` help
  text, docs, `CHANGELOG.md`. No schema or wire-format change; existing configs
  keep working.
- Specs: `rollouts`.
