# Design: repeatable diagnostics reports

## Decisions

- **The database decides what is a repeat.** A unique index on
  `(tenant, target_id, report_id)` lets one of several parallel inserts win; the
  others read the winner's row. SQLite and Postgres both allow repeated NULLs, so
  reports without an id are unaffected. Only the insert that wins groups the
  crash and touches set health.
- **A repeat is answered like the first report**, `201` with the first id, so a
  client needs no special case. It takes no place in the hourly limit, and is
  recognised at the limit too if the manifest is the first part: over the limit
  raptor reads only that far unless it is a repeat. The rest of a repeat is read
  and hashed but not stored, because many clients look for the answer only after
  sending everything.
- **A repeat with other content** still gets the first answer. The warning
  carries `report_id`, the first report's `id` and the controller id.
- **Which set**: versions compare ignoring surrounding whitespace, as the
  running-version check (#219) does. Equal versions go to the installed set. The
  target and its open action are read when the report is recorded, not when the
  upload starts, as the device may report success meanwhile.
- **A failure on the pending set only counts.** `target_uptime` is the installed
  set's clock, so the report advances it like a poll and does not mark its hour.
- **`Retry-After`** is when the `max_crashes_per_hour`th newest report turns an
  hour old.
- **Blob claims.** Collecting a blob counts its references and then deletes it.
  An upload that has stored or matched a blob but not written its row is not
  counted, so cleaning up a dropped upload could delete the core its retry had
  just matched. Uploads now claim a blob before committing it:
  - Everything that deletes blobs goes through `gc_blob`: rejected crash uploads,
    the diagnostics sweep, release retention, and target, module and artifact
    deletion. It skips a claimed blob, and holds a lock from count to delete that
    a new claim also takes.
  - Everything that adds blobs claims them: crash uploads and artifact uploads,
    which share the store. The signing-key upload only spools, and
    `backfill_fs_to_s3` only copies.
  - A claim ends on `Drop`, so also when an upload fails, is cancelled or panics,
    and collects the blob then if nothing references it.
  - Claims are in memory. That is enough because raptor is one process per
    database: "raptor is one process" (`docs/src/introduction.md`), "Run one raptor
    instance per fleet" (`docs/src/faq.md`), and sessions and live events already
    rely on it (non-goals of the `auth-users-oidc-mtls` and `live-events` designs).

## Risks

- A pending set installed later in the clock hour it crashed in shows the rest of
  that hour as crash-free, though its crash count is right. Left to #269.
- An id is known only while its report is kept; a retry after retention deleted it
  is a new report.
- If raptor dies between storing a report and counting it, a repeat does not count
  it either. Grouping is retried by the sweep; the health count is lost, as before.
