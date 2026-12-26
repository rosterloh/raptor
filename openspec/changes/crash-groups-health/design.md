# Design: crash groups and set health

## Decisions

- **10 frames.** An abort or failed assert spends its first 5 or so in libc, so
  fewer would merge unrelated asserts; more would split one bug by caller.
- **Modules by file name**, so `/lib` against `/usr/lib` and A/B slots agree.
  Offsets move between builds, so a bug usually gets a group per release until
  symbolication.
- **Totals are recomputed from `crash_group_target`**, one row per group, target
  and set. Ingest, the sweep and target deletion share that code, and totals
  outlive the reports.
- **Grouping never fails an ingest.** The report is already stored; the sweep
  groups whatever has no group, which also covers reports from before this.
- **Contacts, not heartbeats.** `last_poll_at` is overwritten by each poll, so
  there is no history to compute from: hours accumulate from the upgrade on. A
  gap of up to 3 polling intervals is uptime, a longer one is nothing.
- **The interval is stored when the device is told it**, so other contacts don't
  evaluate the polling rules again.
- **Clock hours.** A crash spoils the device's uptime in that UTC hour, on that
  set. One counter per target and set is enough; there is no row per hour.
- **Fault reboots spoil the hour too**, counted apart from crashes. Otherwise a
  set that only panics would read 100%.
- **Tracking can't hurt a poll.** Its errors are logged, and a poll waits at most
  250 ms for it.
- **Compare-and-swap on `target_uptime.version`.** The transaction starts with
  the conditional write, so concurrent contacts can't credit an interval twice,
  and SQLite never upgrades a read transaction.

## Risks

- One more read and write transaction per poll while diagnostics is on.
- The estimate counts short downtime as uptime and misses long installs. Docs and
  console call it estimated and show since when.
- Each crash recounts its group's rows, one per affected target and set.
