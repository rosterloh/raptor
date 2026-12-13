# Spec Delta

## MODIFIED Requirements

### Requirement: Threshold evaluation
A background evaluator, every `rollout_eval_interval_secs` (default 5), SHALL finish a running group and schedule the next once its success threshold is met, and pause the group and rollout once its error threshold is reached. The rollout SHALL finish when its last group finishes. A finished action whose target still has that action's set installed and is version-mismatched SHALL count toward neither threshold.

#### Scenario: Error threshold
- **WHEN** group 1's error percentage reaches its threshold
- **THEN** the group and rollout are `paused`

#### Scenario: Unconfirmed install
- **WHEN** a group's only target reported success but reports the previous version in `version_attribute`
- **THEN** the group stays `running` until the target reports the set's version
