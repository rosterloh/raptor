# Proposal: action status code catalogue

## Why

Devices report a numeric `status.code` on feedback (#216), but nothing says
what a code means. hawkBit 1.2.1 added a per-tenant catalogue that names codes
and gives them a severity, a list of codes reported but not catalogued, and
optional tenant settings so the server puts codes on the statuses it writes
itself (eclipse-hawkbit/hawkbit#3480, #3513). Tracks #217.

## What Changes

- `/rest/v1/action-status-codes`: paged list (`q`, `offset`, `limit`, `sort`
  on `code`, `name`, `severity`; default sort `code:ASC`), `GET`/`PUT`/`DELETE`
  by id, `POST` one entry, and `GET /undocumented` (distinct reported codes with
  no catalogue entry, ascending). Bodies match hawkBit's `MgmtActionStatusCode`,
  `MgmtActionStatusCodeRequestBodyPost`/`Put` and
  `MgmtUndocumentedActionStatusCode`. Unknown codes are still accepted on
  feedback; catalogue and statuses are linked by value only.
- New table `action_status_code` (tenant, code unique per tenant, name,
  description, severity stored as 0-4 so sorting follows the level).
- Opt-in `[action_status_codes]` in `raptor.toml`: `assigned`,
  `offline_assigned`, `skipped`, `retrieved`, `download`,
  `auto_confirmation`, `wait_for_confirmation`, `canceling`, `canceled`.
  Reported on `/rest/v1/system/configs` as `action.status.code.*` (`null`
  when unset).
- The server writes a configured code on its own statuses and as the action's
  `lastStatusCode`. `download` goes on the status only.
- Deliberate difference from hawkBit: raptor writes no `retrieved` or
  `download` status rows today, and only does when that code is configured,
  so an existing setup's history is unchanged. Range requests write nothing.
  raptor has no offline assignment and creates no skipped rollout actions, so
  `offline_assigned` and `skipped` are accepted and reported but never written.

## Impact

- `migration`, `raptor` (config, entity, `domain::deployment` and its callers,
  DDI deployment/cancel/artifact handlers, new mgmt module, system configs),
  `raptor-api-types`, docs, `CHANGELOG.md`.
- Specs: new `action-status-codes`; `system-info`.
