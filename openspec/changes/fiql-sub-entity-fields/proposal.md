# Proposal: FIQL sub-entity fields

## Why

hawkBit 1.2.0 added `id` sub-attributes to FIQL sub-entity fields
(eclipse-hawkbit/hawkbit#3449, implementing #2979), so a filter or rollout can
select by a tag id that survives a rename. raptor knows `tag` by name only and
none of the distribution-set reference fields (#213).

## What Changes

- `tag.id` and `tag.name` on targets and distribution sets; plain `tag` stays
  the name.
- Distribution set `type`, `type.id`, `type.key`, `type.name`; plain `type`
  is the key.
- A referenced set by `id`, `name`, `version` and its `type` fields:
  `assignedDS.`/`installedDS.` on targets (and so in target filters, rollout
  target queries, statistics and polling overrides), `distributionSet.` on
  actions and rollouts. Nested `type` resolves to `type.key`, so
  `distributionSet.type==os` is `distributionSet.type.key==os`.
- `autoAssignDistributionSet.` `id`/`name`/`version` on target filters.
- Sub-entity field names match case-insensitively, as in hawkBit. `!=` and
  `=out=` on a referenced set also match a null reference, as hawkBit's left
  join does.

## Impact

- `raptor` (`api::mgmt` tags, distribution sets, targets, actions, rollouts,
  target filters), docs, `CHANGELOG.md`. No schema or wire-format change.
- Specs: `mgmt-api-conventions`.
