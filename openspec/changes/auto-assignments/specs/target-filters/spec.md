# Spec Delta

## MODIFIED Requirements

### Requirement: Attaching an auto-assign set
`POST .../autoAssignDS` with `{"id","type"}` (`forced` default, or `soft`) SHALL replace the filter's auto-assignment with a new one named after the filter, using its query, and, when that starts `ready`, immediately assign it to currently matching targets. An incomplete set SHALL be `400`. `GET` SHALL return the linked auto-assignment's set or `204`, and `DELETE` SHALL delete the linked auto-assignment. A filter's `autoAssignDistributionSet` and `autoAssignActionType` SHALL come from its linked auto-assignment.

#### Scenario: Attach
- **WHEN** an operator attaches set 1 to a filter matching 10 idle targets
- **THEN** those 10 targets get actions for set 1

## ADDED Requirements

### Requirement: Filter changes and the linked auto-assignment
Renaming a filter SHALL rename its auto-assignment in place. An update that changes the query SHALL delete the linked auto-assignment and create a new one with the new query and the old one's other fields, in the initial status. An update that leaves the query unchanged SHALL keep the auto-assignment, its id and its status. Deleting a filter SHALL delete its auto-assignment.

#### Scenario: Rename
- **WHEN** an operator renames a filter whose auto-assignment is `paused`
- **THEN** the auto-assignment keeps its id and stays `paused`, with the new name
