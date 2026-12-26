# Spec Delta

## ADDED Requirements

### Requirement: Crash signature
Every crash report SHALL be filed under a group identified by its program, its signal and the top 10 frames of the crashed thread as module + offset. Programs and modules SHALL compare by file name. Load addresses SHALL NOT affect the signature.

#### Scenario: Different load address
- **WHEN** the same crash is reported twice with its modules loaded at different addresses
- **THEN** both reports are in one group

#### Scenario: Different top frame
- **WHEN** two crashes differ only in their top frame
- **THEN** they are in different groups

### Requirement: Fallback signature
A report without usable frames SHALL be grouped by program and signal. That SHALL include every core dump, and any stacktrace over 1 MiB or not in the documented shape. Such a stacktrace SHALL still be accepted.

#### Scenario: Core dumps
- **WHEN** two cores of the same program and signal are posted
- **THEN** both are in one group titled with the program and signal

### Requirement: Grouping never loses a report
A failure to group SHALL NOT fail the ingest. The retention sweep SHALL group every report that has no group, including those stored before grouping existed.

#### Scenario: Earlier reports
- **WHEN** the sweep runs with ungrouped reports stored
- **THEN** each is grouped once, and one with an unreadable attachment does not stop the others

### Requirement: Group totals
A group SHALL carry its count, affected targets, affected sets, and first and last seen by raptor's clock. The totals SHALL outlive deleted reports. A group last seen more than `retention_days` ago SHALL be deleted. Deleting a target SHALL remove its share, and a group left with no crashes.

#### Scenario: Reports expire before the group
- **WHEN** one of a group's two reports has expired
- **THEN** the group still counts 2 and lists 1 report

#### Scenario: Crash returns
- **WHEN** a crash is reported again after its group expired
- **THEN** a new group starts with a count of 1

### Requirement: Listing crash groups
`GET /rest/v1/crashgroups`, `/crashgroups/{id}` and `/crashgroups/{id}/crashes` SHALL be readable by every role, whether or not `[diagnostics]` is enabled. The list SHALL use hawkBit's paging envelope, with `sort` and FIQL `q`, last seen first by default.

#### Scenario: Most frequent on one set
- **WHEN** an operator lists groups with `q=distributionSetId==7&sort=count:DESC`
- **THEN** only groups with a crash on set 7 are returned, the most frequent first
