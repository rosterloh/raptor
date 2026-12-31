//! `Config`: deserialized from `raptor.toml` (and `RAPTOR_`-prefixed env
//! overrides) via figment. Owns only parsing/defaults — no validation beyond
//! what `serde` gives for free, and no I/O besides the file/env sources.

use figment::Figment;
use figment::providers::{Env, Format, Toml};
use serde::Deserialize;
use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Deserialize)]
pub struct Config {
    #[serde(default = "default_bind")]
    pub bind: SocketAddr,
    pub database_url: String,
    /// Root of the local artifact store. With `[storage] backend = "s3"` the
    /// blobs live in the bucket instead, and this directory only holds uploads
    /// in flight (spooled here while they are hashed).
    pub artifact_dir: PathBuf,
    /// Where artifact blobs are kept. Local disk under `artifact_dir` unless
    /// configured otherwise.
    #[serde(default)]
    pub storage: StorageConfig,
    /// Max artifact upload size in bytes.
    #[serde(default = "default_max_artifact_size")]
    pub max_artifact_size: u64,
    /// What raptor reads from uploaded artifacts. Nothing by default.
    #[serde(default)]
    pub artifacts: ArtifactsConfig,
    /// External base URL used in _links; derived from the Host header when unset.
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub ddi: DdiConfig,
    pub mgmt: MgmtConfig,
    /// Tenant name this instance answers to on the DDI `/{tenant}/controller/v1/...`
    /// and Management API `/{tenant}/rest/v1/...` path segments. Requests
    /// naming any other tenant are rejected —
    /// raptor is single-tenant by design (run one instance per fleet); see
    /// openspec/changes/archive/2026-08-26-multi-tenancy/design.md. Compared
    /// case-insensitively, since Zephyr's `CONFIG_HAWKBIT_TENANT` defaults to
    /// `"default"`.
    #[serde(default = "default_tenant")]
    pub tenant: String,
    /// How often the rollout group-threshold evaluator runs, in seconds.
    #[serde(default = "default_rollout_eval_interval_secs")]
    pub rollout_eval_interval_secs: u64,
    /// When true, a newly created rollout lands in `waiting_for_approval` and
    /// cannot be started until an operator approves it. Mirrors hawkBit's
    /// `rollout.approval.enabled` tenant flag, which is what this value is
    /// reported as on `/rest/v1/system/configs`. Off by default, so rollouts
    /// stay directly startable unless an operator asks for the gate.
    #[serde(default)]
    pub rollout_approval_enabled: bool,
    /// When true, a new auto-assignment lands in `waiting_for_approval` and
    /// assigns nothing until an operator approves it. hawkBit's
    /// `auto.assignment.approval.enabled` tenant flag. Off by default.
    #[serde(default)]
    pub auto_assignment_approval_enabled: bool,
    /// Per-entity growth caps, mirroring hawkBit's quotas. Every key defaults
    /// to hawkBit's own default, and `0` means unlimited.
    #[serde(default)]
    pub quota: QuotaConfig,
    /// Automatic deletion of old closed actions. Off by default.
    #[serde(default)]
    pub cleanup: CleanupConfig,
    /// Keep only the newest N releases of each distribution set name and
    /// hard-delete the rest. Off by default.
    #[serde(default)]
    pub retention: RetentionConfig,
    /// Crash and reboot reports from devices. Off by default.
    #[serde(default)]
    pub diagnostics: DiagnosticsConfig,
    /// Codes the server writes on the action statuses it creates itself
    /// (hawkBit's `action.status.code.*` tenant keys). All unset by default.
    #[serde(default)]
    pub action_status_codes: ActionStatusCodesConfig,
    /// OpenTelemetry (OTLP) export. Absent by default; when present with an
    /// endpoint, traces/metrics/logs are shipped to the collector. Requires the
    /// `otel` build feature — without it, this section is parsed but ignored.
    #[serde(default)]
    pub otel: Option<OtelConfig>,
}

/// `[artifacts]`: optional inspection of uploaded artifact contents.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct ArtifactsConfig {
    /// Parse an MCUboot image's header and TLVs on upload and record its
    /// version and signing-key hash as module metadata. Off by default.
    #[serde(default)]
    pub inspect_mcuboot: bool,
}

/// `[action_status_codes]`: the code written on each kind of status the
/// server records itself, and as the action's `lastStatusCode` (except
/// `download`). Unset means no code, as in hawkBit. Unlike hawkBit, raptor
/// only records `retrieved` and `download` statuses at all when their code is
/// set. It has no offline assignment and creates no skipped rollout actions,
/// so `offline_assigned` and `skipped` are reported but never written.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ActionStatusCodesConfig {
    pub assigned: Option<i32>,
    pub offline_assigned: Option<i32>,
    pub skipped: Option<i32>,
    pub retrieved: Option<i32>,
    pub download: Option<i32>,
    pub auto_confirmation: Option<i32>,
    pub wait_for_confirmation: Option<i32>,
    pub canceling: Option<i32>,
    pub canceled: Option<i32>,
}

