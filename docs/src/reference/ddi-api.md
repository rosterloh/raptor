# DDI API Reference

The device-facing API, under `/{tenant}/controller/v1/{controllerId}`. Requests
are authenticated by target token, gateway token, or anonymous mode — see
[Authentication](../guides/authentication.md).

> **Configure clients with tenant `DEFAULT`.** raptor answers to exactly one
> tenant, set by the `tenant` config key (default `DEFAULT`, matched
> case-insensitively). A device configured with any other tenant — Zephyr's
> `CONFIG_HAWKBIT_TENANT` in particular — gets `404` on every DDI request. If
> your fleet is genuinely configured with a non-default tenant name, set
> `tenant` to match rather than reconfiguring every device.

Response JSON matches the hawkBit DDI v1 schemas field-for-field.

Handlers live under `raptor/src/api/ddi/`, one module per resource: poll root
in `root.rs`, deployment/installed base in `deployment.rs`, feedback/cancel in
`feedback.rs`, confirmation flow in `confirmation.rs`, and artifacts in
`artifacts.rs`, all wired together in `mod.rs`.

## Endpoints

| Method | Path (under `/{tenant}/controller/v1/{cid}`) | Description |
|---|---|---|
| `GET` | `/` | poll root: `config.polling.sleep` + `_links` |
| `PUT` | `/configData` | report device attributes (merge / replace / remove) |
| `GET` | `/deploymentBase/{actionId}` | the deployment to install |
| `POST` | `/deploymentBase/{actionId}/feedback` | deployment progress/result |
| `GET` | `/confirmationBase/{actionId}` | pending deployment awaiting confirmation |
| `POST` | `/confirmationBase/{actionId}/feedback` | confirm / deny |
| `POST` | `/confirmationBase/activateAutoConfirm` | device enables auto-confirm |
| `POST` | `/confirmationBase/deactivateAutoConfirm` | device disables auto-confirm |
| `GET` | `/cancelAction/{actionId}` | cancellation to acknowledge |
| `POST` | `/cancelAction/{actionId}/feedback` | confirm cancellation |
| `GET` | `/installedBase/{actionId}` | last successfully installed deployment |
| `GET` | `/softwaremodules/{moduleId}/artifacts` | artifact list for a module |
| `GET` | `/softwaremodules/{moduleId}/artifacts/{filename}` | artifact download (HTTP Range) |
| `GET` | `/softwaremodules/{moduleId}/artifacts/{filename}.MD5SUM` | md5sum-file |

## Poll root

```json
{
  "config": { "polling": { "sleep": "00:05:00" } },
  "_links": {
    "configData":       { "href": ".../configData" },
    "deploymentBase":   { "href": ".../deploymentBase/7" }
  }
}
```

