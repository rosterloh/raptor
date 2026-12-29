# Spec Delta

## ADDED Requirements

### Requirement: Crash details
The crash table SHALL show each report's signal, by name where known, and the uptime at the crash. Each report SHALL open to its device time, boot ID, build IDs and attachment sizes. For admins an open report SHALL also show the crashed thread's frames as module and offset, and the log. The console SHALL request the stacktrace and the log only when a report is opened, only for admins, and SHALL render them as text only.

#### Scenario: Core and stacktrace
- **WHEN** an admin opens a report that has a 20 MiB core and a 4 KiB stacktrace
- **THEN** the frames are shown and the core is not requested

#### Scenario: Large or unknown stacktrace
- **WHEN** an admin opens a report whose stacktrace is over 1 MiB or has no documented frames
- **THEN** the console says to download it, and requests the large one only through the download link

#### Scenario: Read-only user
- **WHEN** a `read_only` user opens a report
- **THEN** its details are shown, and neither the stacktrace nor the log is requested

#### Scenario: Markup in a log
- **WHEN** a log contains HTML
- **THEN** it is displayed as typed and nothing in it runs