impl ActionStatusCodesConfig {
    /// Each setting with its hawkBit tenant key, for `/rest/v1/system/configs`.
    pub fn hawkbit_keys(&self) -> [(&'static str, Option<i32>); 9] {
        [
            ("action.status.code.assigned", self.assigned),
            ("action.status.code.offline-assigned", self.offline_assigned),
            ("action.status.code.skipped", self.skipped),
            ("action.status.code.retrieved", self.retrieved),
            ("action.status.code.download", self.download),
            (
                "action.status.code.auto-confirmation",
                self.auto_confirmation,
            ),
            (
                "action.status.code.wait-for-confirmation",
                self.wait_for_confirmation,
            ),
            ("action.status.code.canceling", self.canceling),
            ("action.status.code.canceled", self.canceled),
        ]
    }
}

/// `[storage]`: which backend holds artifact blobs.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct StorageConfig {
    #[serde(default)]
    pub backend: StorageBackend,
    /// Required when `backend = "s3"`, ignored otherwise.
    #[serde(default)]
    pub s3: Option<S3Config>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum StorageBackend {
    /// Content-addressed files under `artifact_dir` (the default).
    #[default]
    Fs,
    /// An S3-compatible bucket (AWS, RustFS, MinIO, Garage, Ceph RGW, ...).
    S3,
}

/// `[storage.s3]`: an S3-compatible bucket. Defaults suit a self-hosted store
/// (path-style addressing, `us-east-1` signing region); set `path_style =
/// false` for AWS virtual-hosted buckets. Credentials can come from the
/// environment instead of the file: `RAPTOR_STORAGE__S3__ACCESS_KEY` /
/// `RAPTOR_STORAGE__S3__SECRET_KEY`.
#[derive(Clone, Deserialize)]
pub struct S3Config {
    /// Base URL of the S3 API, e.g. `https://s3.lan:9000`.
    pub endpoint: String,
    pub bucket: String,
    /// Region used for request signing. Self-hosted stores accept any value;
    /// `us-east-1` is what most of them expect by default.
    #[serde(default = "default_s3_region")]
    pub region: String,
    pub access_key: String,
    pub secret_key: String,
    /// Key prefix inside the bucket, e.g. `raptor/`. Blobs are stored at
    /// `<prefix><sha256[0..2]>/<sha256>`, mirroring the on-disk layout.
    #[serde(default)]
    pub prefix: String,
    /// `https://endpoint/bucket/key` (true) rather than
    /// `https://bucket.endpoint/key` (false). Self-hosted stores generally
    /// need path style, so it is the default.
    #[serde(default = "default_true")]
    pub path_style: bool,
    /// PEM file with extra CA certificate(s) to trust for the endpoint, for a
    /// store behind a private CA or a self-signed certificate. Added to the
    /// system roots, not a replacement for them.
    #[serde(default)]
    pub ca_cert: Option<PathBuf>,
    /// Multipart upload part size in bytes (S3's minimum is 5 MiB). Objects
    /// no larger than this go up in a single PUT.
    #[serde(default = "default_s3_part_size")]
    pub part_size: u64,
}

// Hand-written so the secret key never lands in a log line via `{:?}`.
impl std::fmt::Debug for S3Config {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("S3Config")
            .field("endpoint", &self.endpoint)
            .field("bucket", &self.bucket)
            .field("region", &self.region)
            .field("access_key", &self.access_key)
            .field("secret_key", &"<redacted>")
            .field("prefix", &self.prefix)
            .field("path_style", &self.path_style)
            .field("ca_cert", &self.ca_cert)
            .field("part_size", &self.part_size)
            .finish()
    }
}

fn default_s3_region() -> String {
    "us-east-1".into()
}

fn default_true() -> bool {
    true
}

fn default_s3_part_size() -> u64 {
    16 * 1024 * 1024
}

/// hawkBit's per-entity quotas (`hawkbit.server.security.dos.*`), with its
/// default values. These bound unbounded growth — a chatty device appending
/// action-status rows forever, a runaway upload loop — rather than implementing
/// a rate limit.
///
/// `0` disables a quota, matching hawkBit's own `QuotaHelper`, which treats any
/// `limit <= 0` as unlimited. Violations are reported as `429 Too Many
/// Requests` with `hawkbit.server.error.quota.tooManyEntries`.
#[derive(Debug, Clone, Deserialize)]
pub struct QuotaConfig {
    /// Status entries a device may report against one action.
    #[serde(default = "d_1000")]
    pub max_status_entries_per_action: u32,
    /// Messages a device may attach to one reported status entry.
    #[serde(default = "d_50")]
    pub max_messages_per_action_status: u32,
    /// Attributes a device may report about itself.
    #[serde(default = "d_100")]
    pub max_attribute_entries_per_target: u32,
    #[serde(default = "d_100")]
    pub max_metadata_entries_per_target: u32,
    #[serde(default = "d_100")]
    pub max_metadata_entries_per_software_module: u32,
    #[serde(default = "d_100")]
    pub max_metadata_entries_per_distribution_set: u32,
    #[serde(default = "d_50")]
    pub max_artifacts_per_software_module: u32,
    #[serde(default = "d_100")]
    pub max_software_modules_per_distribution_set: u32,
    #[serde(default = "d_500")]
    pub max_rollout_groups_per_rollout: u32,
    #[serde(default = "d_20000")]
    pub max_targets_per_rollout_group: u32,
}

impl Default for QuotaConfig {
    fn default() -> Self {
        Self {
            max_status_entries_per_action: d_1000(),
            max_messages_per_action_status: d_50(),
            max_attribute_entries_per_target: d_100(),
            max_metadata_entries_per_target: d_100(),
            max_metadata_entries_per_software_module: d_100(),
            max_metadata_entries_per_distribution_set: d_100(),
            max_artifacts_per_software_module: d_50(),
            max_software_modules_per_distribution_set: d_100(),
            max_rollout_groups_per_rollout: d_500(),
            max_targets_per_rollout_group: d_20000(),
        }
    }
}

fn d_50() -> u32 {
    50
}
fn d_100() -> u32 {
    100
}
fn d_500() -> u32 {
    500
}
fn d_1000() -> u32 {
    1000
}
fn d_20000() -> u32 {
    20000
}

