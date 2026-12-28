# Proposal: accept a stacktrace alongside a core dump

## Why

A crash report takes a core or a stacktrace, not both (#267). A core groups only
by program and signal, so every `SIGSEGV` of one program is one group. A
stacktrace groups properly but leaves nothing to open in `gdb`.
`systemd-coredump` gives a device both, and `raptord` (#265) will send both.

## What Changes

- `POST …/crashes` takes `coredump`, `stacktrace` or both, in any order.
- A report with a stacktrace is grouped by its frames, with or without a core.
- `…/crashes/{id}/attachment` returns the core of a report with both. New
  `…/crashes/{id}/stacktrace`, admin only, returns the stacktrace.
- Crash listings add `stacktraceSize`, `stacktraceSha256` and a `stacktrace` link
  for reports with both. The console offers both downloads.

## Impact

- `migration` (two columns and an index), `raptor` (`api::diag`,
  `api::mgmt::diagnostics`, `domain::diagnostics`, `domain::crash_group`,
  `domain::artifact`), `raptor-api-types`, `raptor-ui`, docs.
- Additive: reports with one attachment are stored, listed, grouped and
  downloaded as before. No change to hawkBit wire formats; no new dependency.
- Specs: `diagnostics`, `crash-groups`. Archive after
  `repeatable-diagnostics-reports`, whose requirements it modifies.
