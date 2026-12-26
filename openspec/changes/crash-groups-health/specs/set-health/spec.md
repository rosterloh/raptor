# Spec Delta

## ADDED Requirements

### Requirement: Uptime from device contacts
While `[diagnostics]` is enabled, the time between two contacts of a target SHALL count as uptime of its installed set if it is at most 3 of the polling intervals it was told, and SHALL count as nothing otherwise. Contacts are polls, attribute uploads, crash and reboot reports, and the feedback that marks a set installed.

#### Scenario: Offline device
- **WHEN** a device told to poll every 5 minutes polls after 14 minutes and then after 16
- **THEN** 14 minutes are credited

#### Scenario: Set change
- **WHEN** a device reports a new set installed
- **THEN** the time up to that report counts for the old set and the time after it for the new one

### Requirement: Crash-free hours
Uptime in a UTC clock hour in which the device reported a crash, or a reboot for a fault (`hardware_watchdog`, `software_watchdog`, `kernel_panic`, `assertion`, `cpu_fault`, `memory_fault`, `clock_fault`, `security_fault`), SHALL NOT be crash-free. Such reboots SHALL be counted apart from crashes.

#### Scenario: Crash and panic in one hour
- **WHEN** a device reports a crash and then a `kernel_panic` reboot in the same hour
- **THEN** that hour's uptime is taken off once, with one crash and one abnormal reboot counted

### Requirement: Tracking does not affect polls
A failed or slow uptime write SHALL be logged and SHALL NOT change or noticeably delay the response. While `[diagnostics]` is off, a poll SHALL NOT run any query for it. Simultaneous contacts SHALL credit an interval once.

#### Scenario: Tracking fails
- **WHEN** the tracking write fails during a poll
- **THEN** the poll is answered as usual

#### Scenario: Two polls at once
- **WHEN** two polls of one device arrive 10 minutes after its last contact
- **THEN** 10 minutes are credited, not 20

### Requirement: Set health endpoint
`GET /rest/v1/distributionsets/{id}/health` SHALL return the crash count, abnormal reboots, affected targets, operational and crash-free hours, and when counting began, to every role. The percentage SHALL be omitted while there is no uptime. The console SHALL label the figure as estimated and show when counting began.

#### Scenario: No uptime yet
- **WHEN** no device has run the set since tracking began
- **THEN** the response has no `crashFreePercent`
