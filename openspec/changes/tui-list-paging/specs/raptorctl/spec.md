# Spec Delta

## ADDED Requirements

### Requirement: Long lists in the terminal UI
`raptorctl tui` SHALL list sets and rollouts newest first and targets by controller ID, and SHALL show the total beside the number loaded when more exist. Selecting the last loaded target SHALL load more. Loading more and refreshing SHALL keep the selected target and every target loaded so far. `raptorctl rollout list` SHALL stay oldest first.

#### Scenario: More targets than one page
- **WHEN** there are 250 targets and the operator presses `G`
- **THEN** the title changes from `Targets (200 of 250)` to `Targets (250)`, the 200th target stays selected, and later refreshes keep all 250

#### Scenario: New rollout
- **WHEN** there are 60 rollouts
- **THEN** the newest is listed first and the title reads `Rollouts (50 of 60)`

### Requirement: Filtering sets in the assign picker
The assign picker in `raptorctl tui` SHALL search all sets on the server for names and versions containing the typed text, once typing pauses, and SHALL take every character literally. It SHALL show that a search is running or has failed, and SHALL ignore replies to an earlier filter. A reply SHALL NOT move the highlight off a set that is still listed.

#### Scenario: Older set by version
- **WHEN** there are 210 sets and the operator types the version of the oldest
- **THEN** that set is listed and `Enter` assigns it

#### Scenario: Special characters
- **WHEN** the operator types `a*b`
- **THEN** only sets with `a*b` in their name or version are listed
