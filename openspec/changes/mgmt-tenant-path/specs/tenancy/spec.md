# Spec Delta

## MODIFIED Requirements

### Requirement: Management API has no tenant dimension
The Management API SHALL carry no tenant in its DTOs, and its data SHALL NOT be scoped by tenant, matching hawkBit, where the tenant comes from the authenticated principal. It SHALL be served under `/rest/v1/...` and, as hawkBit 1.2.1 does, under `/{tenant}/rest/v1/...`, where `{tenant}` matches the `tenant` config key case-insensitively; any other tenant segment SHALL get `404`. `_links` in a response SHALL keep the `/{tenant}` prefix, in the configured spelling, when the request used it.

#### Scenario: Listing targets
- **WHEN** an operator lists `/rest/v1/targets`
- **THEN** every target in the database is in scope

#### Scenario: Tenant path
- **WHEN** `tenant = "DEFAULT"` and an operator gets `/default/rest/v1/targets/dev-1`
- **THEN** the target is returned with `_links.self.href` ending `/DEFAULT/rest/v1/targets/dev-1`

#### Scenario: Another tenant
- **WHEN** `tenant = "DEFAULT"` and an operator gets `/other/rest/v1/targets`
- **THEN** the response is `404`