/// Automatic action cleanup, mirroring hawkBit's `AutoActionCleanup`: closed
/// actions older than a retention window are deleted along with their status
/// history, which is otherwise the one table that grows without bound.
///
/// hawkBit has no `enabled` key — it infers "off" from a negative expiry or an
/// empty status set. raptor states it outright instead, because a config file
/// that lists a retention window it silently ignores is a trap. The two
/// upstream keys are still reported on `/rest/v1/system/configs` under their
/// hawkBit names.
#[derive(Debug, Clone, Deserialize)]
pub struct CleanupConfig {
    /// Off by default: deleting deployment history is not something to start
    /// doing to an existing installation without being asked.
    #[serde(default)]
    pub enabled: bool,
    /// How long a closed action is kept, in days, measured from when it was
    /// last modified.
    #[serde(default = "default_action_expiry_days")]
    pub action_expiry_days: u64,
    /// Which action statuses may be deleted. Defaults to the terminal ones
    /// hawkBit's own documentation recommends restricting this to; an active
    /// action is never eligible whatever this says.
    #[serde(default = "default_cleanup_statuses")]
    pub action_statuses: Vec<String>,
    /// How often the sweep runs, in seconds. Hourly by default — this reclaims
    /// storage on a retention window measured in days, so there is nothing to
    /// gain from running it near the rollout evaluator's cadence.
    #[serde(default = "default_cleanup_interval_secs")]
    pub interval_secs: u64,
}

impl Default for CleanupConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            action_expiry_days: default_action_expiry_days(),
            action_statuses: default_cleanup_statuses(),
            interval_secs: default_cleanup_interval_secs(),
        }
    }
}

impl CleanupConfig {
    /// Retention window in milliseconds, the unit hawkBit's
    /// `action.cleanup.auto.expiry` tenant config key is expressed in.
    pub fn expiry_millis(&self) -> i64 {
        (self.action_expiry_days as i64).saturating_mul(24 * 60 * 60 * 1000)
    }
}

fn default_action_expiry_days() -> u64 {
    30
}
fn default_cleanup_statuses() -> Vec<String> {
    vec![
        "finished".into(),
        "downloaded".into(),
        "error".into(),
        "canceled".into(),
    ]
}
fn default_cleanup_interval_secs() -> u64 {
    3600
}

/// Release retention: per distribution-set name, keep the newest
/// `keep_releases` valid sets and hard-delete everything older — its rollouts,
/// actions and history, and any software module (with its artifact blobs) that
/// no remaining set uses.
///
/// Setting `keep_releases` is what turns it on: there is deliberately no
/// `enabled` flag, because `[retention] enabled = true` reads as "keep
/// things" when what it switches on is deletion. Unset, nothing is deleted.
///
/// A raptor extension with no hawkBit equivalent, so nothing of it is reported
/// on `/rest/v1/system/configs`. Nothing is held back for targets that still
/// run a deleted release: their installed set is cleared and they show as
/// `registered` until assigned something newer.
#[derive(Debug, Clone, Deserialize)]
pub struct RetentionConfig {
    /// How many valid sets to keep per name, newest by creation time. Sets
    /// that were never deployed count. Unset (the default) keeps every
    /// release; when set it must be at least 1.
    #[serde(default)]
    pub keep_releases: Option<u32>,
    /// How often the sweep runs, in seconds.
    #[serde(default = "default_retention_interval_secs")]
    pub interval_secs: u64,
}

impl Default for RetentionConfig {
    fn default() -> Self {
        Self {
            keep_releases: None,
            interval_secs: default_retention_interval_secs(),
        }
    }
}

fn default_retention_interval_secs() -> u64 {
    3600
}

/// `[diagnostics]`: crash and reboot reports and heartbeats posted by devices under
/// `/{tenant}/diag/v1/...`. A raptor extension with no hawkBit equivalent.
/// `0` turns off any limit or retention rule, as in `[quota]`.
#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct DiagnosticsConfig {
    /// Off: the device routes don't exist and the retention sweep doesn't run.
    pub enabled: bool,
    /// Crash reports stored per target in any hour; `429` beyond.
    pub max_crashes_per_hour: u32,
    /// Largest core or stacktrace accepted, in bytes each; `429` beyond.
    pub max_attachment_size: u64,
    /// Heartbeats stored per target in any hour; `429` beyond.
    pub max_heartbeats_per_hour: u32,
    /// Days a crash or reboot report is kept, from when raptor received it.
    pub retention_days: u32,
    /// The same for heartbeats. The hours they counted for stay.
    pub heartbeat_retention_days: u32,
    /// Bytes of crash data kept across all targets; oldest reports go first.
    pub max_total_bytes: u64,
    /// How often the retention sweep runs, in seconds.
    pub interval_secs: u64,
}

