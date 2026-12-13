# Tasks

## 1. Server

- [x] 1.1 Rewrite `/{tenant}/rest/...` to `/rest/...` before routing when the tenant matches; others fall through to `404`
- [x] 1.2 `MgmtBase` / `TenantPrefix` extractors; every Management API `_links` builder takes its base from them
- [x] 1.3 Integration tests: alias works, wrong tenant `404`, case-insensitive match, `_links` prefix kept, plain `/rest` unchanged, auth and role gate still apply

## 2. Docs

- [x] 2.1 Management API reference and `tenant` config key; `CHANGELOG.md` Added bullet
