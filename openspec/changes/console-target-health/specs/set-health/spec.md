# Spec Delta

## ADDED Requirements

### Requirement: Target health endpoint
`GET /rest/v1/targets/{cid}/health` SHALL return, to every role, the crash count, abnormal reboots and hours of the target on its installed set, with the names and meaning they have in a set's health. They SHALL be zero without an installed set. It SHALL also return the last reboot report and the time of the last crash report raptor received from the target on any set, each omitted when there is none. An unknown target SHALL be answered `404`.

#### Scenario: Set change
- **WHEN** a target that crashed on set A has set B installed
- **THEN** the crash count is 0 and the time of the latest crash is still returned

#### Scenario: Expired reports
- **WHEN** retention has deleted the target's only crash report
- **THEN** the crash count is 1 and there is no latest crash

#### Scenario: No installed set
- **WHEN** a target with no installed set reports a reboot
- **THEN** the counts are 0, `since` is omitted and the reboot is returned
