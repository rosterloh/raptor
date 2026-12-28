# Design: a core and a stacktrace in one report

## Decisions

- **The attachment stays what `/attachment` returns.** The existing columns hold
  the core, or the stacktrace of a report without one. New `stacktrace_sha256`
  and `stacktrace_size` are set only next to a core. Rows from before need no
  conversion, and single-attachment reports keep their JSON.
- **`/stacktrace` answers for every report that has one**, also when it is the
  attachment, so a client need not know which way it was sent. The link and the
  size are listed only for reports with both, to leave the others unchanged.
- **`max_attachment_size` applies to each part**, and the request limit leaves room
  for two. If either part is too large the whole report is refused: a `429`
  without `Retry-After` already means "drop it", and storing half would need a new
  kind of answer. A device can send the other part alone, even under the same
  `report_id`, since nothing was stored.
- **An unusable stacktrace** next to a core falls back to program and signal, as
  it does alone.
- **A repeat is compared part by part.** The order of the parts does not matter; a
  missing or different one logs the reused-id warning.

## Risks

- A core sent first, and then again with its stacktrace under the same
  `report_id`, is a repeat, so the stacktrace is dropped (with a warning).
