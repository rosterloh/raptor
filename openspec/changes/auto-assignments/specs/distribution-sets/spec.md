# Spec Delta

## MODIFIED Requirements

### Requirement: Invalidation
`POST .../invalidate` SHALL mark the set `valid: false`, block new assignments and rollouts of it, and delete auto-assignments using it. `actionCancelationType` (`none` default, `soft`, `force`) SHALL control in-flight actions, and `cancelRollouts` SHALL stop its rollouts. Invalidation SHALL not be undoable.

#### Scenario: Auto-assignment removed
- **WHEN** an operator invalidates a set a filter auto-assigns
- **THEN** the filter's `autoAssignDistributionSet` is empty and the auto-assignment is gone

#### Scenario: Second invalidation
- **WHEN** an operator invalidates an already invalid set
- **THEN** the response is `409`

#### Scenario: Bad cancelation type
- **WHEN** `actionCancelationType` is `bogus`
- **THEN** the response is `400`
