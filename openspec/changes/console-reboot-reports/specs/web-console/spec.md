# Spec Delta

## ADDED Requirements

### Requirement: Reboot reports
The target page SHALL have a Diagnostics tab with the target's crash reports and its reboot reports. Reboots SHALL be paged in the order raptor received them, the latest first, each with when it was received, its reason in words, the device's time and the boot ID. A reboot the server calls `abnormal` SHALL carry a badge with that word. Both lists SHALL refresh with the page's polling.

#### Scenario: Watchdog loop
- **WHEN** a device keeps reporting `hardware_watchdog` reboots while its page is open
- **THEN** new rows appear without a reload, reading "hardware watchdog" with an "abnormal" badge

#### Scenario: Device clock not set
- **WHEN** the latest reboot has a device time in 1970
- **THEN** it is still listed first

#### Scenario: Read-only user
- **WHEN** a `read_only` user opens the tab
- **THEN** the reboots are listed as for an admin
