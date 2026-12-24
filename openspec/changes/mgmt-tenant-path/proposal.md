# Proposal: serve the Management API under `/{tenant}/rest`

## Why

hawkBit 1.2.1 (eclipse-hawkbit/hawkbit#3508) serves the Management API under
`/{tenant}/rest/**` and deprecates plain `/rest/**`. raptor only serves
`/rest/v1/...`, so a client or tool that moves to the tenant path gets `404`
(#243).

## What Changes

- `/{tenant}/rest/v1/...` is an alias of `/rest/v1/...`. `{tenant}` is matched
  against the `tenant` config key case-insensitively, as DDI does; any other
  value gets `404`.
- `_links` in responses to an aliased request carry the `/{tenant}` prefix
  (the configured spelling, as DDI links do); plain `/rest` responses are
  unchanged.
- Auth, the role gate, metrics route labels and the write audit log see the
  canonical `/rest/...` path.

Out of scope: the `tenant\user` Basic-auth username, which hawkBit also
deprecated in 1.2.1 and raptor never supported.

## Impact

- `raptor/src/app.rs` (rewrite before routing) and `raptor/src/api/mgmt/`
  (link base extractors). No config, schema or DTO change.
- Spec: `tenancy` (Management API has no tenant dimension).
