# Spec Delta

## ADDED Requirements

### Requirement: Uptime from heartbeats
A heartbeat's interval SHALL count as uptime of the installed set, the open action's set or a set the target ran before, whichever is first to have its `software_version`, and otherwise of the installed set. It SHALL end at the heartbeat's `time` or on arrival, whichever is earlier. An interval that started more than 30 days ago SHALL count for nothing and SHALL leave the target on the estimate.

#### Scenario: A day late
- **WHEN** a device offline for a day is updated from 1.0 to 2.0 and then sends 24 hourly heartbeats naming 1.0
- **THEN** 24 hours are added to the 1.0 set

#### Scenario: Clock not set
- **WHEN** a heartbeat has a `time` in 1970
- **THEN** it is stored, no uptime is added, and the target's polls go on counting

### Requirement: No time counts twice
For each target, a moment on raptor's clock SHALL count as uptime at most once, across contacts and heartbeats, whatever order they arrive in and also when they arrive at once. Only the part of a heartbeat's interval that was not counted before SHALL be added, also after the earlier heartbeat has been deleted.

#### Scenario: From polls to heartbeats
- **WHEN** a target polled for 30 minutes and its first heartbeat covers the last 60
- **THEN** the total is 60 minutes, 30 measured and 30 estimated

#### Scenario: Overlapping heartbeats
- **WHEN** two heartbeats with different ids cover the same hour
- **THEN** one hour is counted

#### Scenario: Held up while polls went on
- **WHEN** polls count again after missed heartbeats, and those then arrive
- **THEN** they add only the time the polls did not count

### Requirement: Heartbeats that were not crash-free
A heartbeat's interval SHALL NOT be crash-free if its `crashes` is not `0`, or if the device reported a crash or a fault reboot with a `time` in the interval, whether that report arrives before or after. `crashes` SHALL NOT add to the crash count.

#### Scenario: Late crash
- **WHEN** a crash from the interval before last arrives after both heartbeats
- **THEN** only the interval it happened in stops being crash-free

### Requirement: Failures with an unusable time
A crash or fault reboot whose `time` is in no interval that counted SHALL spoil the first interval to end after its report arrived, on raptor's clock, if the report arrived in it or up to 5 minutes before it. Once a heartbeat that has the `time` in its interval counts, the failure SHALL spoil that one and no longer the one it arrived in.

#### Scenario: Failure before the clock is set
- **WHEN** a device that sends heartbeats reports a watchdog reset with a `time` in 1970 or two days ago, for which there is no heartbeat, and sends its next two heartbeats
- **THEN** only the interval in which the report arrived is not crash-free

#### Scenario: Crash before its heartbeat
- **WHEN** a late crash arrives, then the heartbeat for the current hour, and then the held-up one for the hour of the crash
- **THEN** only the hour of the crash is not crash-free

## MODIFIED Requirements

### Requirement: Uptime from device contacts
While `[diagnostics]` is enabled, the time between two contacts of a target SHALL count as uptime of its installed set if it is at most 3 of the polling intervals it was told, and SHALL count as nothing otherwise. Contacts are polls, attribute uploads, crash and reboot reports, and the feedback that marks a set installed. Contacts SHALL count for nothing from a target's heartbeat until 3 intervals after it arrived, where an interval is the heartbeat's duration but at least 1 hour and at most 4.

#### Scenario: Offline device
- **WHEN** a device told to poll every 5 minutes polls after 14 minutes and then after 16
- **THEN** 14 minutes are credited

#### Scenario: Set change
- **WHEN** a device reports a new set installed
- **THEN** the time up to that report counts for the old set and the time after it for the new one

#### Scenario: Agent removed
- **WHEN** a device that sent hourly heartbeats stops, and goes on polling
- **THEN** its polls count again 3 hours after the last heartbeat arrived

#### Scenario: Agent removed after a long heartbeat
- **WHEN** a device sends one heartbeat of 24 hours and from then on only polls
- **THEN** its polls count again 12 hours after the heartbeat arrived

### Requirement: Set health endpoint
`GET /rest/v1/distributionsets/{id}/health` SHALL return the crash count, abnormal reboots, affected targets, operational and crash-free hours, how many of the operational hours are measured by heartbeats and how many estimated from contacts, and the start of the earliest time counted, to every role. The percentage SHALL be omitted while there is no uptime. The console SHALL label the figure as estimated and show when counting began.

#### Scenario: No uptime yet
- **WHEN** no device has run the set since tracking began
- **THEN** the response has no `crashFreePercent`

#### Scenario: Mixed fleet
- **WHEN** one target on the set sent heartbeats for 2 hours and another polled for 1
- **THEN** the response has 3 operational, 2 measured and 1 estimated hours

#### Scenario: Heartbeats from before the first poll
- **WHEN** a target polls first and then sends its heartbeats of the past week
- **THEN** `since` is the start of the earliest of them
