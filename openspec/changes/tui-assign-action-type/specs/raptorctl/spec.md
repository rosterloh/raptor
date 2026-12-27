# Spec Delta

## ADDED Requirements

### Requirement: Action type in the assign picker
The assign picker of `raptorctl tui` SHALL name the target and the action type in its title, shortening the target when both do not fit and never the type. `Tab` SHALL cycle the type through `forced`, `soft` and `downloadonly`; each opening SHALL start at `forced`. `Enter` SHALL assign with the shown type without a confirmation.

#### Scenario: Default
- **WHEN** the operator opens the picker and presses `Enter`
- **THEN** the set is assigned as `forced`

#### Scenario: Soft assignment
- **WHEN** the operator presses `Tab` once and then `Enter`
- **THEN** the set is assigned as `soft`

#### Scenario: Long controller ID
- **WHEN** the picker opens at 80x24 for a target whose ID does not fit the title
- **THEN** the ID is shortened and the whole action type is visible
