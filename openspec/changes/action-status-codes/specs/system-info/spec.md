# Spec Delta

## MODIFIED Requirements

### Requirement: Tenant configuration is read-only
`GET /rest/v1/system/configs` SHALL report hawkBit keys derived from the config file, including `pollingTime`, `authentication.gatewaytoken.enabled`, `authentication.targettoken.enabled`, `authentication.header.enabled`, `authentication.header.authority`, `user.confirmation.flow.enabled`, `rollout.approval.enabled`, the cleanup keys, `multi.assignments.enabled` (false) and the nine `action.status.code.*` keys (`null` when unset). Each SHALL be marked global. Writes to a key SHALL be `403`.

#### Scenario: Write attempt
- **WHEN** a client PUTs `/rest/v1/system/configs/pollingTime`
- **THEN** the response is `403`

#### Scenario: Certificate auth reported
- **WHEN** `[ddi.header_auth]` is enabled with `trusted_authorities = ["a1", "b2"]`
- **THEN** `authentication.header.enabled` is `true` and `authentication.header.authority` is `a1,b2`

#### Scenario: Status code key reported
- **WHEN** `[action_status_codes] canceled = 900` is set
- **THEN** `action.status.code.canceled` is `900` and `action.status.code.assigned` is `null`
