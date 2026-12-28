# Spec Delta

## MODIFIED Requirements

### Requirement: Fallback signature
A report without usable frames SHALL be grouped by program and signal. That SHALL include every core dump sent without a stacktrace, and any stacktrace over 1 MiB or not in the documented shape. Such a stacktrace SHALL still be accepted.

#### Scenario: Core dumps
- **WHEN** two cores of the same program and signal are posted without stacktraces
- **THEN** both are in one group titled with the program and signal

#### Scenario: Core with a stacktrace
- **WHEN** a core is posted with a stacktrace whose frames match an earlier stacktrace-only report of the same program and signal
- **THEN** both reports are in one group
