# raptord

`raptord` runs on the device, on Linux with systemd. It sends
[the crashes `systemd-coredump` collects](#crashes) to raptor, and keeps them on
disk until raptor has them, so a crash while the device is offline is not lost.

> **A core dump contains the memory of the crashed program**, secrets included, and
> `raptord` sends it by default. To keep cores on the device and send only
> stacktraces:
>
> ```toml
> [coredump]
> attach_core = false
> ```

Reboot reasons, heartbeats and packages are tracked in
[#265](https://github.com/rosterloh/raptor/issues/265). Until then use the
[script for reboots](../guides/diagnostics.md#report-reboots).

| Command | Does |
|---|---|
| `raptord run` | collects crashes and uploads reports until stopped; this is what the service runs |
| `raptord status` | prints the waiting reports, the last upload and the last error, also while the service is stopped |

Both take `--config <path>`, by default `/etc/raptord/config.toml`.

## Install

Build it with `cargo build --release -p raptord`, then install the binary as
`/usr/bin/raptord` and
[`raptord.service`](https://github.com/rosterloh/raptor/blob/main/raptord/raptord.service)
in `/etc/systemd/system/`. The service runs as root without any capabilities, so
the config and the token can be `root:root` with mode `0600`. The journal and the
cores belong to root too, so it can read them.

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
| `software_version_file` | none | a file with the version the device runs, as in its distribution set. Without it, `VERSION_ID` of `/etc/os-release` counts |
| `[coredump] enabled` | `true` | forward crashes from `systemd-coredump` |
| `[coredump] attach_core` | `true` | send the core as well. `false` keeps **the program's memory** on the device |
| `[coredump] max_per_hour` | `5` | further crashes are dropped. Keep it below the server's `max_crashes_per_hour`; `0` turns the limit off |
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

## Crashes

`raptord` follows the journal for what `systemd-coredump` logs, and turns each crash
into one report: boot id, time, program, signal, software version, the
[frames](ddi-api.md#stacktrace-frames) of every thread with the crashed one marked,
and the core. raptor [groups](../guides/diagnostics.md#crash-groups) them by the
frames.

It remembers its place in the journal. After a restart or a reboot it goes on from
there, so a crash while it was stopped is sent too, as long as the journal still has
it: one in memory only (`Storage=volatile`) is gone after a reboot. At its first start
it takes the crashes since boot. A crash found after a reboot is sent with the version
the device was running before.

| What is missing | What is sent |
|---|---|
| no backtrace: systemd [without `libdw`](#what-systemd-needs), older than 244, or a core over its `ProcessSizeMax=` | the core, grouped by program and signal |
| no core: `attach_core = false`, over `max_core_bytes`, `Storage=none`, or already cleaned up | the frames |
| both | a report without frames, grouped by program and signal |

Over `max_per_hour` crashes are dropped, so a crash loop can't fill the spool or wear
out the flash. The count survives restarts, and a dropped crash is not sent later. Only
if `raptord` is killed or the power fails can those of the last minute be read again.
Dropped crashes stay in the journal: `coredumpctl list` shows them.

`build_ids` has only what systemd logs: modules with a package metadata note
(`.note.package`), which some distributions add to their packages.

Any local user can write a journal entry that looks like a crash. `raptord` therefore
sends nothing as a core that is not an ELF core, whatever file the entry names.

An entry that takes too much memory to read is skipped, with a line in the log, so that
it can't hold up the crashes after it. `journalctl` and `coredumpctl` get 20 MiB each.
Crashes stay far below that, except with `Storage=journal`: there the entry holds the
core, and a crash with a core over about 10 MB may be skipped.

### What systemd needs

`systemd-coredump`, `coredumpctl`, and for the frames `libdw` from elfutils. On Debian
and Ubuntu, install `systemd-coredump` and `libdw1`.

On Yocto these are options of the systemd recipe. `blacksail` turns `coredump` on by
itself, earlier releases don't. None turns on `elfutils`, unless `DISTRO_FEATURES`
has `minidebuginfo`:

```bitbake
PACKAGECONFIG:append:pn-systemd = " coredump elfutils"
```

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
