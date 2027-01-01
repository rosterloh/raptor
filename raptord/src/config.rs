//! `/etc/raptord/config.toml`.

use reqwest::Url;
use reqwest::header::HeaderValue;
use serde::Deserialize;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    #[serde(deserialize_with = "server_url")]
    pub url: Url,
    #[serde(default = "default_tenant")]
    pub tenant: String,
    pub controller_id: Option<String>,
    pub controller_id_file: Option<PathBuf>,
    pub target_token: Option<String>,
    pub target_token_file: Option<PathBuf>,
    pub gateway_token: Option<String>,
    pub gateway_token_file: Option<PathBuf>,
    /// Holds the version of what the device runs. Without it, `VERSION_ID` of
    /// `/etc/os-release` counts.
    pub software_version_file: Option<PathBuf>,
    #[serde(default)]
    pub coredump: CoredumpConfig,
    #[serde(default)]
    pub heartbeat: HeartbeatConfig,
    #[serde(default)]
    pub reboot: RebootConfig,
    #[serde(default)]
    pub spool: SpoolConfig,
    #[serde(default)]
    pub upload: UploadConfig,
}

fn server_url<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Url, D::Error> {
    Url::parse(&String::deserialize(d)?)
        .ok()
        .filter(|u| matches!(u.scheme(), "http" | "https"))
        .ok_or_else(|| serde::de::Error::custom("url must be an http:// or https:// URL"))
}

fn default_tenant() -> String {
    "DEFAULT".into()
}

/// Crashes from `systemd-coredump`.
#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct CoredumpConfig {
    pub enabled: bool,
    /// A core holds the memory of the process. Off, only the stacktrace is sent.
    pub attach_core: bool,
    /// Further crashes are dropped. `0` turns the limit off.
    pub max_per_hour: usize,
}

impl Default for CoredumpConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            attach_core: true,
            // Below raptor's default `max_crashes_per_hour` of 10.
            max_per_hour: 5,
        }
    }
}

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct HeartbeatConfig {
    /// `0` turns heartbeats off.
    pub interval_secs: u64,
    /// Mount points for `disk_used_pct_<name>`.
    pub disks: BTreeMap<String, PathBuf>,
}

impl Default for HeartbeatConfig {
    fn default() -> Self {
        Self {
            interval_secs: 3600,
            disks: BTreeMap::new(),
        }
    }
}

impl HeartbeatConfig {
    /// raptor would refuse every heartbeat over one of these.
    fn check(&self) -> Result<(), String> {
        if self.interval_secs > 86_400 {
            return Err("heartbeat.interval_secs must be at most 86400".into());
        }
        // It takes 32 metrics, and there are 4 others.
        if self.disks.len() > 28 {
            return Err("heartbeat.disks must be at most 28".into());
        }
        // It takes names of 64 characters.
        let ok = |n: &String| {
            (1..=50).contains(&n.len())
                && n.chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'))
        };
        match self.disks.keys().find(|n| !ok(n)) {
            Some(n) => Err(format!(
                "heartbeat.disks: {n:?} must be 1 to 50 letters, digits, _ or -"
            )),
            None => Ok(()),
        }
    }
}

/// Why the device restarted.
#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct RebootConfig {
    pub enabled: bool,
    /// Where the bootloader or an application leaves the reason. By default
    /// `reboot-reason` in the spool directory.
    pub reason_file: Option<PathBuf>,
}

impl Default for RebootConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            reason_file: None,
        }
    }
}

/// `0` turns a limit off.
#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct SpoolConfig {
    pub dir: PathBuf,
    pub max_bytes: u64,
    /// For one core, compressed.
    pub max_core_bytes: u64,
    pub max_age_days: u64,
    pub min_free_bytes: u64,
}

