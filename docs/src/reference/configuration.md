# Configuration Reference

raptor reads a TOML file (default `raptor.toml`, override with
`serve --config <path>`). Every key can be overridden by a `RAPTOR_*`
environment variable; nested tables use a `__` separator (e.g.
`RAPTOR_DDI__ANONYMOUS`).

## Top level

| Key | Type | Default | Description |
|---|---|---|---|
| `bind` | socket addr | `0.0.0.0:8088` | address the HTTP server listens on |
| `database_url` | string | *(required)* | `sqlite://…` or `postgres://…`; selects the backend |
| `artifact_dir` | path | *(required)* | root of the content-addressed artifact store; with `[storage] backend = "s3"` it only holds uploads in flight |
| `max_artifact_size` | integer (bytes) | `1073741824` (1 GiB) | maximum artifact upload size |
| `url` | string | *(unset)* | external base URL for `_links`; derived from the `Host` header when unset |
| `rollout_eval_interval_secs` | integer | `5` | how often the background evaluator / auto-assign sweep runs |
| `rollout_approval_enabled` | bool | `false` | gate new rollouts behind an operator approval (`waiting_for_approval`); reported as hawkBit's `rollout.approval.enabled` |
| `auto_assignment_approval_enabled` | bool | `false` | gate new [auto-assignments](../guides/target-filters.md#auto-assignments) behind an operator approval (`waiting_for_approval`); reported as hawkBit's `auto.assignment.approval.enabled` |
| `tenant` | string | `DEFAULT` | tenant name this instance answers to on the DDI `/{tenant}/controller/...` and Management API `/{tenant}/rest/...` path segment (matched case-insensitively); any other segment gets `404` |

## `[quota]` — per-entity growth caps

Mirrors hawkBit's quotas (`hawkbit.server.security.dos.*`), with its default
values. These bound unbounded growth — a chatty device appending action-status
rows forever, a runaway upload loop — rather than rate-limiting requests. A
breach is rejected with `429 Too Many Requests` and hawkBit's
`hawkbit.server.error.quota.tooManyEntries` error code.

**Set a key to `0` to disable that quota.** This matches hawkBit, which treats
any limit `<= 0` as unlimited.

| Key | Default | Caps |
|---|---|---|
| `max_status_entries_per_action` | `1000` | status entries a device may report against one action |
| `max_messages_per_action_status` | `50` | messages a device may attach to one reported status |
| `max_attribute_entries_per_target` | `100` | attributes a device may report about itself |
| `max_metadata_entries_per_target` | `100` | metadata entries per target |
| `max_metadata_entries_per_software_module` | `100` | metadata entries per software module |
| `max_metadata_entries_per_distribution_set` | `100` | metadata entries per distribution set |
| `max_artifacts_per_software_module` | `50` | artifacts per software module |
| `max_software_modules_per_distribution_set` | `100` | modules per distribution set |
| `max_rollout_groups_per_rollout` | `500` | deployment groups per rollout |
| `max_targets_per_rollout_group` | `20000` | targets in any one rollout group |

The two device-reported caps apply only to what a *device* sends over DDI.
raptor's own status entries — "rollout stopped", "superseded by a new
assignment" — are never capped, so a device that has exhausted its quota cannot
stop the server recording why its action was cancelled.

`max_status_entries_per_action` also exempts feedback that *closes* an action
(`closed`, `canceled`, a `downloadonly` action's `downloaded`, and a cancel's
`closed`/`rejected`). Without that carve-out a device that spent its budget on
progress reports could never file its terminal one, leaving the action active
forever with no way to close it. hawkBit does the same, checking the count only
for intermediate statuses.

Artifact *size* is capped separately by the top-level `max_artifact_size`.

## `[artifacts]` — artifact inspection

| Key | Type | Default | Description |
|---|---|---|---|
| `inspect_mcuboot` | bool | `false` | on upload, read an MCUboot image's header and TLVs and record its version and signing-key hash as module metadata (`mcuboot.version`, `mcuboot.keyhash`); see [MCUboot images](../guides/modules-artifacts.md#mcuboot-images-signing-key-and-version) |

```toml
[artifacts]
inspect_mcuboot = true
```

Each MCUboot upload then overwrites the module's `mcuboot.version` and
`mcuboot.keyhash`, including values set by hand, and sets them not visible to
devices (`targetVisible: false`). Keep hand-written metadata under other keys.

## `[cleanup]` — automatic action cleanup

Deletes closed actions past a retention window, along with their status
history. `action_status` is the one table that otherwise grows without bound:
quotas cap how much history any *single* action can accumulate, but nothing
caps how many actions a fleet accumulates over years of updates.

Off by default — deleting deployment history is not something to start doing to
an existing installation unasked.

| Key | Type | Default | Description |
|---|---|---|---|
| `enabled` | bool | `false` | run the sweep at all |
| `action_expiry_days` | integer | `30` | how long a closed action is kept, from when it was last modified |
| `action_statuses` | list | `["finished", "downloaded", "error", "canceled"]` | which statuses may be deleted |
| `interval_secs` | integer | `3600` | how often the sweep runs |

```toml
[cleanup]
enabled = true
action_expiry_days = 90
```

An **active action is never eligible**, whatever `action_statuses` says — a
device can hold a listed status while its action is still live, and deleting it
would strand that device holding an action id the server no longer knows. Deletion is
batched — 1000 actions per statement, up to 10k per sweep — so a long-neglected
instance drains over successive sweeps rather than in one enormous statement.
(hawkBit bounds its own cleanup the same way, but at one batch per run.)

Rollout progress is unaffected. `totalTargetsPerStatus` is derived by counting
actions, so deleting a finished one would walk a completed rollout's targets
back to `scheduled` — reporting as though the deployment had never run. raptor
records each group's purged outcomes before the rows go and folds them back in.
(hawkBit has this drift and tolerates it; raptor does not.)

The two hawkBit tenant config keys are reported on
`/rest/v1/system/configs`: `action.cleanup.auto.expiry` (milliseconds, `-1`
when disabled) and `action.cleanup.auto.status`.

## `[retention]` — release retention

Keeps the newest `keep_releases` releases of each distribution-set **name** and
hard-deletes everything older, freeing the artifact storage it held. A raptor
extension: hawkBit has no equivalent, so nothing here is reported on
`/rest/v1/system/configs`.

Off by default, because it deletes releases and their artifacts outright.
Setting `keep_releases` is what turns it on. There is no `enabled` flag:
leave `keep_releases` unset and every release is kept.

| Key | Type | Default | Description |
|---|---|---|---|
| `keep_releases` | integer | *(unset)* | valid sets kept per name, newest by creation time; at least 1. Unset keeps everything |
| `interval_secs` | integer | `3600` | how often the sweep runs |

```toml
[retention]
keep_releases = 5   # keep the 5 newest releases of each name, delete older ones
```

Releases are ranked by **creation time**, not by version string, because
version strings aren't reliably comparable. Sets that were never deployed still
count towards `keep_releases`. Invalidated sets don't, so an invalidated release
never takes up a rollback slot. Every set older than the oldest kept one is
retired, invalid or not. An invalidated set newer than that stays until enough
valid releases have followed it. A name with fewer than `keep_releases` valid
sets loses nothing.

Retiring a set:

1. **Invalidates** it with `force` and cancels its rollouts, exactly as
   `POST /distributionsets/{id}/invalidate` would.
2. **Deletes** its rollouts, its actions and their status history, and its
   metadata and tag assignments, then the set itself.
3. **Clears target references.** A target that had it installed shows nothing
   installed and goes back to `registered`. A pending assignment of it falls
   back to whatever the target has installed.
4. **Deletes every software module** that no remaining set uses, along with
   its artifacts. The blob goes from storage only when no other artifact
   shares its hash, so a module or file shared with a kept release survives.

Nothing is held back for a device still running a retired release. A device
that hasn't taken any of the last `keep_releases` releases needs attention
anyway, and assigning it a current release fixes it. Up to 50 sets are retired
per sweep, oldest first, so a first sweep over a long history drains over a few
intervals.

## `[diagnostics]` — crash and reboot reports

Lets devices send crash and reboot reports and heartbeats, kept per target. A raptor
extension, so nothing here is reported on `/rest/v1/system/configs`. See
[Crash & Reboot Reports](../guides/diagnostics.md) for the device side.

Off by default: without it the [device routes](ddi-api.md#diagnostics-raptor-extension)
answer `404`.

| Key | Type | Default | Description |
|---|---|---|---|
| `enabled` | bool | `false` | accept reports, track uptime for [crash-free hours](../guides/diagnostics.md#crash-free-hours) and run the retention sweep |
| `max_crashes_per_hour` | integer | `10` | crash reports stored per target in any hour; the next is `429` with `Retry-After` |
| `max_heartbeats_per_hour` | integer | `200` | [heartbeats](ddi-api.md#heartbeat-body) stored per target in any hour; the next is `429` with `Retry-After`. Enough for a device that was offline for a week to catch up at once |
| `max_attachment_size` | integer (bytes) | `33554432` (32 MiB) | largest core or stacktrace, each, as uploaded (compressed); beyond it is `429` |
| `retention_days` | integer | `30` | how long a crash or reboot report is kept, from when raptor received it; also how long a crash group is kept after it was last seen |
| `heartbeat_retention_days` | integer | `14` | how long a heartbeat is kept. The hours it counted for stay |
| `max_total_bytes` | integer (bytes) | `1073741824` (1 GiB) | crash data kept across **all** targets; the oldest reports go first |
| `interval_secs` | integer | `3600` | how often the retention sweep runs |

**`0` turns a limit or retention rule off**, as in `[quota]`. An unknown key is
rejected at startup.

```toml
[diagnostics]
enabled = true
max_attachment_size = 8388608   # 8 MiB
retention_days = 14
```

- The limits and retention go by raptor's clock, not the device's, which
  may be wrong after a reset.
- `max_total_bytes` is enforced by the sweep, so storage can pass it until the
  next one. It adds up attachment and log sizes; a file two reports share is
  stored once but counted twice. Because it is shared, one crashing device can
  push out others' reports; `max_crashes_per_hour` limits how fast.
- Reboot reports are a few dozen bytes each, have no hourly limit and only
  expire by age. A heartbeat is a few hundred bytes, mostly its metrics: one an
  hour from 1000 devices is 336,000 rows in 14 days.
- Tracking uptime adds a small read and write to every poll. If the database
  can't keep up, raptor gives up on it after a quarter of a second, logs a
  warning and answers the poll as usual.
- Files go to the same store as artifacts ([`[storage]`](#storage--artifact-backend)),
  and are deleted only when no artifact or other report has the same content.
- Deleting a target deletes its reports. Deleting a distribution set keeps them
  but clears their `distributionSetId`.
- Turning `enabled` off again stops the sweep too. What is stored stays, and
  stays readable.

## `[action_status_codes]` — server-written status codes

Codes the server puts on the action statuses it writes itself, for clients
and dashboards that read `code` / `lastStatusCode` (hawkBit 1.2.1's
`action.status.code.*` tenant keys). Every key is unset by default, meaning
no code. An unknown key is rejected at startup, so a typo can't be silently
ignored. Each is reported on `/rest/v1/system/configs` under its hawkBit name
(`assigned` as `action.status.code.assigned`, `auto_confirmation` as
`action.status.code.auto-confirmation`, and so on), `null` when unset.

| Key | Type | Written on |
|---|---|---|
| `assigned` | integer | the initial `running` status of an assignment that doesn't wait for confirmation |
| `wait_for_confirmation` | integer | the initial `wait_for_confirmation` status |
| `auto_confirmation` | integer | an assignment to a target with auto-confirm on, and waiting actions confirmed when auto-confirm is activated |
| `canceling` | integer | every server-side cancel request: an operator cancel, a soft DS invalidation, a rollout stop |
| `canceled` | integer | every server-side close: a force cancel, an action superseded by a new assignment, a forced DS invalidation, a rollout delete |
| `retrieved` | integer | a `retrieved` status when the device fetches `deploymentBase` or `cancelAction` |
| `download` | integer | a `download` status when the device downloads a whole artifact |
| `offline_assigned` | integer | never (see below) |
| `skipped` | integer | never (see below) |

A written code also becomes the action's `lastStatusCode`, with three
exceptions taken from hawkBit: `download` never changes it, `retrieved` doesn't
while the action is canceling, and only the first `retrieved` of an action
changes it, so a re-fetch after device feedback keeps the device's code.

Unlike hawkBit, raptor writes `retrieved` and `download` statuses **only when
their code is set**; it never recorded them before, so an existing setup's
history doesn't change. A device re-fetching the same action adds no
`retrieved` status while the newest one already is, and a `Range` request
writes no `download` status. raptor has no offline assignment and creates no
skipped rollout actions, so `offline_assigned` and `skipped` are accepted and
reported but never written.

Name and describe the codes your devices report in the
[action status code catalogue](management-api.md#action-status-codes).

```toml
[action_status_codes]
assigned = 1000
canceling = 1001
canceled = 1002
```

## `[ddi]` — device-facing API

| Key | Type | Default | Description |
|---|---|---|---|
| `anonymous` | bool | `false` | disable all DDI auth (dev only) |
| `gateway_token` | string | *(unset)* | shared token; enables auto-registration |
| `polling_interval` | string | `00:05:00` | poll sleep advertised to devices — see [Polling time overrides](#polling-time-overrides) below |
| `confirmation_flow` | bool | `false` | require confirmation before a deployment starts |
| `auto_confirm_default` | bool | `false` | give newly created targets `autoConfirm`, so `confirmation_flow` can't strand confirmation-unaware clients |
| `artifact_http_url` | string | *(unset)* | plain-HTTP base advertised in the DDI `download-http` links; unset means they reuse `url` |
| `trusted_proxy_header` | string | *(unset)* | header to read the device address from behind a reverse proxy, e.g. `x-forwarded-for`; unset uses the socket peer |
| `version_attribute` | string | *(unset)* | `configData` attribute holding the version the device runs, checked against its installed set's `version` — see [Checking the running version](../guides/reporting-success.md#checking-the-running-version); unset turns the check off |

### `[ddi.header_auth]` — certificate authentication

Device authentication from headers a TLS-terminating proxy sets after
verifying the client certificate (hawkBit's header authentication). See
[Certificate authentication](../guides/authentication.md#certificate-authentication-mtls-via-a-reverse-proxy).
Reported to clients as `authentication.header.enabled` and
`authentication.header.authority` on `/rest/v1/system/configs`.

| Key | Type | Default | Description |
|---|---|---|---|
| `enabled` | bool | `false` | accept the headers as device credentials |
| `controller_id_header` | string | `X-Controller-Id` | header carrying the verified controller id; must equal the path's `controllerId` |
| `authority_header` | string | `X-Authority` | header naming the verifying authority: a `,`/`;` list, or `<name>-0`, `<name>-1`, … |
| `trusted_authorities` | list | `[]` | authorities to trust, compared case-insensitively; **required** when `enabled` (startup fails otherwise) |
| `trusted_proxies` | list of IPs | `[]` | socket peers allowed to send the headers; empty accepts any peer. A non-IP entry fails startup |
| `auto_register` | bool | `true` | register an unknown controller that authenticates this way |

### Polling time overrides

`polling_interval` accepts hawkBit's `pollingTime` grammar (hawkBit 0.10,
[PR #2533](https://github.com/eclipse-hawkbit/hawkbit/pull/2533)): a default
interval, optionally followed by ordered `<RSQL> -> <interval>` override
rules, evaluated in written order — first match wins:

```
<default>[, <RSQL> -> <interval>]*
```

Each interval is `HH:MM:SS`, optionally with `~NN%` jitter (`NN` 0–99):
raptor draws fresh randomness on every poll response, matching hawkBit
exactly, so a device's advertised sleep can vary poll to poll rather than
settling on one value.

```toml
[ddi]
polling_interval = "00:05:00, group==eu -> 00:00:30~10%, updateStatus!=in_sync -> 00:02:00"
```

- The bare `HH:MM:SS` form (no rules) is unchanged from before this feature
  and behaves identically.
- Override filters use **raptor's own FIQL dialect** — the same one every
  `q=` parameter accepts — not hawkBit's fuller Spring RSQL grammar. In
  particular, whitespace around the operator is **not** tolerated: write
  `group==eu`, not hawkBit's own doc example `group == 'eu'`. A rule that
  fails to parse is rejected at startup (see below), not silently ignored.
- raptor does **not** support hawkBit's multi-day (`d+:HH:mm:ss`) or
  ISO-8601 (`P2DT3H4M`) interval forms — the incident-shaped use case this
  exists for ("poll this device faster while I'm watching it") doesn't need
  day-scale intervals.
- A malformed `polling_interval` — bad grammar, or a rule referencing a
  filter field raptor doesn't recognize — fails `raptor serve` at startup
  with an error, rather than surfacing on a device's poll.
- **Known limitation, inherited from hawkBit:** the Management API's
  `pollStatus.overdue` is always computed from the *default* interval, even
  for a target currently matched by an override rule. hawkBit's own release
  notes call this out as an accepted inaccuracy rather than a bug to fix.

## `[storage]` — artifact backend

Where artifact blobs live. Omit the section to keep them on local disk under
`artifact_dir` (the default and the behaviour of every earlier release).

| Key | Type | Default | Description |
|---|---|---|---|
| `backend` | `"fs"` \| `"s3"` | `"fs"` | local disk, or an S3-compatible bucket configured in `[storage.s3]` |

### `[storage.s3]`

Any S3-compatible store: AWS S3, or a self-hosted one such as RustFS, MinIO,
Garage, Ceph RGW or TrueNAS. The defaults are chosen for self-hosted stores.

| Key | Type | Default | Description |
|---|---|---|---|
| `endpoint` | URL | *(required)* | S3 API base URL, e.g. `https://s3.lan:9000` |
| `bucket` | string | *(required)* | bucket name; must already exist |
| `access_key` | string | *(required)* | access key ID |
| `secret_key` | string | *(required)* | secret key — prefer `RAPTOR_STORAGE__S3__SECRET_KEY` |
| `region` | string | `"us-east-1"` | region used for request signing; self-hosted stores accept any value |
| `prefix` | string | `""` | key prefix inside the bucket, e.g. `"raptor/"` |
| `path_style` | bool | `true` | `endpoint/bucket/key` addressing; set `false` for AWS virtual-hosted buckets |
| `ca_cert` | path | *(none)* | PEM file of extra CA certificate(s) to trust, for a private CA or self-signed endpoint; added to the system roots |
| `part_size` | integer (bytes) | `16777216` (16 MiB) | multipart part size (minimum 5 MiB); smaller blobs are a single PUT |

Blobs are keyed `<prefix><sha256[0..2]>/<sha256>`, the same layout as on disk.
raptor still serves every download itself (devices never talk to the bucket),
so DDI authentication, `Range` requests and download progress behave exactly as
with local storage. The bucket is checked with a `HEAD` request at startup, so
bad credentials or a missing bucket stop `raptor serve` immediately.

Uploads are spooled to `<artifact_dir>/.tmp` while they are hashed, then sent to
the bucket, so `artifact_dir` needs room for the largest upload in flight.

To move an existing deployment from `fs` to `s3`, run
[`raptor storage-backfill`](./cli.md#raptor-storage-backfill) and then switch
`backend`.

## `[mgmt]` — Management API / web console

| Key | Type | Default | Description |
|---|---|---|---|
| `username` | string | *(required)* | admin username |
| `password_hash` | string | *(required)* | argon2id hash from `raptor hash-password` |

### `[mgmt.oidc]` — single sign-on

Optional. Its presence turns on OIDC; it requires `url`. See
[Authentication](../guides/authentication.md#single-sign-on-oidc).

| Key | Type | Default | Description |
|---|---|---|---|
| `issuer` | URL | *(required)* | provider issuer; discovery is fetched from `<issuer>/.well-known/openid-configuration` |
| `client_id` | string | *(required)* | OIDC client ID |
| `client_secret` | string | *(required)* | client secret; prefer `RAPTOR_MGMT__OIDC__CLIENT_SECRET` |
| `audience` | string | `client_id` | `aud` a bearer token must contain |
| `scopes` | string list | `["openid", "profile"]` | scopes requested at console sign-in |
| `role_claim` | string | *(required)* | claim holding group or role names (string or array) |
| `admin_values` | string list | `[]` | claim values that grant `admin` |
| `read_only_values` | string list | `[]` | claim values that grant `read_only`; at least one of the two lists must be non-empty |
| `username_claim` | string | `"preferred_username"` | claim that names the user |

## `[otel]` — OpenTelemetry export

Only read by a build with the `otel` feature; other builds parse and ignore it.
The section's presence turns on OTLP export of traces, metrics and logs; stdout
logging carries on unchanged.

| Key | Type | Default | Description |
|---|---|---|---|
| `endpoint` | URL | *(required)* | OTLP collector, e.g. `http://localhost:4317` (gRPC) or `http://localhost:4318` (HTTP) |
| `service_name` | string | `"raptor"` | `service.name` on every span, metric and log |
| `protocol` | `"grpc"` \| `"http"` | `"grpc"` | OTLP wire protocol |
| `sample_ratio` | float 0.0–1.0 | *(unset)* | fraction of traces raptor starts itself to sample; unset samples everything, or whatever `OTEL_TRACES_SAMPLER` says. Out-of-range values stop startup |
| `[otel.headers]` | table | empty | extra headers for the collector, e.g. `authorization`; sent as gRPC metadata or HTTP headers |

With export on, a request carrying a W3C `traceparent` header joins the
caller's trace, and its sampling decision wins over `sample_ratio`. `RUST_LOG`
decides which spans and logs are exported as well as printed: under the default
filter, per-request `tower_http` spans are at `debug` and so are not exported;
set `RUST_LOG=raptor=info,tower_http=debug` to export them. The OpenTelemetry
SDK's own warnings and errors, such as a failing export, are printed to stdout
but never exported.

## Example

```toml
bind = "0.0.0.0:8088"
database_url = "postgres://raptor:raptor@localhost/raptor"
artifact_dir = "/var/lib/raptor/artifacts"
max_artifact_size = 2147483648            # 2 GiB
url = "https://raptor.example.com"
rollout_eval_interval_secs = 10
rollout_approval_enabled = false
auto_assignment_approval_enabled = false

[quota]
max_artifacts_per_software_module = 20
max_status_entries_per_action = 0          # unlimited

[storage]
backend = "s3"

[storage.s3]
endpoint = "https://rustfs.lan:9000"
bucket = "raptor"
access_key = "raptor"
# secret_key from RAPTOR_STORAGE__S3__SECRET_KEY
ca_cert = "/etc/raptor/lan-ca.pem"

[ddi]
anonymous = false
gateway_token = "shared-registration-secret"
polling_interval = "00:05:00"
confirmation_flow = true

[mgmt]
username = "admin"
password_hash = "$argon2id$v=19$m=19456,t=2,p=1$..."

[otel]                                     # needs a build with --features otel
endpoint = "http://otel-collector:4317"
sample_ratio = 0.1                         # 10% of new traces
```

## Environment overrides

```bash
RAPTOR_BIND=127.0.0.1:9090
RAPTOR_DATABASE_URL=sqlite://raptor.db?mode=rwc
RAPTOR_DDI__ANONYMOUS=true
RAPTOR_DDI__GATEWAY_TOKEN=super-secret
RAPTOR_MGMT__PASSWORD_HASH='$argon2id$...'
RAPTOR_STORAGE__S3__ACCESS_KEY=raptor
RAPTOR_STORAGE__S3__SECRET_KEY=s3-secret
```

Environment values take precedence over the TOML file — the recommended way to
inject secrets.