impl Default for DiagnosticsConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            max_crashes_per_hour: 10,
            max_attachment_size: 32 * 1024 * 1024,
            // A week of hourly heartbeats at once, with room to spare.
            max_heartbeats_per_hour: 200,
            retention_days: 30,
            heartbeat_retention_days: 14,
            max_total_bytes: 1024 * 1024 * 1024,
            interval_secs: 3600,
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct OtelConfig {
    /// OTLP collector endpoint, e.g. `http://localhost:4317` (gRPC) or
    /// `http://localhost:4318` (HTTP). Its presence is what enables export.
    pub endpoint: String,
    /// `service.name` reported on every span/metric/log. Defaults to `raptor`.
    #[serde(default = "default_service_name")]
    pub service_name: String,
    /// OTLP wire protocol. Defaults to gRPC (the `endpoint` default port 4317).
    #[serde(default)]
    pub protocol: OtelProtocol,
    /// Extra headers sent to the collector (e.g. auth tokens for Datadog/Grafana
    /// Cloud). gRPC sends them as request metadata; HTTP as request headers.
    #[serde(default)]
    pub headers: HashMap<String, String>,
    /// Fraction (0.0–1.0) of *new* traces to sample. Requests arriving with a
    /// W3C `traceparent` follow the caller's sampling decision regardless.
    /// Unset keeps the SDK default: sample everything, overridable with
    /// `OTEL_TRACES_SAMPLER` / `OTEL_TRACES_SAMPLER_ARG`.
    #[serde(default)]
    pub sample_ratio: Option<f64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum OtelProtocol {
    #[default]
    Grpc,
    Http,
}

#[derive(Debug, Clone, Deserialize)]
pub struct DdiConfig {
    #[serde(default)]
    pub anonymous: bool,
    #[serde(default)]
    pub gateway_token: Option<String>,
    #[serde(default = "default_polling")]
    pub polling_interval: String,
    /// When true, a new assignment first requires confirmation (device- or
    /// operator-driven) before it becomes an active deployment. Mirrors
    /// hawkBit's `user.confirmation.flow.enabled` tenant flag. Off by default.
    #[serde(default)]
    pub confirmation_flow: bool,
    /// `auto_confirm` applied to newly created targets. Escape hatch for
    /// `confirmation_flow`: clients that don't implement `confirmationBase`
    /// (the mainline Zephyr hawkbit client, for one) never see a link they
    /// understand and would otherwise poll forever without installing.
    #[serde(default)]
    pub auto_confirm_default: bool,
    /// Plain-HTTP base URL to advertise in the DDI `download-http` /
    /// `md5sum-http` artifact links, e.g. `http://ota.example.com`. Set this
    /// only when plain HTTP really is reachable — devices that use
    /// `download-http` (the Zephyr hawkbit client does) will follow it. When
    /// unset, those links reuse the normal base `url`, whatever its scheme.
    #[serde(default)]
    pub artifact_http_url: Option<String>,
    /// Header carrying the real device address when raptor runs behind a reverse
    /// proxy, e.g. `x-forwarded-for` or `forwarded`. Unset by default: the
    /// header is trivially spoofable by a device, so the socket peer is used
    /// unless an operator states that a proxy is in front and rewriting it.
    #[serde(default)]
    pub trusted_proxy_header: Option<String>,
    /// Device auth by headers a TLS-terminating proxy sets from the client
    /// certificate (hawkBit's "header authentication"). Off by default.
    #[serde(default)]
    pub header_auth: HeaderAuthConfig,
    /// Device attribute (from `configData`) holding the version the device
    /// is running, compared against its installed set's `version` to catch an
    /// A/B fallback after a reported success. Unset: no cross-check.
    #[serde(default)]
    pub version_attribute: Option<String>,
}

/// `[ddi.header_auth]`. Header names and matching follow hawkBit 1.2's
/// `SecurityHeaderAuthenticator` (`hawkbit.server.ddi.security.rp.*`).
#[derive(Debug, Clone, Deserialize)]
pub struct HeaderAuthConfig {
    #[serde(default)]
    pub enabled: bool,
    /// Header carrying the controller id the proxy verified.
    #[serde(default = "default_controller_id_header")]
    pub controller_id_header: String,
    /// Header carrying the verifying authority: one `,`/`;` list, or
    /// `<name>-0`, `<name>-1`, ... when the bare header is absent.
    #[serde(default = "default_authority_header")]
    pub authority_header: String,
    /// Authorities (e.g. issuer hashes) whose word is trusted. Required when
    /// `enabled`; compared case-insensitively.
    #[serde(default)]
    pub trusted_authorities: Vec<String>,
    /// Socket peers allowed to supply these headers; empty accepts any peer.
    #[serde(default)]
    pub trusted_proxies: Vec<std::net::IpAddr>,
    /// Whether an unknown controller authenticated this way is registered.
    #[serde(default = "default_true")]
    pub auto_register: bool,
}

fn default_controller_id_header() -> String {
    "X-Controller-Id".into()
}

fn default_authority_header() -> String {
    "X-Authority".into()
}

impl Default for HeaderAuthConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            controller_id_header: default_controller_id_header(),
            authority_header: default_authority_header(),
            trusted_authorities: Vec::new(),
            trusted_proxies: Vec::new(),
            auto_register: true,
        }
    }
}

impl Default for DdiConfig {
    fn default() -> Self {
        Self {
            anonymous: false,
            gateway_token: None,
            polling_interval: default_polling(),
            confirmation_flow: false,
            auto_confirm_default: false,
            artifact_http_url: None,
            trusted_proxy_header: None,
            header_auth: HeaderAuthConfig::default(),
            version_attribute: None,
        }
    }
}

impl DdiConfig {
    /// Parses `polling_interval` into a [`PollingSchedule`]. See
    /// [`parse_polling_schedule`] for the grammar.
    pub fn polling_schedule(&self) -> Result<PollingSchedule, String> {
        parse_polling_schedule(&self.polling_interval)
    }

    /// The default interval's base duration — no jitter, no override rules.
    /// Used only for the Management API's `pollStatus.overdue` estimate,
    /// which hawkBit itself computes from the default interval regardless of
    /// which override (if any) a target currently matches — a documented
    /// upstream limitation (eclipse-hawkbit/hawkbit#2533: "overdue time is
    /// calculated according to the default polling time"), mirrored here
    /// rather than fixed, since fixing it would mean re-evaluating every
    /// target's rules on every list page just for a cosmetic figure.
    /// Falls back to 5 minutes on malformed input, matching this method's
    /// pre-override behavior.
    pub fn polling_duration(&self) -> std::time::Duration {
        self.polling_schedule()
            .map(|s| s.default.duration)
            .unwrap_or(std::time::Duration::from_secs(300))
    }
}

/// A single `HH:MM:SS` interval with an optional `~NN%` jitter, `N` in
/// `0..=99` — hawkBit's `pollingTime` grammar (PR
/// eclipse-hawkbit/hawkbit#2533), minus the `d+:HH:mm:ss` and ISO-8601
/// duration forms: raptor's incident-shaped use case ("poll this device
/// faster while I'm watching it") doesn't need day-scale intervals.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PollingInterval {
    pub duration: std::time::Duration,
    pub deviation_percent: u8,
}

