# Crash & Reboot Reports

Devices can send raptor their crashes (a core dump, a stacktrace or both) and the
reason for each reboot, and say how long they have been up. raptor files them under the target, next to the release
it was running, and keeps them for as long as you allow. It is a raptor
extension: hawkBit has nothing like it, and DDI clients are unaffected.

raptor groups crashes that look the same and works out the
[crash-free hours](#crash-free-hours) of each distribution set and target, in the console
and over the Management API. Symbolication is not there yet
([#188](https://github.com/rosterloh/raptor/issues/188)): you open cores in
`gdb` yourself.

## Turn it on

```toml
[diagnostics]
enabled = true
```

It is off by default. The limits and retention keys, and what happens at each
of them, are in the
[configuration reference](../reference/configuration.md#diagnostics--crash-and-reboot-reports).
The endpoints are described in the
[DDI reference](../reference/ddi-api.md#diagnostics-raptor-extension). If a
reverse proxy sits in front of raptor, forward `/{tenant}/diag/` as well as
`/{tenant}/controller/`, and allow request bodies a little larger than `max_attachment_size`, or twice
that if devices send a core and a stacktrace (nginx: `client_max_body_size`).

Devices use the credentials they already have for updates. The target must
exist: a report never registers one.

> **A core dump contains the process's memory**, secrets included. Use HTTPS
> between devices and raptor. Downloads are limited to `admin` users.

## Send crashes with `core_pattern`

The kernel can pipe every core to a program. Store the raptor URL and the
device's credentials where only root can read them:

```sh
# /etc/raptor-diag/url
https://raptor.example.com/DEFAULT/diag/v1/device-42
# /etc/raptor-diag/header (mode 0600)
Authorization: TargetToken 3f1c...
```

```sh
#!/bin/sh
# /usr/local/sbin/raptor-crash <pid> <signal> <epoch seconds>; the core is on stdin
PATH=/usr/sbin:/usr/bin:/sbin:/bin
pid=$1 signal=$2 time=$3
umask 077
# The process goes away once the core is read, so look these up first.
program=$(readlink "/proc/$pid/exe" | sed 's/["\\]/\\&/g')
uptime_ms=$(awk '{ printf "%d", $1 * 1000 }' /proc/uptime)
dir=$(mktemp -d /var/tmp/raptor-crash.XXXXXX) || exit 1
trap 'rm -rf "$dir"' EXIT
gzip -c > "$dir/core.gz"
dmesg | tail -n 100 > "$dir/log"

cat > "$dir/manifest" <<JSON
{"boot_id": "$(cat /proc/sys/kernel/random/boot_id)", "time": ${time}000,
 "program": "${program:-unknown}", "signal": $signal, "uptime_ms": $uptime_ms,
 "software_version": "$(. /etc/os-release && echo "${VERSION_ID:-unknown}")"}
JSON

curl --silent --show-error --fail --max-time 300 \
  -H @/etc/raptor-diag/header \
  -F "manifest=<$dir/manifest" \
  -F "coredump=@$dir/core.gz" \
  -F "log=@$dir/log" \
  "$(cat /etc/raptor-diag/url)/crashes" 2>&1 | logger -t raptor-crash
```

```console
# chmod 755 /usr/local/sbin/raptor-crash
# echo '|/usr/local/sbin/raptor-crash %P %s %t' > /proc/sys/kernel/core_pattern
```

Put `kernel.core_pattern = |/usr/local/sbin/raptor-crash %P %s %t` in
`/etc/sysctl.d/` to keep it across reboots. The script spools the core to
`/var/tmp` first, so leave room there for one compressed core.

> **A core dump alone is grouped only by program and signal**, because raptor does not
> unwind them. Every `SIGSEGV` of one program lands in one group, whatever the
> cause. Send a [stacktrace](#send-a-stacktrace) as well to tell them apart.

## Send crashes from `systemd-coredump`

Where `systemd-coredump` already collects cores, leave it in place and run
[`raptord`](../reference/raptord.md) next to it. It sends each crash with its core and
stacktrace, also those from while it was stopped or the device was offline.

> To keep cores, and so the memory of your programs, on the device, set
> `attach_core = false` in its [`[coredump]` section](../reference/raptord.md#configuration).

Where `raptord` can't run, this script does the basics. It misses crashes while it
isn't running and doesn't retry an upload. It needs `jq`:

```sh
#!/bin/sh
# /usr/local/sbin/raptor-coredump-forward: run as a service, Restart=always
umask 077
max=33554432 # raptor's max_attachment_size, for the compressed core
dir=$(mktemp -d /var/tmp/raptor-crash.XXXXXX) || exit 1
trap 'rm -rf "$dir"' EXIT
# The message id systemd-coredump logs every crash under. Without --all,
# journalctl leaves out a MESSAGE of 4 KiB or more, as backtraces of several threads are.
journalctl -f -n 0 -o json --all \
  --output-fields=MESSAGE,COREDUMP_PID,COREDUMP_TIMESTAMP,COREDUMP_EXE,COREDUMP_COMM,COREDUMP_SIGNAL \
  MESSAGE_ID=fc2e22bc6ee647b6b90729ab34a250b1 |
while read -r entry; do
  rm -f "$dir"/*
  printf '%s\n' "$entry" > "$dir/entry"
  jq '{
    boot_id: ._BOOT_ID,
    time: (.COREDUMP_TIMESTAMP | tonumber / 1000 | floor),
    program: (.COREDUMP_EXE // .COREDUMP_COMM),
    signal: (.COREDUMP_SIGNAL | tonumber)
  }' "$dir/entry" > "$dir/manifest" || continue

  # MESSAGE has a "Stack trace of thread" block per thread, the crashed one
  # first, with lines like "#0  0x00007f398142358b kill (libc.so.6 + 0x3d58b)".
  jq -c '[(.MESSAGE | strings) / "Stack trace of thread " | .[1:][] | {frames: [
      split("\n")[]
      | capture("^#[0-9]+ +(?<pc>0x[0-9a-f]+) (?<symbol>.*) \\((?<module>.+) \\+ (?<offset>0x[0-9a-f]+)\\)$")
      | if .module == "n/a" then {pc, symbol} else . end
    ]} | select(.frames != [])] | select(. != []) | {threads: .}
  ' "$dir/entry" > "$dir/stacktrace"

  pid=$(jq -r .COREDUMP_PID "$dir/entry")
  time=$(jq -r .COREDUMP_TIMESTAMP "$dir/entry")
  if coredumpctl -q dump "$pid" "COREDUMP_TIMESTAMP=$time" --output="$dir/core" > /dev/null; then
    gzip "$dir/core"
  fi
  if [ -f "$dir/core.gz" ] && [ "$(wc -c < "$dir/core.gz")" -gt "$max" ]; then
    echo "core of $pid is too large for raptor" >&2
    rm "$dir/core.gz"
  fi

  # Whatever there is, in one report.
  set --
  [ -f "$dir/core.gz" ] && set -- "$@" -F "coredump=@$dir/core.gz"
  [ -s "$dir/stacktrace" ] && set -- "$@" -F "stacktrace=@$dir/stacktrace"
  if [ $# -eq 0 ]; then
    echo "no core or stacktrace of $pid to send" >&2
    continue
  fi
  curl --silent --show-error --fail --max-time 300 \
    -H @/etc/raptor-diag/header \
    -F "manifest=<$dir/manifest" "$@" \
    "$(cat /etc/raptor-diag/url)/crashes"
done
```

The journal entry appears only once `systemd-coredump` has stored the core and
unwound it, so both are ready by then. If one is missing, the other is sent alone:

| Situation | What is sent |
|---|---|
| no backtrace: no `libdw`, a core over `ProcessSizeMax=`, or systemd older than 244, which does not print offsets | the core, grouped by program and signal |
| no core: `Storage=none`, over systemd's size limits, or already cleaned up | the stacktrace |
| compressed core over `max` | the stacktrace. raptor refuses the whole report if one part is too large, so set `max` to its `max_attachment_size` |
| neither | nothing; the script logs it |

If you add retries with a [`report_id`](#retry-safely), send the same parts each
time. A stacktrace added to a later attempt is dropped as part of a repeat.

## Send a stacktrace

A device that unwinds on its own sends a `stacktrace`: any JSON object, which
raptor stores as is. If it has the
[frames raptor understands](../reference/ddi-api.md#stacktrace-frames), crashes
are grouped by them. Send it next to the `coredump` to have a core to open too,
or in place of it if uploading cores costs too much.

```bash
curl -H @/etc/raptor-diag/header \
  -F 'manifest={"boot_id": "5f0c", "time": 1700000000000, "program": "/usr/bin/app"}' \
  -F 'stacktrace={"threads": [{"crashed": true, "frames": [
        {"module": "/usr/lib/libfoo.so.1", "offset": "0x1234"},
        {"module": "/usr/bin/app", "offset": "0x40"}]}]}' \
  https://raptor.example.com/DEFAULT/diag/v1/device-42/crashes
```

## Report reboots

[`raptord`](../reference/raptord.md#reboots) does this once per boot, and also knows
clean reboots and firmware updates. Where it can't run, this script does the basics;
don't use both, or each reboot counts twice.

Run it once per boot, from a oneshot unit after `network-online.target`. How
to tell the reasons apart depends on the board; this covers a kernel panic kept
in pstore and a watchdog that reports its last reset:

```sh
#!/bin/sh
# /usr/local/sbin/raptor-reboot
reason=unknown
status=$(cat /sys/class/watchdog/watchdog0/bootstatus 2>/dev/null || echo 0)
# WDIOF_CARDRESET: the watchdog caused the last reset.
[ $((status & 32)) -ne 0 ] && reason=hardware_watchdog
# systemd-pstore moves records to /var/lib/systemd/pstore; look there if it runs.
[ -n "$(ls -A /sys/fs/pstore 2>/dev/null)" ] && reason=kernel_panic

version=$(. /etc/os-release && echo "${VERSION_ID:-unknown}")
body="{\"reason\": \"$reason\", \"boot_id\": \"$(cat /proc/sys/kernel/random/boot_id)\",
 \"time\": $(date +%s)000, \"software_version\": \"$version\",
 \"report_id\": \"$(cat /proc/sys/kernel/random/uuid)\"}"

curl --silent --show-error --fail --retry 5 \
  -H @/etc/raptor-diag/header \
  -d "$body" \
  "$(cat /etc/raptor-diag/url)/reboots"
```

`--retry` sends the same `report_id` each time, so a reboot whose answer got lost
is not counted twice.

The [reason names](../reference/ddi-api.md#reboot-reasons) are fixed; a name
raptor doesn't know is answered `400`.

The **Diagnostics** tab of the target in the
[console](web-console.md#diagnostics) lists its reboots and marks the abnormal
ones: those for a [fault](#estimated), such as a watchdog or a kernel panic. Or
over the API, newest first:

```bash
curl -u admin:pw localhost:8088/rest/v1/targets/device-42/reboots
```

## Send heartbeats

A heartbeat says how long the device was up since the last one, so its
[crash-free hours](#crash-free-hours) are measured rather than estimated.
[`raptord`](../reference/raptord.md#heartbeats) sends one every hour. Where it can't
run, run this every hour from a systemd timer (`OnBootSec=1h`, `OnUnitActiveSec=1h`):

```sh
#!/bin/sh
# /usr/local/sbin/raptor-heartbeat
state=/run/raptor-heartbeat # lost in a reboot, as it should be
uptime_ms=$(awk '{ printf "%.0f", $1 * 1000 }' /proc/uptime)
duration_ms=$((uptime_ms - $(cat "$state" 2>/dev/null || echo 0)))
[ "$duration_ms" -gt 86400000 ] && duration_ms=86400000 # the most raptor takes
memory_used_pct=$(awk '/^MemTotal/ { t = $2 } /^MemAvailable/ { a = $2 }
  END { printf "%.1f", 100 * (t - a) / t }' /proc/meminfo)

version=$(. /etc/os-release && echo "${VERSION_ID:-unknown}")
body="{\"report_id\": \"$(cat /proc/sys/kernel/random/uuid)\",
 \"boot_id\": \"$(cat /proc/sys/kernel/random/boot_id)\", \"time\": $(date +%s)000,
 \"software_version\": \"$version\", \"crashes\": 0,
 \"duration_ms\": $duration_ms, \"uptime_ms\": $uptime_ms,
 \"metrics\": {\"memory_used_pct\": $memory_used_pct}}"

curl --silent --show-error --fail --retry 5 \
  -H @/etc/raptor-diag/header \
  -d "$body" \
  "$(cat /etc/raptor-diag/url)/heartbeats" && echo "$uptime_ms" > "$state"
```

If raptor can't be reached, the next heartbeat covers the time as well, up to 24
hours. The script leaves `crashes` at `0` because the crash scripts above report
those. A client that knows of crashes it could not report should send their
number. `/proc/uptime` goes on while the device is suspended.

The metrics are yours to choose. Read them back, newest first:

```bash
curl -u admin:pw localhost:8088/rest/v1/targets/device-42/heartbeats
```

The target's page shows them: the [Health](../guides/web-console.md#diagnostics)
row's uptime tile counts from the newest heartbeat, and the Diagnostics tab has
a tile per metric with its latest value and history line.

## Retry safely

A script or agent that keeps reports until raptor has them should:

- give each report a `report_id` (a UUID) when it is created, and keep it with
  the report. A repeat gets the first report's answer and is not counted again;
- put the `manifest` part first;
- on a `429` with `Retry-After`, wait that many seconds. On a `429` without it,
  drop the report: it is too large and always will be.

Details are in the
[DDI reference](../reference/ddi-api.md#sending-a-report-again).

## Look at a crash

```bash
# newest first; every field filters with q=
curl -u admin:pw 'localhost:8088/rest/v1/targets/device-42/crashes?q=program==*/app'

curl -u admin:pw -o crash.core.gz \
  localhost:8088/rest/v1/targets/device-42/crashes/17/attachment
gunzip crash.core.gz
gdb /path/to/unstripped/app crash.core
```

`attachment` is the core, or the stacktrace if the report has no core. If it has
both, the stacktrace is at `…/crashes/17/stacktrace`.

Or use the **Diagnostics** tab of the target in the
[console](web-console.md#diagnostics): it shows the crashed thread's frames and the
log, and has the downloads. To open a core, use the binary from the release the
crash came from. `distributionSetId` is the set the crash counts against. A
device that crashes after booting a new image but before [reporting
success](./reporting-success.md) is filed under the new set if it sends a
`software_version` equal to that set's `version`. Without one, or if it matches
neither set, the crash goes to the set raptor has recorded as installed.

## Crash groups

Crashes with the same signature share a group. The signature is the program,
the signal and the top 10 frames of the crashed thread as module + offset, so
the address a library was loaded at does not matter. Programs and modules count
by file name: `/lib/libc.so.6` and `/usr/lib/libc.so.6` are the same.

- Without usable frames, the program and signal alone decide. That covers
  **every core dump sent alone**, and stacktraces that are over 1 MiB or in another shape.
- **A bug usually gets a new group with each release**, because rebuilding moves
  the offsets. Matching them across builds needs symbolication.

A group keeps its count, affected targets, sets and first and last seen after
retention has deleted the reports. It goes once it has not been seen for
`retention_days`; if the crash returns, a new group starts. Deleting a target
takes its crashes out of the totals.

Reports from before raptor grouped crashes are grouped by the first retention
sweep, right after startup.

```bash
# what crashes most on set 7
curl -u admin:pw 'localhost:8088/rest/v1/crashgroups?q=distributionSetId==7&sort=count:DESC'
```

## Crash-free hours

`GET /rest/v1/distributionsets/{id}/health` and the set's page in the console
show how long devices ran the set, and how much of that was crash-free.
`GET /rest/v1/targets/{cid}/health` and the target's page show the same for one
device on its **installed** set, so its counts start again when it changes set.
`measuredHours` comes from devices that send [heartbeats](#send-heartbeats), and
`estimatedHours` from when the others contact raptor. The console tells the two
apart: the tile is labelled `(estimated)` and the percentage carries `~` only
while some hours are estimated, and its note says how many are measured.

### Measured

- A heartbeat's interval counts as uptime of the set with its
  `software_version`: the installed one, the one being installed, or one the
  device ran before. If none has it, the installed set.
- The interval is not crash-free if the heartbeat has `crashes`, or if the device
  reported a crash or one of the fault reboots below with a `time` in it. The
  report may come before or after. Crashes are counted from crash reports only.
- If that `time` is in no interval raptor has counted, as when a board without a
  battery-backed clock reports before it has synced, the interval the report
  **arrived** in is not crash-free instead. raptor knows that once the next
  heartbeat is there. If the interval with that `time` arrives later still, the
  failure moves to it.
- **No time counts twice.** A target that sends heartbeats gets nothing for its
  polls. Of a heartbeat, only time not counted yet is added: not what polls
  counted before the first heartbeat, nor what another heartbeat covered.
- Polls count again once raptor has had no heartbeat for **3 intervals**, at least
  3 hours and at most 12, however long the last one was. Heartbeats that were only held up then fill in what is missing, and what
  was estimated meanwhile stays estimated.
- raptor places the interval by the device's clock. One that seems over 30 days old, as
  from a clock that is not set, is stored but counts for nothing, and the target
  keeps its estimate. If the clock is ahead, the interval ends when it arrives.

### Estimated

Without heartbeats, raptor derives uptime from when a device contacts it.

- A contact is a poll, an attribute upload, a crash or reboot report, or the
  feedback that marks a set installed. The time between two contacts counts as
  uptime of the installed set if it is at most **3 polling intervals**. A longer
  silence counts as nothing.
- An hour (by the clock, UTC) in which the device crashed is not crash-free: all
  of its uptime in that hour is taken off. A reboot for `hardware_watchdog`,
  `software_watchdog`, `kernel_panic`, `assertion`, `cpu_fault`, `memory_fault`,
  `clock_fault` or `security_fault` does the same. Those are counted separately,
  as abnormal reboots.
- A crash or fault reboot on a set that is [not reported installed
  yet](../reference/ddi-api.md#which-set-a-report-counts-against) is counted for that
  set and leaves the hours of the installed one alone.

Either way:

- Counting starts when a device first contacts raptor on the set, with
  `[diagnostics]` enabled. raptor keeps no record of earlier polls, but a
  heartbeat can add time from before, up to 30 days back. `since` is the start of
  the earliest time counted. Until there is uptime, there is no percentage.

Where the estimate is off:

| Situation | Effect |
|---|---|
| down for less than 3 intervals: a reboot, a short outage | counted as uptime |
| a long install without polls, or a device polling slower than it was told | uptime missed |
| a device going offline | up to one interval missed |
| a crash report sent late | counts against the hour it arrives in |
| a new image that crashes before it [reports success](./reporting-success.md) | counted for the new set only if the report names its version, otherwise for the old one |
| that image reports success later in the same clock hour | its uptime in the rest of that hour counts as crash-free; the crash count is right |
| a report sent twice without a `report_id` | counted twice |

Deleting a target takes its hours and crashes out of its sets' health.

The target's health also has its latest reboot and the time of its latest crash,
on any set. Those come from the reports, which go after `retention_days`; the
counts stay. A device can have crashes and no latest one.
