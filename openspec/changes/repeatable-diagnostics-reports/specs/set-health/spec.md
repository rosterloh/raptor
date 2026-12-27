# Spec Delta

## ADDED Requirements

### Requirement: Failures on a set not yet installed
A crash or fault reboot that counts against a set other than the installed one SHALL add to that set's crash or abnormal-reboot count. The installed set's uptime SHALL carry on as with any other contact, and its hour SHALL stay crash-free.

#### Scenario: New image crashes before reporting success
- **WHEN** a device polled 10 minutes ago on its installed set and reports a crash naming the pending set's version
- **THEN** the pending set has one crash, and the installed set has 10 more crash-free minutes and no crash