impl PollingInterval {
    /// Applies `~NN%` jitter — fresh randomness on every call, matching
    /// hawkBit's own `Random.nextLong` per-evaluation behavior rather than
    /// something derived from the target (source: `PollingTime.PollingInterval
    /// #getFormattedIntervalWithDeviation`) — and formats the result as
    /// `HH:MM:SS` for the DDI poll response.
    pub fn resolve(&self) -> String {
        let millis = self.duration.as_millis() as i64;
        let jittered = if self.deviation_percent > 0 {
            use rand::RngExt;
            let max_dev = millis * self.deviation_percent as i64 / 100;
            millis + rand::rng().random_range(-max_dev..=max_dev)
        } else {
            millis
        };
        format_hhmmss(std::time::Duration::from_millis(jittered.max(0) as u64))
    }
}

/// One `<RSQL> -> <interval>` override rule, evaluated in written order —
/// first match wins.
#[derive(Debug, Clone, PartialEq)]
pub struct PollingRule {
    pub filter: String,
    pub interval: PollingInterval,
}

/// A default [`PollingInterval`] plus ordered override [`PollingRule`]s.
#[derive(Debug, Clone, PartialEq)]
pub struct PollingSchedule {
    pub default: PollingInterval,
    pub rules: Vec<PollingRule>,
}

/// Caps the number of override rules a config may declare. Rules are
/// evaluated with one indexed query each on every DDI poll (see
/// `api::ddi::root::polling_interval`); this bounds the worst case
/// for what's meant to be a handful of incident-shaped overrides, not a
/// per-device routing table.
const MAX_POLLING_RULES: usize = 20;

/// Parses hawkBit's `pollingTime` value grammar:
/// `<default>[, <RSQL, no top-level commas> -> <interval>]*`. A plain
/// `str::split(',')` is safe here because hawkBit's own override grammar
/// (`OVERRIDE_PATTERN`'s `qlStr` group is `[^,]*`) already forbids a comma
/// inside an override's RSQL filter — so there is nothing this parser needs
/// to reimplement from the FIQL grammar just to find the split points.
///
/// The filter itself is *not* parsed here — only extracted as a substring —
/// and is later compiled through `api::mgmt::targets::condition`, i.e.
/// raptor's own FIQL dialect (used everywhere raptor accepts a `q=` filter),
/// not the fuller Spring RSQL grammar hawkBit's PR examples are written in.
/// In particular raptor's parser does not tolerate whitespace around an
/// operator: hawkBit's own doc example `group == 'eu'` must be written
/// `group==eu` here.
fn parse_polling_schedule(raw: &str) -> Result<PollingSchedule, String> {
    let mut segments = raw.split(',');
    let default = parse_polling_interval(segments.next().unwrap_or("").trim())
        .map_err(|e| format!("invalid default pollingTime: {e}"))?;

    let mut rules = Vec::new();
    for segment in segments {
        let segment = segment.trim();
        let (filter, interval) = segment
            .split_once("->")
            .ok_or_else(|| format!("invalid pollingTime override {segment:?}: missing '->'"))?;
        let filter = filter.trim();
        if filter.is_empty() {
            return Err(format!(
                "invalid pollingTime override {segment:?}: empty filter"
            ));
        }
        let interval = parse_polling_interval(interval.trim())
            .map_err(|e| format!("invalid pollingTime override {segment:?}: {e}"))?;
        rules.push(PollingRule {
            filter: filter.to_string(),
            interval,
        });
    }
    if rules.len() > MAX_POLLING_RULES {
        return Err(format!(
            "pollingTime declares {} override rules, more than the {MAX_POLLING_RULES} supported",
            rules.len()
        ));
    }
    Ok(PollingSchedule { default, rules })
}

/// Parses one `HH:MM:SS` or `HH:MM:SS~NN%` interval.
fn parse_polling_interval(s: &str) -> Result<PollingInterval, String> {
    let (time, pct) = match s.split_once('~') {
        Some((t, p)) => (t.trim(), Some(p.trim())),
        None => (s, None),
    };
    let parts: Vec<&str> = time.split(':').collect();
    let [h, m, sec] = parts.as_slice() else {
        return Err(format!("{s:?}: expected HH:MM:SS"));
    };
    let h: u64 = h.parse().map_err(|_| format!("{s:?}: invalid hours"))?;
    let m: u64 = m.parse().map_err(|_| format!("{s:?}: invalid minutes"))?;
    let sec: u64 = sec.parse().map_err(|_| format!("{s:?}: invalid seconds"))?;
    let duration = std::time::Duration::from_secs(h * 3600 + m * 60 + sec);

    let deviation_percent = match pct {
        None => 0,
        Some(p) => {
            let digits = p
                .strip_suffix('%')
                .ok_or_else(|| format!("{s:?}: expected ~NN%"))?;
            let n: u8 = digits
                .parse()
                .map_err(|_| format!("{s:?}: invalid deviation percent"))?;
            if n > 99 {
                return Err(format!("{s:?}: deviation percent must be 0-99"));
            }
            n
        }
    };
    Ok(PollingInterval {
        duration,
        deviation_percent,
    })
}

fn format_hhmmss(d: std::time::Duration) -> String {
    let total = d.as_secs();
    format!(
        "{:02}:{:02}:{:02}",
        total / 3600,
        (total % 3600) / 60,
        total % 60
    )
}

#[derive(Debug, Clone, Deserialize)]
pub struct MgmtConfig {
    pub username: String,
    pub password_hash: String,
    /// Sign-in through an OpenID Connect provider. Off unless present.
    #[serde(default)]
    pub oidc: Option<OidcConfig>,
}