`config.polling.sleep` is not always the configured default: `[ddi]
polling_interval` can carry RSQL-matched override rules (hawkBit 0.10's
`pollingTime` grammar) that give a slice of the fleet — or one device during
an incident — a different interval, with optional jitter. See [Polling time
overrides](configuration.md#polling-time-overrides) in the configuration
reference.

Which `_links` appear depends on the target's state: `deploymentBase` when an
action is `running`, `confirmationBase` when it's `wait_for_confirmation`,
`cancelAction` when it's `canceling`, and `installedBase` once something has been
installed.

`configData` appears only while raptor actually wants attributes — a freshly
registered target, or one an operator has re-armed with `requestAttributes` (see
[Management API](management-api.md#targets)). It disappears as soon as a
`configData` PUT arrives. This matters because some clients (the Zephyr hawkbit
client among them) re-upload their entire attribute set on *every* poll that
carries the link, which is wasted uplink on a large or cellular fleet.

## deploymentBase

```json
{
  "id": "7",
  "deployment": {
    "download": "forced",
    "update": "forced",
    "chunks": [
      { "part": "os", "version": "1.0", "name": "rootfs",
        "artifacts": [
          { "filename": "rootfs.img", "size": 12345,
            "hashes": { "sha1": "...", "md5": "...", "sha256": "..." },
            "_links": { "download-http": {"href": "..."},
                        "md5sum-http":  {"href": "..."} } }
        ],
        "metadata": [ { "key": "signature", "value": "sig-1" } ] }
    ]
  },
  "actionHistory": { "status": "RUNNING", "messages": [] }
}
```

`download`/`update` follow the action's type, matching hawkBit's
`calculateDownloadType`/`calculateUpdateType`:

| Action type | `download` | `update` |
|---|---|---|
| `forced` | `forced` | `forced` |
| `soft` | `attempt` | `attempt` |
| `timeforced`, before `forcetime` | `attempt` | `attempt` |
| `timeforced`, after `forcetime` | `forced` | `forced` |
| `downloadonly` | `forced` | `skip` |

The modes are computed per request, so a `timeforced` action flips on its own
once the deadline passes. See [Assignments & Actions](../guides/actions.md) for
the operator side. The `confirmationBase` response is identical but keyed
`confirmation` instead of `deployment`.

### maintenanceWindow

An action assigned with a
[maintenance window](../guides/actions.md#maintenance-windows) adds one more
field inside `deployment`:

```json
"deployment": { "download": "forced", "update": "skip",
                "maintenanceWindow": "unavailable", "chunks": [] }
```

- `"unavailable"` — the window is shut. `update` is forced to `skip` whatever
  the action type says, so the device downloads and waits.
- `"available"` — the window is open. `update` is the action's real mode.

The key is **omitted entirely** for an action without a window, so payloads for
ordinary assignments are unchanged. Like the modes above it is computed per
request, so a device polling across the window boundary sees it flip with no
server-side scheduling involved. `installedBase` replays a finished action and
never carries the field.

A chunk's `metadata` array carries any software-module metadata marked
`targetVisible` (see the Management API). The key is omitted entirely when a
module has no visible metadata.

## Feedback

```json
{ "status": { "execution": "closed", "result": { "finished": "success" } } }
```

- `execution` ∈ `proceeding`, `scheduled`, `resumed`, `downloading`,
  `downloaded`, `canceled`, `rejected`, `closed`.
- `result.finished` ∈ `none`, `success`, `failure`.
- `result.progress` (`{"cnt": 3, "of": 10}`) is optional. raptor accepts it,
  shows it live in the console and on the
  [events stream](management-api.md#live-events-raptor-extension), and does not
  persist it. A malformed value is ignored; it never fails the feedback.
- `code` is an optional integer status code. It is stored on the status entry,
  and the action's `lastStatusCode` becomes the latest report's code (cleared
  when a report has none). Cancel feedback takes it too.

`closed` is terminal for every action type. For a `downloadonly` action
`downloaded` is *also* terminal — that is the whole job, so the action closes
with `detailStatus: downloaded` and the target's installed DS is left unchanged.
For all other types `downloaded` is recorded as progress only. Posting feedback
to a non-active action returns `410 Gone`.

raptor takes `closed`/`success` at its word: the target becomes `in_sync`
whether or not the new image has booted. Send it only after a good boot into
the new image; see [Reporting Success After Boot](../guides/reporting-success.md).

Confirmation feedback uses a different body:

```json
{ "confirmation": "confirmed", "details": ["…"] }   // or "denied"
```

`denied` on an action still in `wait_for_confirmation` records the denial and
leaves it waiting. `denied` on a `running` action revokes the earlier
confirmation (manual or auto) and puts it back to `wait_for_confirmation`,
recording `confirmation revoked by device` in its status history (hawkBit
1.2). Any other status returns `400`.

## configData

```json
{ "mode": "merge", "data": { "hw": "rev2", "os": "linux" } }
```

`mode` ∈ `merge` (default; upsert keys), `replace` (drop all, then set), `remove`
(delete the listed keys). Extra legacy fields in the body are ignored. A key or
value longer than 128 characters (hawkBit's limit) fails the whole request with
`400`.

## Artifact download & Range

The artifact download endpoint honors HTTP `Range` (RFC 9110 §14) so an
interrupted download resumes with a `206 Partial Content` response rather than
restarting.

- `bytes=a-b`, `bytes=a-` and suffix `bytes=-n` (the last `n` bytes) are served
  as a single part with `Content-Range`.
- Several comma-separated ranges are answered with one `206` of type
  `multipart/byteranges`, one part per range, each with its own
  `Content-Range`. This is what SWUpdate's delta handler sends (up to
  `max-ranges` per request, default 10) when it fetches zchunk chunks from a
  `.zck` artifact.
- Parts come back in the order they were requested. A range that overlaps or
  directly follows the one before it is merged into it; if that leaves a single
  range, the response is a plain single-part `206`.
- If no range overlaps the artifact, the response is `416` with
  `Content-Range: bytes */<size>`.
- A malformed header, a unit other than `bytes`, a request needing more than
  64 parts after merging, or ranges that add up to more than the artifact's
  size (overlaps) are ignored, and the whole artifact is sent with `200`.

### `download-http` vs `download`

Each artifact carries up to two link families, following hawkBit's convention:
`download-http` / `md5sum-http` are the plain-HTTP URLs, `download` / `md5sum`
the HTTPS ones. Clients pick one and take the scheme from the href itself — the
Zephyr hawkbit client uses `download-http`.

raptor only advertises a genuinely different plain-HTTP URL when you have told it
one is reachable, via `[ddi] artifact_http_url`:

```toml
url = "https://ota.example.com"
[ddi]
artifact_http_url = "http://dl.example.com:8088"
```

| Config | `download-http` | `download` |
|---|---|---|
| `url` http, no `artifact_http_url` | the `url` (http) | *(absent)* |
| `url` https, no `artifact_http_url` | the `url` (https) | the `url` (https) |
| `url` https + `artifact_http_url` | `artifact_http_url` (http) | the `url` (https) |

The middle row is why `download-http` can carry an `https://` href: on a TLS-only
deployment there is no plain-HTTP port to point at, and emitting one anyway would
break every client that follows the link. Set `artifact_http_url` when you want
device downloads to bypass TLS.

## Diagnostics (raptor extension)

Crash and reboot reports and heartbeats, under `/{tenant}/diag/v1/{controllerId}` rather than
hawkBit's `controller/v1`. Authenticated like every DDI request. These routes
exist only with [`[diagnostics] enabled = true`](configuration.md#diagnostics--crash-and-reboot-reports),
and are handled in `raptor/src/api/diag.rs`. See
[Crash & Reboot Reports](../guides/diagnostics.md) for upload scripts.

| Method | Path (under `/{tenant}/diag/v1/{cid}`) | Body |
|---|---|---|
| `POST` | `/crashes` | `multipart/form-data`, see below |
| `POST` | `/reboots` | JSON, see [below](#reboot-body) |
| `POST` | `/heartbeats` | JSON, see [below](#heartbeat-body) |

All answer `201` with `{"id": 17}`.

| Code | When |
|---|---|
| `400` | malformed report; nothing is stored |
| `401` | bad or missing credentials |
| `404` | diagnostics is off, or the target does not exist (a report never registers one) |
| `429` | the target's hourly crash or heartbeat limit is reached, or a crash's part is too large; nothing is stored. With `Retry-After` it is the hourly limit: send the report again after that many seconds. Without it a part is too large and never will fit: drop the report |

raptor may refuse a report before it has all of it. It then discards up to 65 MiB
of the rest, for at most 60 seconds, before it answers, so a client that sends
everything first still gets the answer. Beyond that it answers and closes the
connection, and the client may only see the connection break. A `401`, or any
answer that comes before the `100 Continue` a client asked for, is not delayed.

### Sending a report again

A device that got no answer can't tell whether its report arrived. Give each
report its own `report_id`, a UUID such as
`123e4567-e89b-42d3-a456-426614174000`, and send the same one with every retry.
If raptor already has a report of that kind with that id from the target, it
answers `201` with the first report's `id`, stores nothing and counts nothing.

- Without a `report_id` every request is a new report. A heartbeat must have one.
- **Send the `manifest` part first.** A repeat is then recognised even while the
  target is at its hourly limit, and its attachment is not stored again. Sent
  later, a repeat at the limit gets the `429`.
- raptor knows an id for as long as it keeps the report, so not past
  [`retention_days`, `heartbeat_retention_days` or `max_total_bytes`](configuration.md#diagnostics--crash-and-reboot-reports).
  A heartbeat repeated after that is stored again, but its time is not counted again.
- An id used again for a different report still gets the first one's answer, and
  the new report is lost. raptor logs a warning with both ids.

### Crash parts

| Part | Required | Content |
|---|---|---|
| `manifest` | yes | JSON, at most 64 KiB |
| `coredump` | one of these two, or both | a gzipped ELF core |
| `stacktrace` | | a JSON object; its first byte must be `{` |
| `log` | no | the last log lines, any format, at most 1 MiB |

Parts may come in any order, but [`manifest` is best first](#sending-a-report-again). `coredump` and `stacktrace` are each limited by
`max_attachment_size`; if either is too large the whole report is refused.
raptor checks how they start but not the rest. A report with a stacktrace that
has [frames](#stacktrace-frames) is grouped by them, with or without a core.

| Manifest key | Type | Required | Description |
|---|---|---|---|
| `boot_id` | string | yes | identifies the boot, at most 64 characters |
| `time` | integer | yes | when it crashed, epoch milliseconds |
| `program` | string | yes | what crashed, usually the path; at most 256 characters |
| `uptime_ms` | integer | no | system uptime at the crash |
| `signal` | integer | no | signal number |
| `software_version` | string | no | what the device was running, at most 128 characters; [decides which set](#which-set-a-report-counts-against) the crash counts against |
| `build_ids` | string list | no | GNU build-ids of the program and its libraries, in hex; at most 512 |
| `report_id` | string | no | UUID, makes the report [safe to send again](#sending-a-report-again) |

Other manifest keys are ignored.

### Stacktrace frames

Optional. raptor reads these keys from a `stacktrace` of up to 1 MiB to
[group crashes](../guides/diagnostics.md#crash-groups), and ignores all others:

```jsonc
{
  "threads": [{
    "crashed": true,              // without it, the first thread is used
    "frames": [                   // innermost first; the top 10 count
      { "module": "/usr/lib/libfoo.so.1", "offset": "0x1234" },
      { "pc": "0x5581c0a04040" }  // looked up in "modules"
    ]
  }],
  "modules": [                    // only needed for "pc"
    { "path": "/usr/bin/app", "base": "0x5581c0a00000", "end": "0x5581c0a10000" }
  ]
}
```

A frame is either `module` and `offset`, or an absolute `pc`. `base` is the
lowest address the module is mapped at and `end` the first address after it, so
an offset is `pc - base`. Addresses are integers or `"0x..."` strings; prefer
strings, since many JSON tools round large integers. A frame outside every module
still counts, without its address. A stacktrace in any other shape is accepted
and grouped by program and signal.

### Reboot body

| Key | Type | Required | Description |
|---|---|---|---|
| `reason` | string | yes | one of the [reasons](#reboot-reasons) |
| `boot_id` | string | yes | identifies the boot, at most 64 characters |
| `time` | integer | yes | epoch milliseconds |
| `software_version` | string | no | what the device was running, as for a crash |
| `report_id` | string | no | as for a crash |

Other keys are ignored.

### Which set a report counts against

If `software_version` equals the `version` of the target's installed set, or of
the set in its open action, the report counts against that set; the installed one
if both match. Otherwise, and without a `software_version`, it counts against the
installed set. Surrounding whitespace is ignored.

### Reboot reasons

`unknown`, `power_on`, `user_shutdown`, `user_reset`, `software_reset`,
`button_reset`, `pin_reset`, `firmware_update`, `firmware_update_failed`,
`low_power`, `brown_out`, `deep_sleep`, `debugger`, `self_test`,
`hardware_watchdog`, `software_watchdog`, `kernel_panic`, `assertion`,
`cpu_fault`, `memory_fault`, `clock_fault`, `security_fault`,
`over_temperature`.

Reboots are not rate limited. A retry without a [`report_id`](#sending-a-report-again)
is stored again.

### Heartbeat body

```json
{"report_id": "123e4567-e89b-42d3-a456-426614174000", "boot_id": "5f0c",
 "time": 1700000000000, "software_version": "1.4.0",
 "duration_ms": 3600000, "uptime_ms": 86400000, "crashes": 0,
 "metrics": {"memory_used_pct": 41.5}}
```

Says that the device was up for `duration_ms` until `time`, which
[measures its crash-free hours](../guides/diagnostics.md#crash-free-hours). Send
one about every hour, each starting where the last one ended.

| Key | Type | Required | Description |
|---|---|---|---|
| `report_id` | string | yes | UUID, see [sending a report again](#sending-a-report-again) |
| `boot_id` | string | yes | identifies the boot, at most 64 characters |
| `time` | integer | yes | end of the interval on the device's clock, epoch milliseconds |
| `duration_ms` | integer | yes | how long the device was up in it, at most 24 hours, from a clock that setting the time doesn't change |
| `crashes` | integer | yes | crashes in the interval. Any number but `0` makes it not crash-free; crashes are counted from crash reports only |
| `uptime_ms` | integer | no | time since boot at `time` |
| `software_version` | string | no | what the device was running, as for a crash. A late heartbeat may also name a set the device ran before |
| `metrics` | object | no | names of at most 64 characters to finite numbers, at most 32 |

Other keys are ignored. At most
[`max_heartbeats_per_hour`](configuration.md#diagnostics--crash-and-reboot-reports)
are taken from a target; wait for `Retry-After` and go on.
