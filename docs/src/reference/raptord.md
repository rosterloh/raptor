# raptord

`raptord` runs on the device, on Linux with systemd. It sends
[the crashes `systemd-coredump` collects](#crashes), [why the device restarted](#reboots)
and an hourly [heartbeat](#heartbeats) to raptor, and keeps them on disk until raptor has
them, so a crash while the device is offline is not lost.

> **A core dump contains the memory of the crashed program**, secrets included, and
> `raptord` sends it by default. To keep cores on the device and send only
> stacktraces:
>
> ```toml
> [coredump]
> attach_core = false
> ```

Packages are tracked in [#265](https://github.com/rosterloh/raptor/issues/265).

| Command | Does |
|---|---|
| `raptord run` | collects crashes, reboots and heartbeats, and uploads them until stopped; this is what the service runs |
| `raptord status` | prints the waiting reports, the last upload and the last error, also while the service is stopped |
| `raptord reboot-reason <name>` | leaves the [reason](#reason-file) for the next restart |

All take `--config <path>`, by default `/etc/raptord/config.toml`.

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
| `[heartbeat] interval_secs` | `3600` | time between [heartbeats](#heartbeats), at most `86400`; `0` turns them off. Each one is a write to flash, and raptor takes 200 an hour by default |
| `[heartbeat.disks]` | none | mount points to report the used space of, as `name = "/path"` |
| `[reboot] enabled` | `true` | report [why the device restarted](#reboots). Turn it off if a script of yours does that |
| `[reboot] reason_file` | `reboot-reason` in `[spool] dir` | where the bootloader or an application leaves the [reason](#reason-file) |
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

## Reboots

Once per boot `raptord` works out why the device restarted and sends one report. It
remembers the boot id, so a restart of the service sends nothing. The first match counts:

| Found | Reason |
|---|---|
| a new record of a kernel panic in `/sys/fs/pstore`, or in `/var/lib/systemd/pstore`, where `systemd-pstore` moves it | `kernel_panic` |
| one of raptor's reasons in the [reason file](#reason-file) | that one |
| a hardware watchdog with "caused the last reset" (`0x20`) in its `bootstatus` in sysfs | `hardware_watchdog` |
| the last boot ended in a shutdown, and the software version changed | `firmware_update`; [may also be a fallback](#failed-updates) |
| the last boot ended in a shutdown | `software_reset`, also if it was a poweroff |
| none of these | `unknown`, which usually means that power was lost |

- **The first boot with `raptord` is not reported**, as there is nothing to compare
  with. Panic records and a reason file that are already there count as old.
- **Keep `[spool] dir` on a partition that all slots share.** Otherwise every update
  looks like a first boot.
- The report has the version that was running *before* the restart, so that a panic
  counts against the release that had it, also after a fallback. For an update that is
  the old version.
- The `time` is when `raptord` started. Without an RTC that may be before the clock is
  set.
- Each panic record counts once, also if it is on one slot only and comes back with a
  fallback. `raptord` remembers the last 1024, and all that are there. It tells them
  apart by their content and never deletes any; without `systemd-pstore` they stay in
  pstore until you do. Records of an oops or a shutdown, and compressed ones the kernel
  could not unpack (`.enc.z`), don't count. The kernel's log is not uploaded.
- A panic only leaves a record if the kernel has a pstore backend, such as `ramoops`.
  Otherwise it is reported as the watchdog or `unknown`.
- Some boards restart through their watchdog, and say after every reboot that it caused
  the reset. Leave a [reason](#reason-file) before each planned reboot there, or turn
  the reports off.
- `raptord` has to be running when the shutdown starts, and systemd has to confirm the
  shutdown within 5 seconds. Otherwise a clean reboot is `unknown`. Test VMs took 400 to
  465 ms. If systemd hangs, `raptord` stops that much later; the last heartbeat is on
  disk before.

### Reason file

For a bootloader or an application that knows better. It holds one of
[raptor's reasons](ddi-api.md#reboot-reasons):

```sh
raptord reboot-reason over_temperature
systemctl poweroff
```

It is about the next start only. `raptord` deletes it once the report is on disk, also
if it found a panic instead. It ignores an unknown reason and logs it.

A bootloader can write to its own partition, with `reason_file` set to that path. The
unit's sandbox only allows deleting below `/var/lib/raptord`, so add a drop-in:

```ini
[Service]
ReadWritePaths=/boot/firmware
```

Without it a file counts once, and then only again when its modification time or
content changes.

### Failed updates

> **A bootloader that falls back to the old slot can look like `firmware_update` or
> `software_reset`.** `raptord` never reports `firmware_update_failed` by itself.

If the new image started `raptord`, the way back changes the version again. If it
didn't, the version is the same as before. A version alone doesn't tell a fallback from
a rollback you asked for, and neither updater says it reliably:

- **SWUpdate**: the bootloader script, which is yours, sets `ustate` to `3`. SWUpdate
  sets the same `3` when an installation fails without any reboot, and resets it once
  the server knows.
- **RAUC** has no flag for it. The other slot is `bad` after a fallback, but also after
  an interrupted installation, `mark-bad` or `prevent-late-fallback`, and stays so.

Only your integration knows. This works with both, if `/data` is shared by the slots:
remember the slot an update was installed from, and if the next boot is in it again,
the update failed.

```sh
#!/bin/sh
# /usr/local/sbin/raptor-fallback
from=/data/updating-from
running=$(findmnt -n -o SOURCE /)
case "$1" in
installed) # by the updater, after an installation
    echo "$running" >"$from.new" && sync "$from.new" && mv "$from.new" "$from" && sync /data ;;
good) # by your health check, once the new image is confirmed
    rm -f "$from" ;;
boot) # before raptord
    [ "$(cat "$from" 2>/dev/null)" = "$running" ] || exit 0
    raptord reboot-reason firmware_update_failed && rm "$from" ;;
esac
```

```ini
# /etc/systemd/system/raptor-fallback.service
[Unit]
RequiresMountsFor=/data
Before=raptord.service

[Service]
Type=oneshot
ExecStart=/usr/local/sbin/raptor-fallback boot

[Install]
WantedBy=multi-user.target
```

Run `raptor-fallback installed` after an installation: from `postupdatecmd` in
`swupdate.cfg`, or the `post-install` handler in RAUC's `system.conf`. Run
`raptor-fallback good` where you confirm the new image, such as next to
`rauc status mark-good`. Where `findmnt` shows the same source for both slots, as with
an overlay, use something else that tells them apart.

A panic still comes first: if the new image panicked until the bootloader gave up, the
report says `kernel_panic`.

## Heartbeats

Every hour, and when it is stopped, `raptord` writes a
[heartbeat](ddi-api.md#heartbeat-body): how long the device was up since the last one,
the time since boot, the software version, the number of crashes, and these metrics.
raptor [measures crash-free hours](../guides/diagnostics.md#crash-free-hours) with it.

| Metric | Value | Source |
|---|---|---|
| `cpu_used_pct` | average of all CPUs over the interval | `/proc/stat` |
| `memory_used_pct` | highest in the interval; memory the kernel can free counts as unused | `/proc/meminfo` |
| `disk_used_pct_<name>` | used space, as `df` counts it | the mount points in `[heartbeat.disks]` |
| `temperature_max_c` | highest of all zones in the interval | `/sys/class/thermal` |
| `failed_units` | failed units at the end of the interval | `systemctl show` |

```toml
[heartbeat.disks]
data = "/data" # disk_used_pct_data
```

Memory and temperature are looked at once a minute, without writing to flash. A metric
whose source is missing or gives no value is left out, and logged once: a disk that is
not mounted, a board without thermal zones, a `systemctl` that takes over 5 seconds.
The last heartbeat before a stop never has `failed_units`, so that nothing holds up a
shutdown. Only list local disks: a dead network mount can block `raptord`. The unit
hides `/home`, so that needs `ProtectHome=read-only` in a drop-in.

**What counts as uptime**

- Setting the clock changes nothing, so a device without an RTC reports the right
  hours. raptor still [places them](../guides/diagnostics.md#measured) by the device's
  clock: those from before it was set for the first time, as in 1970, count for
  nothing.
- **Suspended time is uptime.** A device that sleeps a lot collects crash-free hours
  while asleep. Of more than 24 hours at a time, such as a sleep over a weekend, 24
  count: raptor takes no longer interval.
- **After a hard power-off, a kernel panic or a watchdog reset the time since the last
  heartbeat is lost**, an hour at most. Keeping it would take a write to flash every
  minute.
- After a restart of `raptord` in the same boot, the next heartbeat goes on where the
  last one ended, also if `raptord` was killed. Nothing is lost or counted twice.

`crashes` are the crashes `systemd-coredump` logged since the last heartbeat, sent as a
report or not: those over `[coredump] max_per_hour` too. With `[coredump] enabled =
false` it is always `0`. A crash in the seconds before a heartbeat may be in the next
one, and both intervals are then not crash-free.

A server without heartbeats, or with `[diagnostics]` off, answers `404`. `raptord`
then keeps them, tries one about every hour and goes on with everything else. At most
720 wait, 30 days of hourly ones; then the oldest is deleted for each new one.

## When the spool is full

Heartbeats go first, then reports with a core, then the others, each oldest first. A
new heartbeat only pushes out other heartbeats, and a new core never a report without
one; it is left out instead. A heartbeat that finds no room is not lost: the next one
covers its time. Each deleted report is logged.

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