/// `[mgmt.oidc]`: console SSO and bearer tokens from an OpenID Connect
/// provider. The redirect URI is `<url>/rest/v1/oidc/callback`.
#[derive(Clone, Deserialize)]
pub struct OidcConfig {
    pub issuer: String,
    pub client_id: String,
    pub client_secret: String,
    /// Required `aud` of bearer tokens; defaults to `client_id`.
    #[serde(default)]
    pub audience: Option<String>,
    #[serde(default = "default_oidc_scopes")]
    pub scopes: Vec<String>,
    /// Claim holding group/role names, a string or an array of strings.
    pub role_claim: String,
    #[serde(default)]
    pub admin_values: Vec<String>,
    #[serde(default)]
    pub read_only_values: Vec<String>,
    #[serde(default = "default_username_claim")]
    pub username_claim: String,
}

impl OidcConfig {
    pub fn audience(&self) -> &str {
        self.audience.as_deref().unwrap_or(&self.client_id)
    }
}

// Hand-written so the client secret never lands in a log line via `{:?}`.
impl std::fmt::Debug for OidcConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OidcConfig")
            .field("issuer", &self.issuer)
            .field("client_id", &self.client_id)
            .field("client_secret", &"<redacted>")
            .field("audience", &self.audience)
            .field("scopes", &self.scopes)
            .field("role_claim", &self.role_claim)
            .field("admin_values", &self.admin_values)
            .field("read_only_values", &self.read_only_values)
            .field("username_claim", &self.username_claim)
            .finish()
    }
}

fn default_oidc_scopes() -> Vec<String> {
    vec!["openid".into(), "profile".into()]
}
fn default_username_claim() -> String {
    "preferred_username".into()
}

/// 8088 rather than 8080: still unprivileged, but far less likely to collide
/// with whatever else is already listening on a developer's machine.
fn default_bind() -> SocketAddr {
    "0.0.0.0:8088".parse().expect("valid literal")
}
fn default_max_artifact_size() -> u64 {
    1024 * 1024 * 1024
}
fn default_polling() -> String {
    "00:05:00".into()
}
fn default_rollout_eval_interval_secs() -> u64 {
    5
}
fn default_service_name() -> String {
    "raptor".into()
}
fn default_tenant() -> String {
    "DEFAULT".into()
}

impl Config {
    pub fn load(path: Option<&Path>) -> Result<Self, Box<figment::Error>> {
        let mut fig = Figment::new();
        if let Some(p) = path {
            fig = fig.merge(Toml::file(p));
        }
        fig.merge(Env::prefixed("RAPTOR_").split("__"))
            .extract()
            .map_err(Box::new)
    }
}

#[cfg(test)]
#[allow(clippy::result_large_err)] // figment::Jail::expect_with's closure error type is fixed by the crate
mod tests {
    use super::*;

    const MINIMAL: &str = r#"
database_url = "sqlite://test.db"
artifact_dir = "/tmp/artifacts"
[mgmt]
username = "admin"
password_hash = "$argon2id$fake"
"#;

    #[test]
    fn loads_minimal_toml_with_defaults() {
        figment::Jail::expect_with(|jail| {
            jail.create_file("raptor.toml", MINIMAL)?;
            let cfg = Config::load(Some(std::path::Path::new("raptor.toml"))).unwrap();
            assert_eq!(cfg.bind.to_string(), "0.0.0.0:8088");
            assert_eq!(cfg.database_url, "sqlite://test.db");
            assert_eq!(cfg.max_artifact_size, 1024 * 1024 * 1024);
            assert!(!cfg.ddi.anonymous);
            assert_eq!(cfg.ddi.polling_interval, "00:05:00");
            assert_eq!(cfg.mgmt.username, "admin");
            assert_eq!(cfg.tenant, "DEFAULT");
            assert!(!cfg.rollout_approval_enabled);
            assert!(!cfg.auto_assignment_approval_enabled);
            assert!(!cfg.diagnostics.enabled);
            assert!(!cfg.cleanup.enabled);
            assert_eq!(cfg.cleanup.action_expiry_days, 30);
            assert_eq!(cfg.retention.keep_releases, None);
            assert!(cfg.otel.is_none());
            Ok(())
        });
    }

    #[test]
    fn action_status_codes_parse_and_reject_typos() {
        figment::Jail::expect_with(|jail| {
            jail.create_file("raptor.toml", MINIMAL)?;
            let cfg = Config::load(Some(std::path::Path::new("raptor.toml"))).unwrap();
            assert!(
                cfg.action_status_codes
                    .hawkbit_keys()
                    .iter()
                    .all(|(_, c)| c.is_none())
            );
            jail.create_file(
                "raptor.toml",
                &format!("{MINIMAL}[action_status_codes]\ncanceled = 900\n"),
            )?;
            let cfg = Config::load(Some(std::path::Path::new("raptor.toml"))).unwrap();
            assert_eq!(cfg.action_status_codes.canceled, Some(900));
            jail.create_file(
                "raptor.toml",
                &format!("{MINIMAL}[action_status_codes]\ncancelled = 900\n"),
            )?;
            assert!(Config::load(Some(std::path::Path::new("raptor.toml"))).is_err());
            Ok(())
        });
    }

    #[test]
    fn header_auth_defaults_off_with_hawkbit_header_names() {
        figment::Jail::expect_with(|jail| {
            jail.create_file("raptor.toml", MINIMAL)?;
            let cfg = Config::load(Some(std::path::Path::new("raptor.toml"))).unwrap();
            let h = &cfg.ddi.header_auth;
            assert!(!h.enabled);
            assert_eq!(h.controller_id_header, "X-Controller-Id");
            assert_eq!(h.authority_header, "X-Authority");
            assert!(h.trusted_authorities.is_empty() && h.trusted_proxies.is_empty());
            assert!(h.auto_register);
            Ok(())
        });
    }

