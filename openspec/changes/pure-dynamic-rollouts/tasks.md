# Tasks

## 1. Server

- [x] 1.1 `create_rollout`: accept `amountGroups: 0` with `dynamic` and a template carrying `targetCount`; skip the empty-match rejection there; `totalTargets` 0 and one dynamic group at order index 0
- [x] 1.2 Reject `amountGroups: 0` without a template (hawkBit's message) and without `targetCount`
- [x] 1.3 Integration tests (sqlite and Postgres): create validation, staging against a filter matching nothing, start then register a device and see it deployed to, `amountGroups >= 1` still rejects an empty match

## 2. Clients

- [x] 2.1 `raptorctl rollout create --groups 0` help text

## 3. Docs and changelog

- [x] 3.1 Rollouts guide, Management API reference, compatibility page, CLI reference; `CHANGELOG.md`