impl Default for SpoolConfig {
    fn default() -> Self {
        Self {
            dir: "/var/lib/raptord".into(),
            max_bytes: 100 << 20,
            // raptor's default `max_attachment_size`.
            max_core_bytes: 32 << 20,
            max_age_days: 30,
            min_free_bytes: 50 << 20,
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct UploadConfig {
    /// For one whole report.
    pub timeout_secs: u64,
    /// The first upload waits a random time up to this.
    pub initial_delay_secs: u64,
}

impl Default for UploadConfig {
    fn default() -> Self {
        Self {
            timeout_secs: 300,
            initial_delay_secs: 300,
        }
    }
}

/// Who the device is to the server.
pub struct Identity {
    pub controller_id: String,
    /// The `Authorization` header; none for a server that takes anonymous devices.
    pub auth: Option<HeaderValue>,
}

impl Config {
    pub fn load(path: &Path) -> Result<Self, String> {
        let raw = std::fs::read_to_string(path)
            .map_err(|e| format!("reading {}: {e}", path.display()))?;
        Self::parse(&raw).map_err(|e| format!("{}: {e}", path.display()))
    }

    pub fn parse(raw: &str) -> Result<Self, String> {
        // Not the Display form: that quotes the line, which may hold the token.
        let c: Self = toml::from_str(raw).map_err(|e| {
            let line = e
                .span()
                .map_or(0, |s| raw[..s.start].matches('\n').count() + 1);
            format!("line {line}: {}", e.message())
        })?;
        if c.controller_id.is_some() == c.controller_id_file.is_some() {
            return Err("set one of controller_id and controller_id_file".into());
        }
        let tokens = [
            c.target_token.is_some(),
            c.target_token_file.is_some(),
            c.gateway_token.is_some(),
            c.gateway_token_file.is_some(),
        ];
        if tokens.into_iter().filter(|t| *t).count() > 1 {
            return Err(
                "set only one of target_token, target_token_file, gateway_token and \
                 gateway_token_file"
                    .into(),
            );
        }
        if c.upload.timeout_secs == 0 {
            return Err("upload.timeout_secs must be at least 1".into());
        }
        c.heartbeat.check()?;
        Ok(c)
    }

    /// Reads the files anew each time: a device may be provisioned after boot.
    pub fn identity(&self) -> Result<Identity, String> {
        let controller_id = value(&self.controller_id, &self.controller_id_file)?
            .ok_or("no controller id configured")?;
        let target = value(&self.target_token, &self.target_token_file)?;
        let gateway = value(&self.gateway_token, &self.gateway_token_file)?;
        // At most one is set, see `parse`.
        let auth = match (target, gateway) {
            (Some(t), _) => Some(format!("TargetToken {t}")),
            (None, Some(t)) => Some(format!("GatewayToken {t}")),
            (None, None) => None,
        };
        let auth = auth
            .map(|a| {
                let mut v = HeaderValue::from_str(&a)
                    .map_err(|_| "the token has characters a header can't hold")?;
                v.set_sensitive(true);
                Ok::<_, String>(v)
            })
            .transpose()?;
        Ok(Identity {
            controller_id,
            auth,
        })
    }
}

fn value(direct: &Option<String>, file: &Option<PathBuf>) -> Result<Option<String>, String> {
    let (raw, from) = match (direct, file) {
        (Some(v), _) => (v.clone(), "the config".to_owned()),
        (None, Some(p)) => {
            let from = p.display().to_string();
            let raw = std::fs::read_to_string(p).map_err(|e| format!("reading {from}: {e}"))?;
            (raw, from)
        }
        (None, None) => return Ok(None),
    };
    match raw.trim() {
        "" => Err(format!("the controller id or token in {from} is empty")),
        v => Ok(Some(v.to_owned())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BASE: &str = "url = \"https://r.example\"\n";

    fn err(extra: &str) -> String {
        Config::parse(&format!("{BASE}{extra}")).err().unwrap()
    }

    #[test]
    fn defaults_and_both_token_kinds() {
        for (key, scheme) in [("target", "TargetToken"), ("gateway", "GatewayToken")] {
            let raw = format!("{BASE}controller_id = \"dev\"\n{key}_token = \"s3\"\n");
            let c = Config::parse(&raw).unwrap();
            assert_eq!(c.tenant, "DEFAULT");
            assert_eq!(c.spool.max_bytes, 100 << 20);
            assert_eq!(c.spool.max_core_bytes, 33_554_432);
            let id = c.identity().unwrap();
            assert_eq!(id.controller_id, "dev");
            assert_eq!(id.auth.unwrap(), format!("{scheme} s3").as_str());
        }
    }

    #[test]
    fn refuses_what_it_cannot_mean() {
        let ftp = Config::parse("url = \"ftp://r\"\ncontroller_id = \"a\"");
        assert!(ftp.err().unwrap().contains("http://"));
        assert!(err("").contains("one of controller_id"));
        assert!(err("controller_id = \"a\"\ncontroller_id_file = \"b\"").contains("one of"));
        assert!(
            err("controller_id = \"a\"\ntarget_token = \"a\"\ngateway_token = \"b\"")
                .contains("only one")
        );
        assert!(err("controller_id = \"a\"\n[spool]\nmax_byte = 1").contains("max_byte"));
        assert!(err("controller_id = \"a\"\n[upload]\ntimeout_secs = 0").contains("timeout"));
    }

    #[test]
    fn heartbeats_stay_within_what_raptor_takes() {
        let parse = |extra: &str| {
            Config::parse(&format!(
                "{BASE}controller_id = \"a\"\n[heartbeat]\n{extra}"
            ))
            .map(|c| c.heartbeat)
        };
        let c = parse("").unwrap();
        assert!(c.interval_secs == 3600 && c.disks.is_empty());
        let disks = |n: usize| {
            let disks: Vec<_> = (0..n).map(|i| format!("d{i} = \"/\"")).collect();
            format!("disks = {{ {} }}", disks.join(", "))
        };
        assert_eq!(parse(&disks(28)).unwrap().disks.len(), 28);
        assert!(parse("interval_secs = 86400").is_ok());
        let long = format!("disks = {{ {} = \"/\" }}", "x".repeat(51));
        for bad in [
            "interval_secs = 86401",
            &disks(29),
            &long,
            "disks = { \"a b\" = \"/\" }",
            "disks = { \"\" = \"/\" }",
        ] {
            assert!(parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn an_error_names_the_line_without_quoting_it() {
        let e = err("target_token = \"hush\" oops");
        assert!(e.contains("line 2") && !e.contains("hush"), "{e}");
    }
}
