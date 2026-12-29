# Design: raptord spool and uploader

## Decisions

- **A report is a directory.** `tmp/<uuid>/` is filled and synced, then renamed to
  `reports/<sequence>-<kind>-<uuid>/`. The rename is atomic, so a report is whole
  or absent, whatever its number of files. What is left in `tmp/` is deleted at
  start. Deleting a report renames it back to `tmp/` first, for the same reason.
- **The report id is fixed when the report is written**, so every retry, also
  after a restart, repeats it. A device that lost the `201` is counted once.
- **Reports are sent and evicted whole.** The server ignores a part added on a
  later attempt, so a report always goes with the same parts, and eviction never
  takes only the core out of one.
- **Order comes from the sequence number, not the clock**, which may be wrong on a
  device without an RTC until the network is up.
- **Age is enforced only after a failed attempt.** When the clock jumps forward as
  the network comes up, reports written moments ago look months old. They get
  their upload first.
- **Eviction.** Reports with a core go first, oldest first; then the others,
  oldest first. A new core never pushes out a small report: it is refused, and the
  collector can still send the rest. Small reports are kept when deleting all of
  them would not free enough.
- **Free space is `f_bavail`**, what a normal user could still write. Inode counts
  are not read at all: some filesystems report none.
- **What a failure holds back** depends on what it says:

  | Failure | Held |
  |---|---|
  | no connection, `401`, `502`, `503`, `504` | everything: it is about the device or the server |
  | `404`, `429` with `Retry-After` | reports of that kind: diagnostics is off, the server is too old for the kind, or the hourly crash limit |
  | anything else, timeouts included | that report |

  Untried and small reports go first, so a stuck one can't block the others.
- **Only `201` is success.** A captive portal's `200` must not delete a report.
  Redirects are not followed, as a redirected `POST` may become a `GET`.
- **`413` is dropped like an oversized `429`.** A proxy in front of raptor sends it,
  and resending a core every hour costs a metered link far more than it is worth.
- **Identity files are read for every upload**, so a device provisioned after
  boot, or given a new token, needs no restart, and still collects meanwhile.
- **The unit runs as root without capabilities.** Root still reads its own `0600`
  token and config, but can't override permissions elsewhere.
- **Shutdown drops the upload** and does not wait for blocking calls: a DNS lookup
  on a dead network can block for many seconds.

## Risks

- Backoff is in memory. A restart tries everything again, after the first random
  delay.
- After a power cut a delivered report can reappear in the spool and is sent
  again. The server recognises its id while it keeps the first one.
- raptor refuses a core that is too large, or over the hourly limit, while it is
  still being sent, and closes the connection. The HTTP client may then report a
  broken connection instead of the `429`: in about a third of uploads at
  100 Mbit/s, a fifth at 10 Mbit/s and none at 1 Mbit/s (60 each, through a
  throttling proxy). The report is kept and sent again after the usual backoff, so
  the core is sent once or twice more before raptord learns the answer.
