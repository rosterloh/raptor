# Spec Delta

## ADDED Requirements

### Requirement: Abnormal reboots are marked
Each entry of `GET /rest/v1/targets/{id}/reboots` SHALL have a boolean `abnormal`, `true` exactly when its `reason` is one that counts as an abnormal reboot in a set's health.

#### Scenario: Fault and normal reason
- **WHEN** a device reported a `power_on` and a `kernel_panic` reboot
- **THEN** `abnormal` is `false` on the first and `true` on the second
