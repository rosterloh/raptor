# Tasks

## 1. Server

- [x] 1.1 Migration and entities: `heartbeat`, `target_uptime.counted` and `measured_until`, `ds_health.measured_ms`
- [x] 1.2 Heartbeat body, validation, repeats and hourly limit
- [x] 1.3 Counting: spans, the switch from and to the estimate, attribution
- [x] 1.4 Failures spoil the interval they fall in, in either order of arrival, or the one the report arrived in if its time is unusable
- [x] 1.5 Retention sweep; deleting a target or set
- [x] 1.6 `HeartbeatRest`, the listing, and `measuredHours`/`estimatedHours`, with round-trip tests

## 2. Tests

- [x] 2.1 `ddi_heartbeats.rs`: switching both ways, repeats, overlaps, races, a day late, a mixed fleet, limits, retention, an unset clock, failures with an unusable time, a day-long heartbeat, `since`, diagnostics off
- [x] 2.2 Migration keeps what was counted, up and down
- [x] 2.3 Suite passes on SQLite and Postgres

## 3. Docs and changelog

- [x] 3.1 DDI, Management API and configuration references, diagnostics guide, `changelog.d/`
