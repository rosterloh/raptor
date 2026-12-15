# Spec Delta

## MODIFIED Requirements

### Requirement: Tag membership term
On targets and distribution sets, `tag` SHALL test tag membership, accepting only `==`, `!=`, `=in=` and `=out=`. Negation SHALL apply to membership, so `tag!=beta` excludes everything tagged `beta`. `tag.id` SHALL compare the tag id and `tag.name` the name; plain `tag` SHALL mean `tag.name`.

#### Scenario: Negated tag
- **WHEN** a client queries `tag!=beta`
- **THEN** a target tagged both `beta` and `stable` is excluded

#### Scenario: Tag by id
- **WHEN** a client queries `tag.id==11`
- **THEN** the targets carrying tag 11 are returned, whatever its name

## ADDED Requirements

### Requirement: Referenced distribution set terms
A field referencing a distribution set SHALL take a sub-attribute `id`, `name`, `version`, `type`, `type.id`, `type.key` or `type.name`: `assignedDS.` and `installedDS.` on targets, `distributionSet.` on actions and rollouts. Target filters SHALL accept `autoAssignDistributionSet.` with `id`, `name` and `version`. A reference without a sub-attribute, or with an unknown one, SHALL be `400`. These field names SHALL match case-insensitively.

#### Scenario: Sub-attribute required
- **WHEN** a client queries targets with `assignedDS==release`
- **THEN** the response is `400`

#### Scenario: Negation and no set
- **WHEN** a client queries targets with `assignedDS.type!=os`
- **THEN** targets with nothing assigned are included, because `!=` and `=out=` also match an entity with no referenced set

### Requirement: Type term defaults to the key
Distribution sets SHALL accept `type`, `type.id`, `type.key` and `type.name`. Plain `type` SHALL mean `type.key`, also nested under a referenced set.

#### Scenario: Nested type default
- **WHEN** a client queries actions with `distributionSet.type==os`
- **THEN** the result equals `distributionSet.type.key==os`
