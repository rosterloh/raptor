# raptord

`raptord` runs on the device, on Linux with systemd. It keeps
[diagnostics reports](../guides/diagnostics.md) on disk until raptor has them, so
one written while the device is offline is not lost.

> **It does not collect anything yet.** Picking up crashes, reboot reasons and
> heartbeats is tracked in [#265](https://github.com/rosterloh/raptor/issues/265),
> as are packages. Until then use the
> [scripts](../guides/diagnostics.md#send-crashes-with-core_pattern).

| Command | Does |
|---|---|
| `raptord run` | uploads reports until stopped; this is what the service runs |
| `raptord status` | prints the waiting reports, the last upload and the last error, also while the service is stopped |

Both take `--config <path>`, by default `/etc/raptord/config.toml`.

## Install

Build it with `cargo build --release -p raptord`, then install the binary as
`/usr/bin/raptord` and
[`raptord.service`](https://github.com/rosterloh/raptor/blob/main/raptord/raptord.service)
in `/etc/systemd/system/`. The service runs as root without any capabilities, so
the config and the token can be `root:root` with mode `0600`.

## Configuration

```toml
url = "https://raptor.example.com"
controller_id_file = "/etc/raptord/controller-id"
target_token_file = "/etc/raptord/token"
```

| Key | Default | Description |
|---|---|---|
| `url` | required | raptor's base URL |
| `tenant` | `DEFAULT` | the tenant in the device routes |
| `controller_id` or `controller_id_file` | one is required | the device's id, or a file that holds it |
| `target_token` or `target_token_file` | none | the target's own security token |
| `gateway_token` or `gateway_token_file` | none | the gateway token, instead of a target token |
| `[spool] dir` | `/var/lib/raptord` | where reports wait. The unit's sandbox only allows writing below the default |
| `[spool] max_bytes` | `104857600` (100 MiB) | space for all waiting reports |
| `[spool] max_core_bytes` | `33554432` (32 MiB) | largest core, compressed; a larger one is left out of its report. Set it to the server's [`max_attachment_size`](configuration.md): raptor refuses the whole report over a larger core |
| `[spool] max_age_days` | `30` | an older report is deleted once its own upload has failed |
| `[spool] min_free_bytes` | `52428800` (50 MiB) | space always left available on the filesystem |
| `[upload] timeout_secs` | `300` | for one whole report; raise it for large cores on slow links |
| `[upload] initial_delay_secs` | `300` | the first upload after a start waits a random time up to this |

`0` turns a `[spool]` limit off. An unknown key stops `raptord` at start.

The identity files make one image work for a whole fleet. They are read for every
upload, so `raptord` can start before the device is provisioned.

## When the spool is full

Reports with a core go first, oldest first, then the others, oldest first. A new
core never pushes out a report without one; it is left out instead. Each deleted
report is logged.

Room within `max_bytes` is made when a report is complete, so a core that is left
out has cost no other report its place. Until then a new core takes space on top
of `max_bytes`, as much as `max_core_bytes`. `min_free_bytes` is kept all the time;
older cores deleted for it are lost even if the new core is left out in the end.

Anything in `reports/` that is not a readable report is logged once, counts
towards `max_bytes` and is deleted before any report. It does not hold up the others.

Of a log only the last 1 MiB is kept, which is the most that raptor takes.

## What happens to a report

| Answer | raptord |
|---|---|
| `201` | deletes it |
| `400`, `413`, `429` without `Retry-After` | deletes it and logs why: it would never be accepted |
| `429` with `Retry-After` | keeps it, and sends no report of that kind until then |
| `404` | keeps it, and holds back reports of that kind: the target or `[diagnostics]` may be missing |
| `401`, `502`, `503`, `504`, no connection | keeps it, and holds back everything |
| anything else, or a timeout | keeps it; other reports go on |

Waiting times double from about 30 seconds to an hour, less a random part, and
`Retry-After` replaces them. For a report with a core that keeps timing out they
go up to a day, as each try may send tens of megabytes; raise `timeout_secs` if
that happens. Each report has a fixed
[`report_id`](ddi-api.md#sending-a-report-again), so one whose answer was lost is
counted once.
