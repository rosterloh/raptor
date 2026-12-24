# Design: device diagnostics, phase 1

## Decisions

- **Prefix** `/{tenant}/diag/v1/{controllerId}/…`, outside hawkBit's
  `controller/v1` namespace (owner decision). `ddi_auth` reads only the
  `tenant` and `controllerId` path parameters, so it applies unchanged.
- **The reporter must be a known target.** An unknown `controllerId` is `404`
  (`401` with a target token); a report never registers a target and does not
  count as a poll.
- **The part name selects the attachment type**: `coredump` or `stacktrace`.
  Only the first bytes are checked (gzip magic, `{`); the content is otherwise
  opaque until grouping and symbolication need it.
- **The log tail is a second blob**, with its own download endpoint, rather
  than text in the database.
- **Downloads are admin only.** A core can contain the device's security
  token, which `read_only` may not see. Both lists stay readable.
- **Limits**: both breaches are `429` through `AppError::QuotaExceeded`. The
  hourly count is checked before the body is read, so an over-limit device
  costs no disk, and again before the insert, so parallel uploads can't all
  slip past the first check. Reboots have no limit and are not de-duplicated
  (#188: "always accepted").
- **A crash is received in its own task.** A device that hangs up cancels the
  handler; a blob stored by then would have no row, so no limit or retention
  would count it.
- **Receive time, not device time**, drives the limit and age retention: a
  device without an RTC reports 1970. The device's `time` is stored as given.
- **`max_total_bytes` is fleet-wide**, oldest report first. It sums report
  sizes, so a blob shared by two reports counts twice.
- **`ds_id` is the target's installed set at receive time.** Deleting a set
  clears it; `software_version` from the manifest stays.
- **No foreign key on `ds_id`**, like `target.installed_ds_id`; deleting a
  set clears the column in the same transaction.

## Risks

- A noisy device can push out other devices' reports under `max_total_bytes`;
  the hourly limit bounds how fast.
- A crash between booting a new image and reporting success is attributed to
  the previously installed set. `software_version` disambiguates.
- Blob collection can race an upload of identical bytes between the store and
  the row insert. This window already exists for artifacts.
