# Spec Delta

## ADDED Requirements

### Requirement: Pure dynamic rollouts
A rollout created with `amountGroups: 0`, `dynamic: true` and a `dynamicGroupTemplate` carrying a `targetCount` SHALL be created even when its filter matches no targets, with `totalTargets` 0 and a single dynamic group `group-1<nameSuffix>` as its first group. It SHALL otherwise behave as a dynamic rollout.

#### Scenario: Staged before any device exists
- **WHEN** a rollout with `amountGroups: 0`, `dynamic: true` and a template with `targetCount` 20 is created against a filter matching no targets
- **THEN** it is created with `totalTargets` 0 and one dynamic group

#### Scenario: Device registers after start
- **WHEN** that rollout is started and a matching device then registers
- **THEN** the next evaluation absorbs the device into the dynamic group and deploys to it

### Requirement: Pure dynamic validation
`amountGroups: 0` without a `dynamicGroupTemplate` SHALL be `400` with the message "When amount of groups is 0, the rollouts shall be dynamic and a dynamic group template must be provided". With a template but no `targetCount` it SHALL be `400`. With `amountGroups` of 1 or more, a filter matching no targets SHALL still be `400`.

#### Scenario: No template
- **WHEN** a rollout is created with `amountGroups: 0` and no `dynamicGroupTemplate`
- **THEN** the response is `400` with hawkBit's message

#### Scenario: Static rollout against no targets
- **WHEN** a rollout with `amountGroups: 1` is created against a filter matching no targets
- **THEN** the response is `400`