    #[test]
    fn parses_header_auth_section() {
        figment::Jail::expect_with(|jail| {
            jail.create_file(
                "raptor.toml",
                &format!(
                    "{MINIMAL}[ddi.header_auth]\nenabled = true\n\
                     trusted_authorities = [\"ca-a\"]\n\
                     trusted_proxies = [\"10.0.0.5\", \"::1\"]\n\
                     auto_register = false\n"
                ),
            )?;
            let cfg = Config::load(Some(std::path::Path::new("raptor.toml"))).unwrap();
            let h = &cfg.ddi.header_auth;
            assert!(h.enabled && !h.auto_register);
            assert_eq!(h.trusted_authorities, ["ca-a"]);
            assert_eq!(h.trusted_proxies.len(), 2);
            Ok(())
        });
    }

    #[test]
    fn rejects_non_ip_trusted_proxy() {
        figment::Jail::expect_with(|jail| {
            jail.create_file(
                "raptor.toml",
                &format!("{MINIMAL}[ddi.header_auth]\ntrusted_proxies = [\"proxy.lan\"]\n"),
            )?;
            assert!(Config::load(Some(std::path::Path::new("raptor.toml"))).is_err());
            Ok(())
        });
    }

    #[test]
    fn storage_defaults_to_fs() {
        figment::Jail::expect_with(|jail| {
            jail.create_file("raptor.toml", MINIMAL)?;
            let cfg = Config::load(Some(std::path::Path::new("raptor.toml"))).unwrap();
            assert_eq!(cfg.storage.backend, StorageBackend::Fs);
            assert!(cfg.storage.s3.is_none());
            Ok(())
        });
    }

    #[test]
    fn parses_s3_storage_with_self_hosted_defaults_and_env_secret() {
        figment::Jail::expect_with(|jail| {
            jail.create_file(
                "raptor.toml",
                &format!(
                    "{MINIMAL}\n[storage]\nbackend = \"s3\"\n[storage.s3]\n\
                     endpoint = \"https://rustfs.lan:9000\"\nbucket = \"raptor\"\n\
                     access_key = \"raptor\"\n"
                ),
            )?;
            jail.set_env("RAPTOR_STORAGE__S3__SECRET_KEY", "hunter2");
            let cfg = Config::load(Some(std::path::Path::new("raptor.toml"))).unwrap();
            assert_eq!(cfg.storage.backend, StorageBackend::S3);
            let s3 = cfg.storage.s3.unwrap();
            assert_eq!(s3.secret_key, "hunter2");
            assert_eq!(s3.region, "us-east-1");
            assert!(s3.path_style);
            assert_eq!(s3.prefix, "");
            assert_eq!(s3.part_size, 16 * 1024 * 1024);
            let dbg = format!("{s3:?}");
            assert!(!dbg.contains("hunter2"), "secret leaked into Debug: {dbg}");
            Ok(())
        });
    }

    #[test]
    fn parses_otel_section_with_defaults() {
        figment::Jail::expect_with(|jail| {
            jail.create_file(
                "raptor.toml",
                &format!("{MINIMAL}\n[otel]\nendpoint = \"http://localhost:4317\"\n"),
            )?;
            let cfg = Config::load(Some(std::path::Path::new("raptor.toml"))).unwrap();
            let otel = cfg.otel.expect("otel section present");
            assert_eq!(otel.endpoint, "http://localhost:4317");
            assert_eq!(otel.service_name, "raptor");
            assert_eq!(otel.protocol, OtelProtocol::Grpc);
            assert!(otel.headers.is_empty());
            assert_eq!(otel.sample_ratio, None);
            Ok(())
        });
    }

    #[test]
    fn parses_otel_protocol_and_headers() {
        figment::Jail::expect_with(|jail| {
            jail.create_file(
                "raptor.toml",
                &format!(
                    "{MINIMAL}\n[otel]\nendpoint = \"https://collector:4318\"\n\
                     service_name = \"raptor-edge\"\nprotocol = \"http\"\n\
                     sample_ratio = 0.25\n\
                     [otel.headers]\nauthorization = \"Bearer tok\"\n"
                ),
            )?;
            let cfg = Config::load(Some(std::path::Path::new("raptor.toml"))).unwrap();
            let otel = cfg.otel.expect("otel section present");
            assert_eq!(otel.service_name, "raptor-edge");
            assert_eq!(otel.protocol, OtelProtocol::Http);
            assert_eq!(otel.sample_ratio, Some(0.25));
            assert_eq!(
                otel.headers.get("authorization").map(String::as_str),
                Some("Bearer tok")
            );
            Ok(())
        });
    }

    #[test]
    fn env_overrides_toml() {
        figment::Jail::expect_with(|jail| {
            jail.create_file("raptor.toml", MINIMAL)?;
            jail.set_env("RAPTOR_BIND", "127.0.0.1:9999");
            jail.set_env("RAPTOR_DDI__ANONYMOUS", "true");
            jail.set_env("RAPTOR_DDI__GATEWAY_TOKEN", "gwsecret");
            let cfg = Config::load(Some(std::path::Path::new("raptor.toml"))).unwrap();
            assert_eq!(cfg.bind.to_string(), "127.0.0.1:9999");
            assert!(cfg.ddi.anonymous);
            assert_eq!(cfg.ddi.gateway_token.as_deref(), Some("gwsecret"));
            Ok(())
        });
    }

    #[test]
    fn polling_duration_parses_hhmmss() {
        let ddi = DdiConfig {
            polling_interval: "01:30:10".into(),
            ..Default::default()
        };
        assert_eq!(
            ddi.polling_duration(),
            std::time::Duration::from_secs(3600 + 30 * 60 + 10)
        );
    }

