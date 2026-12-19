# Crash & Reboot Reports

Devices can send raptor their crashes (a core dump or a stacktrace) and the
reason for each reboot. raptor files them under the target, next to the release
it was running, and keeps them for as long as you allow. It is a raptor
extension: hawkBit has nothing like it, and DDI clients are unaffected.

Grouping crashes, symbolication and a console page are not there yet
([#188](https://github.com/rosterloh/raptor/issues/188)); for now you list
reports over the Management API and open cores in `gdb` yourself.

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
`/{tenant}/controller/`, and allow request bodies a little larger than `max_attachment_size`
(nginx: `client_max_body_size`).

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

## Send crashes from `systemd-coredump`

Where `systemd-coredump` already collects cores, leave it in place and forward
what it records. This needs `jq`:

```sh
#!/bin/sh
# /usr/local/sbin/raptor-coredump-forward: run as a service, Restart=always
umask 077
dir=$(mktemp -d /var/tmp/raptor-crash.XXXXXX) || exit 1
trap 'rm -rf "$dir"' EXIT
# The message id systemd-coredump logs every crash under.
journalctl -f -n 0 -o json MESSAGE_ID=fc2e22bc6ee647b6b90729ab34a250b1 |
while read -r entry; do
  echo "$entry" | jq '{
    boot_id: ._BOOT_ID,
    time: (.COREDUMP_TIMESTAMP | tonumber / 1000 | floor),
    program: (.COREDUMP_EXE // .COREDUMP_COMM),
    signal: (.COREDUMP_SIGNAL | tonumber)
  }' > "$dir/manifest"
  pid=$(echo "$entry" | jq -r .COREDUMP_PID)
  coredumpctl -q dump "$pid" --output="$dir/core" || continue
  gzip -f "$dir/core"
  curl --silent --show-error --fail --max-time 300 \
    -H @/etc/raptor-diag/header \
    -F "manifest=<$dir/manifest" \
    -F "coredump=@$dir/core.gz" \
    "$(cat /etc/raptor-diag/url)/crashes"
done
```

## Send a stacktrace instead

A device that unwinds on its own, or can't afford to upload cores, sends
`stacktrace` in place of `coredump`: any JSON object. raptor stores it as is.

```bash
curl -H @/etc/raptor-diag/header \
  -F 'manifest={"boot_id": "5f0c", "time": 1700000000000, "program": "/usr/bin/app"}' \
  -F 'stacktrace=@trace.json' \
  https://raptor.example.com/DEFAULT/diag/v1/device-42/crashes
```

## Report reboots

Run this once per boot, from a oneshot unit after `network-online.target`. How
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

curl --silent --show-error --fail --retry 5 \
  -H @/etc/raptor-diag/header \
  -d "{\"reason\": \"$reason\", \"boot_id\": \"$(cat /proc/sys/kernel/random/boot_id)\", \"time\": $(date +%s)000}" \
  "$(cat /etc/raptor-diag/url)/reboots"
```

The [reason names](../reference/ddi-api.md#reboot-reasons) are fixed; a name
raptor doesn't know is answered `400`.

## Look at a crash

```bash
# newest first; every field filters with q=
curl -u admin:pw 'localhost:8088/rest/v1/targets/device-42/crashes?q=program==*/app'

curl -u admin:pw -o crash.core.gz \
  localhost:8088/rest/v1/targets/device-42/crashes/17/attachment
gunzip crash.core.gz
gdb /path/to/unstripped/app crash.core
```

Use the binary from the release the crash came from. `distributionSetId` is the
set raptor had recorded as installed when the report arrived. A device that
crashes after booting a new image but before
[reporting success](./reporting-success.md) is still filed under the old set,
so check `softwareVersion`, which the device states itself.
