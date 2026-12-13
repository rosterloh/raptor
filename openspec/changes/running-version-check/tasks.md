# Tasks

## 1. Docs

- [x] 1.1 Guide `reporting-success.md`: report success after a good boot; RAUC, Zephyr/MCUboot, SWUpdate; linked from the DDI reference and update lifecycle

## 2. Server

- [x] 2.1 `[ddi] version_attribute` (unset = off); blank refused at startup
- [x] 2.2 `domain::version_check`: `compare`, batched `mismatches`, `request_after_success`
- [x] 2.3 DDI: success re-arms `requestAttributes` for a reporting target; `configData` keeps it armed while mismatched, warns and publishes a target event on change
- [x] 2.4 `VersionMismatch` DTO with round-trip test; `versionMismatch` on target list and get
- [x] 2.5 Rollout evaluation: finished + mismatched counts as neither success nor error
- [x] 2.6 Integration tests: match, mismatch, attribute absent, config unset, re-arm, rollout waits / unaffected

## 3. Clients

- [x] 3.1 Console badge on target list and detail
- [x] 3.2 `raptorctl target list/get` and TUI marker, with a `TestBackend` test

## 4. Docs and changelog

- [x] 4.1 Configuration, Management API, rollouts, CLI and console guides; `CHANGELOG.md`