    #[test]
    fn polling_schedule_bare_interval_has_no_rules() {
        let schedule = parse_polling_schedule("00:05:00").unwrap();
        assert_eq!(
            schedule.default.duration,
            std::time::Duration::from_secs(300)
        );
        assert_eq!(schedule.default.deviation_percent, 0);
        assert!(schedule.rules.is_empty());
    }

    #[test]
    fn polling_schedule_parses_default_jitter() {
        let schedule = parse_polling_schedule("01:00:00~10%").unwrap();
        assert_eq!(
            schedule.default.duration,
            std::time::Duration::from_secs(3600)
        );
        assert_eq!(schedule.default.deviation_percent, 10);
    }

    /// The exact string from hawkBit's own PR description (eclipse-hawkbit/hawkbit#2533).
    #[test]
    fn polling_schedule_parses_hawkbit_example_verbatim() {
        let schedule = parse_polling_schedule(
            "01:00:00~10%, group == 'eu' -> 00:02:00~15%, status != in_sync -> 00:05:00",
        )
        .unwrap();
        assert_eq!(
            schedule.default.duration,
            std::time::Duration::from_secs(3600)
        );
        assert_eq!(schedule.default.deviation_percent, 10);
        assert_eq!(schedule.rules.len(), 2);
        assert_eq!(schedule.rules[0].filter, "group == 'eu'");
        assert_eq!(
            schedule.rules[0].interval.duration,
            std::time::Duration::from_secs(120)
        );
        assert_eq!(schedule.rules[0].interval.deviation_percent, 15);
        assert_eq!(schedule.rules[1].filter, "status != in_sync");
        assert_eq!(
            schedule.rules[1].interval.duration,
            std::time::Duration::from_secs(300)
        );
        assert_eq!(schedule.rules[1].interval.deviation_percent, 0);
    }

    /// Whitespace variants from hawkBit's own `PollingTimeTest` (PR #2533).
    #[test]
    fn polling_schedule_tolerates_hawkbit_whitespace_variants() {
        for s in [
            "01:00:00~10%, group == 'eu'  -> 00:02:00~15%, status != in_sync ->00:05:00",
            " 01:00:00~10%, group == 'eu'  -> 00:02:00~15%, status != in_sync ->00:05:00  ",
            " 01:00:00~10% , group == 'eu'  -> 00:02:00 ~15%, status != in_sync ->00:05:00  ",
        ] {
            let schedule = parse_polling_schedule(s).unwrap();
            assert_eq!(schedule.rules.len(), 2, "input: {s:?}");
        }
    }

    #[test]
    fn polling_schedule_rejects_malformed_input() {
        for bad in [
            "not-a-time",
            "01:00:00, group == 'eu'",               // rule missing '->'
            "01:00:00, -> 00:05:00",                 // empty filter
            "01:00:00, group == 'eu' -> not-a-time", // bad rule interval
            "01:00:00~120%",                         // deviation out of 0-99 range
        ] {
            assert!(
                parse_polling_schedule(bad).is_err(),
                "expected {bad:?} to be rejected"
            );
        }
    }

    #[test]
    fn polling_schedule_rejects_too_many_rules() {
        let rules = (0..=MAX_POLLING_RULES)
            .map(|i| format!("controllerId == 'dev-{i}' -> 00:01:00"))
            .collect::<Vec<_>>()
            .join(", ");
        assert!(parse_polling_schedule(&format!("00:05:00, {rules}")).is_err());
    }

    #[test]
    fn polling_interval_resolve_without_jitter_is_exact_and_zero_padded() {
        let interval = PollingInterval {
            duration: std::time::Duration::from_secs(300),
            deviation_percent: 0,
        };
        assert_eq!(interval.resolve(), "00:05:00");
    }

    #[test]
    fn polling_interval_resolve_with_jitter_stays_in_bounds() {
        let interval = PollingInterval {
            duration: std::time::Duration::from_secs(1000),
            deviation_percent: 10,
        };
        for _ in 0..200 {
            let resolved = interval.resolve();
            let parts: Vec<u64> = resolved.split(':').map(|p| p.parse().unwrap()).collect();
            let secs = parts[0] * 3600 + parts[1] * 60 + parts[2];
            assert!(
                (900..=1100).contains(&secs),
                "{resolved} out of ±10% bounds"
            );
        }
    }

    /// A no-rules, no-jitter config must round-trip byte-identically through
    /// `resolve()` — the DDI golden-fixture guarantee this feature must not
    /// break for stock clients (SWUpdate, rauc-hawkbit-updater).
    #[test]
    fn polling_schedule_default_resolves_byte_identical_to_configured_string() {
        for configured in ["00:05:00", "01:30:10", "23:59:59"] {
            let schedule = parse_polling_schedule(configured).unwrap();
            assert_eq!(schedule.default.resolve(), configured);
        }
    }

    #[test]
    fn diagnostics_section_keeps_unset_defaults_and_rejects_typos() {
        figment::Jail::expect_with(|jail| {
            jail.create_file(
                "raptor.toml",
                &format!("{MINIMAL}[diagnostics]\nenabled = true\nretention_days = 7\n"),
            )?;
            let d = Config::load(Some(std::path::Path::new("raptor.toml")))
                .unwrap()
                .diagnostics;
            assert!(d.enabled);
            assert_eq!(d.retention_days, 7);
            assert_eq!(d.max_crashes_per_hour, 10);
            assert_eq!(
                (d.max_heartbeats_per_hour, d.heartbeat_retention_days),
                (200, 14)
            );
            assert_eq!(d.max_total_bytes, 1024 * 1024 * 1024);

            jail.create_file(
                "raptor.toml",
                &format!("{MINIMAL}[diagnostics]\nretention_day = 7\n"),
            )?;
            assert!(Config::load(Some(std::path::Path::new("raptor.toml"))).is_err());
            Ok(())
        });
    }
}
