# Spec Delta

## ADDED Requirements

### Requirement: Target health row
The target page SHALL show a Health row under Delivery state with the crash-free hours and crashes on the installed set, named as being on this set, and the age and reason of the last reboot. The hours SHALL be labelled as estimated, as on the set's page. The row SHALL be left out while nothing is counted and there is no report, and SHALL refresh with the page's polling.

#### Scenario: No diagnostics
- **WHEN** a target has no counted time and no reports
- **THEN** the page has no Health row

#### Scenario: After an update
- **WHEN** a device that crashed is updated to another set
- **THEN** the tile shows 0 crashes on this set and how long ago the last crash on any set was
