# Spec Delta

## MODIFIED Requirements

### Requirement: Target health row
The target page SHALL show a Health row under Delivery state with the crash-free hours and crashes on the installed set, named as being on this set, the device's uptime, and the age and reason of the last reboot. The hours SHALL be labelled as estimated only while some of them are estimated, and the tile SHALL say how many hours are measured and how many estimated. The uptime tile SHALL read the device's time since boot from the newest heartbeat, running while the heartbeat is fresh and `last seen up …` once it is more than three hours old, with the heartbeat's age under it, and `—` without a heartbeat carrying an uptime. A heartbeat of another boot than the last reboot report's, received no later than that report, SHALL read `was up …` at any age and say it is from before the last reboot. The row SHALL be left out while nothing is counted and there is no report, and SHALL refresh with the page's polling.

#### Scenario: No diagnostics
- **WHEN** a target has no counted time and no reports
- **THEN** the page has no Health row

#### Scenario: After an update
- **WHEN** a device that crashed is updated to another set
- **THEN** the tile shows 0 crashes on this set and how long ago the last crash on any set was

#### Scenario: Device gone quiet
- **WHEN** the newest heartbeat is more than three hours old
- **THEN** the uptime tile reads `last seen up …` and names the heartbeat's age

#### Scenario: Heartbeat from before a reboot
- **WHEN** the newest heartbeat was written at shutdown, and the next boot's reboot report arrived after it
- **THEN** the uptime tile reads `was up …` and does not run

#### Scenario: Newer boot without a reboot report
- **WHEN** the newest heartbeat is fresh and arrived after the last reboot report, which is for another boot
- **THEN** the uptime tile reads `up …`

#### Scenario: Every hour measured
- **WHEN** every counted hour comes from heartbeats
- **THEN** the percentage has no `~` and the label has no `(estimated)`

## ADDED Requirements

### Requirement: Heartbeat metrics in the console
The target's Diagnostics tab SHALL show a Heartbeats section: one tile per metric seen with its latest value and a small history line, the line breaking where the metric is missing or no heartbeat covers the time rather than drawing at zero or joining across, units only for the metric names raptord documents, and a table of the recent heartbeats, newest first.

#### Scenario: A metric with a gap
- **WHEN** a metric is missing from heartbeats in the middle of the range
- **THEN** its history line breaks at the gap

#### Scenario: Device off for a while
- **WHEN** a heartbeat's interval starts more than five minutes after the previous heartbeat
- **THEN** each metric's history line breaks between the two

#### Scenario: Unknown metric
- **WHEN** a device sends a metric whose name raptord does not document
- **THEN** its value is shown as the number sent, without a unit