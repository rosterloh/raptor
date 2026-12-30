//! `raptor` binary: CLI entry point. `serve` loads config, runs migrations,
//! spawns the rollout/auto-assignment sweep loop, and starts the axum server
//! built by `app::build_app`; `hash-password` is a standalone utility for
//! generating `raptor.toml` credentials. All request-handling logic lives in
//! the library crate.

use clap::Parser;
use migration::MigratorTrait;
use raptor::config::Config;
use raptor::state::AppState;
use std::path::PathBuf;

#[derive(Parser)]
#[command(name = "raptor", version)]
enum Cmd {
    /// Run the server
    Serve {
        #[arg(long, default_value = "raptor.toml")]
        config: PathBuf,
    },
    /// Read a password from stdin and print its argon2id hash for raptor.toml
    HashPassword,
    /// Copy the on-disk artifact store under `artifact_dir` into the
    /// `[storage.s3]` bucket, skipping blobs already there. Run before
    /// switching `[storage] backend` from "fs" to "s3"; safe to re-run, and
    /// leaves the local files untouched.
    StorageBackfill {
        #[arg(long, default_value = "raptor.toml")]
        config: PathBuf,
    },
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    match Cmd::parse() {
        Cmd::HashPassword => {
            let mut pw = String::new();
            std::io::stdin().read_line(&mut pw)?;
            match raptor::util::hash_password(pw.trim_end()) {
                Ok(hash) => println!("{hash}"),
                Err(e) => return Err(format!("hash password error: {}", e).into()),
            }
        }
        Cmd::StorageBackfill { config } => {
            let cfg = Config::load(Some(&config))?;
            // Plain console logging only: a one-off command has no business
            // exporting to the [otel] collector.
            let _telemetry = raptor::telemetry::init(None)?;
            let s3cfg = cfg
                .storage
                .s3
                .as_ref()
                .ok_or("storage-backfill needs a [storage.s3] section")?;
            let s3 = raptor::storage::S3Store::new(s3cfg)?;
            // Same reachability check `serve` does, before walking anything.
            raptor::storage::ArtifactStore::with_s3(&cfg.artifact_dir, s3.clone())?
                .check()
                .await
                .map_err(|e| format!("artifact storage (s3): {e}"))?;
            let r = raptor::storage::backfill_fs_to_s3(&cfg.artifact_dir, &s3).await?;
            println!(
                "uploaded {} blob(s) ({} bytes); {} already in the bucket",
                r.uploaded, r.bytes, r.skipped
            );
        }
        Cmd::Serve { config } => {
            // Config first: telemetry init needs the [otel] section, and it
            // installs the subscriber before anything else logs.
            let cfg = Config::load(Some(&config))?;
            validate_polling_schedule(&cfg)?;
            validate_header_auth(&cfg.ddi.header_auth)?;
            raptor::auth::oidc::validate(&cfg)?;
            if cfg.retention.keep_releases == Some(0) {
                return Err("[retention] keep_releases must be at least 1".into());
            }
            if cfg
                .ddi
                .version_attribute
                .as_deref()
                .is_some_and(|k| k.trim().is_empty())
            {
                return Err("[ddi] version_attribute must not be blank; omit it to turn the cross-check off".into());
            }
            let (telemetry, metrics) = raptor::telemetry::init(cfg.otel.as_ref())?;
            if let Some(u) = &cfg.ddi.artifact_http_url
                && !u.starts_with("http://")
            {
                tracing::warn!(
                    url = %u,
                    "[ddi] artifact_http_url is not an http:// URL; it is advertised as the \
                     plain-HTTP artifact link (download-http), so devices will follow it as-is."
                );
            }
            if header_auth_spoofable(&cfg) {
                tracing::warn!(
                    bind = %cfg.bind,
                    "[ddi.header_auth] is enabled with no trusted_proxies while raptor listens beyond \
                     loopback: any client that reaches raptor directly can forge the controller-id \
                     and authority headers. Bind to loopback or a private interface behind the \
                     proxy, or list the proxy in trusted_proxies."
                );
            }
            if cfg.ddi.confirmation_flow && !cfg.ddi.auto_confirm_default {
                tracing::warn!(
                    "[ddi] confirmation_flow is enabled: assignments wait for a confirmationBase \
                     call. Clients that don't implement confirmationBase (including the mainline \
                     Zephyr hawkbit client) will poll forever without installing. Set [ddi] \
                     auto_confirm_default = true, or activate autoConfirm per target."
                );
            }

            let db = sea_orm::Database::connect(&cfg.database_url).await?;
            migration::Migrator::up(&db, None).await?;
            let store = raptor::storage::ArtifactStore::from_config(&cfg)?;
            store
                .check()
                .await
                .map_err(|e| format!("artifact storage ({}): {e}", store.backend_name()))?;
            tracing::info!(backend = store.backend_name(), "artifact storage ready");
            let bind = cfg.bind;
            let eval_interval = cfg.rollout_eval_interval_secs.max(1);
            let state = AppState::with_metrics(db, cfg, store, metrics);
            if let Some(oidc) = &state.oidc {
                oidc.clone().spawn_loader();
            }
            let eval_state = state.clone();
            tokio::spawn(async move {
                let mut interval =
                    tokio::time::interval(std::time::Duration::from_secs(eval_interval));
                interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
                loop {
                    interval.tick().await;
                    if let Err(e) = raptor::domain::rollout::evaluate_rollouts(&eval_state).await {
                        tracing::error!(error = ?e, "rollout evaluation failed");
                    }
                    if let Err(e) =
                        raptor::domain::auto_assignment::auto_assign_all(&eval_state).await
                    {
                        tracing::error!(error = ?e, "auto-assignment sweep failed");
                    }
                    // Refresh fleet-state gauges alongside the sweep so metrics
                    // track a real snapshot without an async observable callback.
                    if eval_state.metrics.enabled()
                        && let Err(e) = observe_fleet(&eval_state).await
                    {
                        tracing::warn!(error = ?e, "fleet metric observation failed");
                    }
                }
            });
            // A separate task rather than a branch in the sweep above: cleanup
            // reclaims storage on a window measured in days, so it has no
            // business running at the evaluator's seconds-scale cadence.
            if state.cfg.cleanup.enabled {
                let cleanup_state = state.clone();
                let cleanup_interval = cleanup_state.cfg.cleanup.interval_secs.max(1);
                tokio::spawn(async move {
                    let mut interval =
                        tokio::time::interval(std::time::Duration::from_secs(cleanup_interval));
                    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
                    loop {
                        interval.tick().await;
                        match raptor::domain::cleanup::run_sweep(&cleanup_state).await {
                            Ok(0) => {}
                            Ok(n) => tracing::info!(deleted = n, "action cleanup sweep"),
                            Err(e) => tracing::error!(error = ?e, "action cleanup failed"),
                        }
                    }
                });
            }
            // Its own task for the same reason as cleanup, and off unless asked
            // for: it deletes releases and their artifacts outright.
            if state.cfg.retention.keep_releases.is_some() {
                let retention_state = state.clone();
                let retention_interval = retention_state.cfg.retention.interval_secs.max(1);
                tokio::spawn(async move {
                    let mut interval =
                        tokio::time::interval(std::time::Duration::from_secs(retention_interval));
                    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
                    loop {
                        interval.tick().await;
                        match raptor::domain::retention::run_sweep(&retention_state).await {
                            Ok(r) if r.sets == 0 => {}
                            Ok(r) => tracing::info!(
                                sets = r.sets,
                                modules = r.modules,
                                blobs = r.blobs,
                                "release retention sweep"
                            ),
                            Err(e) => tracing::error!(error = ?e, "release retention failed"),
                        }
                    }
                });
            }
            // Same reasoning as the two above.
            if state.cfg.diagnostics.enabled {
                let diag_state = state.clone();
                let diag_interval = diag_state.cfg.diagnostics.interval_secs.max(1);
                tokio::spawn(async move {
                    let mut interval =
                        tokio::time::interval(std::time::Duration::from_secs(diag_interval));
                    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
                    loop {
                        interval.tick().await;
                        match raptor::domain::diagnostics::run_sweep(&diag_state).await {
                            Ok(s) if s == Default::default() => {}
                            Ok(s) => tracing::info!(
                                crashes = s.crashes,
                                reboots = s.reboots,
                                heartbeats = s.heartbeats,
                                blobs = s.blobs,
                                "diagnostics retention sweep"
                            ),
                            Err(e) => tracing::error!(error = ?e, "diagnostics retention failed"),
                        }
                    }
                });
            }
            let shutdown_state = state.clone();
            let app = raptor::app::build_app(state);
            let listener = tokio::net::TcpListener::bind(bind).await?;
            tracing::info!(%bind, "raptor listening");
            // with_connect_info so DDI handlers can record the device's source
            // address (see util::client_address).
            axum::serve(
                listener,
                app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
            )
            .with_graceful_shutdown(async move {
                shutdown_signal().await;
                // Ends open SSE streams so graceful shutdown doesn't wait on them.
                shutdown_state.events.shutdown();
            })
            .await?;
            tracing::info!("shutting down; flushing telemetry");
            telemetry.shutdown();
        }
    }
    Ok(())
}

/// Rejects a malformed `[ddi] polling_interval` at startup rather than at
/// poll time: parses the grammar, then compiles every override rule's RSQL
/// through the same path a device poll evaluates it with
/// (`api::mgmt::targets::condition`), so an unknown field name fails here
/// too, not silently the first time a device happens to match it.
/// Header auth with nothing to trust would silently authenticate nobody
/// (hawkBit's behaviour); refuse to start instead.
fn validate_header_auth(h: &raptor::config::HeaderAuthConfig) -> Result<(), String> {
    if h.enabled && h.trusted_authorities.iter().all(|a| a.trim().is_empty()) {
        return Err("[ddi.header_auth] is enabled but trusted_authorities is empty".into());
    }
    Ok(())
}

fn header_auth_spoofable(cfg: &Config) -> bool {
    let h = &cfg.ddi.header_auth;
    h.enabled && h.trusted_proxies.is_empty() && !cfg.bind.ip().is_loopback()
}

fn validate_polling_schedule(cfg: &Config) -> Result<(), Box<dyn std::error::Error>> {
    let schedule = cfg
        .ddi
        .polling_schedule()
        .map_err(|e| format!("[ddi] polling_interval: {e}"))?;
    for rule in &schedule.rules {
        raptor::api::mgmt::targets::condition(&rule.filter)
            .map_err(|e| format!("[ddi] polling_interval override {:?}: {e:?}", rule.filter))?;
    }
    Ok(())
}

/// Snapshot fleet state (targets by `update_status`, active actions) into the
/// metrics gauges.
async fn observe_fleet(state: &AppState) -> Result<(), sea_orm::DbErr> {
    use raptor::entity::{action, target};
    use sea_orm::{ColumnTrait, EntityTrait, PaginatorTrait, QueryFilter, QuerySelect};

    let by_status: Vec<(String, i64)> = target::Entity::find()
        .select_only()
        .column(target::Column::UpdateStatus)
        .column_as(target::Column::Id.count(), "count")
        .group_by(target::Column::UpdateStatus)
        .into_tuple()
        .all(&state.db)
        .await?;
    let active = action::Entity::find()
        .filter(action::Column::Active.eq(true))
        .count(&state.db)
        .await? as i64;
    state.metrics.observe_fleet(&by_status, active);
    Ok(())
}

/// Resolve on SIGINT (Ctrl-C) or SIGTERM so exporters get a chance to flush.
async fn shutdown_signal() {
    let ctrl_c = async {
        tokio::signal::ctrl_c()
            .await
            .expect("install Ctrl-C handler");
    };
    #[cfg(unix)]
    let terminate = async {
        tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
            .expect("install SIGTERM handler")
            .recv()
            .await;
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        _ = ctrl_c => {},
        _ = terminate => {},
    }
}

#[cfg(test)]
#[allow(clippy::result_large_err)] // figment::Jail::expect_with's closure error type is fixed by the crate
mod tests {
    use super::*;

    fn assert_polling_interval(polling_interval: &str, expect_ok: bool) {
        figment::Jail::expect_with(|jail| {
            jail.create_file(
                "raptor.toml",
                &format!(
                    "database_url = \"sqlite::memory:\"\n\
                     artifact_dir = \"/tmp\"\n\
                     [ddi]\n\
                     polling_interval = {polling_interval:?}\n\
                     [mgmt]\n\
                     username = \"admin\"\n\
                     password_hash = \"x\"\n"
                ),
            )?;
            let cfg = Config::load(Some(std::path::Path::new("raptor.toml"))).unwrap();
            assert_eq!(
                validate_polling_schedule(&cfg).is_ok(),
                expect_ok,
                "polling_interval = {polling_interval:?}"
            );
            Ok(())
        });
    }

    #[test]
    fn accepts_a_well_formed_schedule() {
        assert_polling_interval("00:05:00, group==eu -> 00:01:00", true);
    }

    #[test]
    fn rejects_malformed_grammar() {
        assert_polling_interval("not-a-time", false);
    }

    #[test]
    fn rejects_a_rule_with_an_unknown_field() {
        assert_polling_interval("00:05:00, nope==1 -> 00:01:00", false);
    }

    /// hawkBit's own PR examples write RSQL with spaces around the operator;
    /// raptor's FIQL dialect doesn't accept that. Catching it here, at
    /// startup, is the whole point of this function.
    #[test]
    fn rejects_hawkbit_style_whitespace_around_the_operator() {
        assert_polling_interval("00:05:00, group == 'eu' -> 00:01:00", false);
    }

    fn header_auth(enabled: bool, authorities: &[&str]) -> raptor::config::HeaderAuthConfig {
        raptor::config::HeaderAuthConfig {
            enabled,
            trusted_authorities: authorities.iter().map(|a| a.to_string()).collect(),
            ..Default::default()
        }
    }

    #[test]
    fn header_auth_needs_a_trusted_authority_when_enabled() {
        assert!(validate_header_auth(&header_auth(true, &[])).is_err());
        assert!(validate_header_auth(&header_auth(true, &[" "])).is_err());
        assert!(validate_header_auth(&header_auth(true, &["ca-a"])).is_ok());
        assert!(validate_header_auth(&header_auth(false, &[])).is_ok());
    }

    #[test]
    fn spoofing_warning_only_for_public_bind_without_proxies() {
        figment::Jail::expect_with(|jail| {
            jail.create_file(
                "raptor.toml",
                "database_url = \"sqlite::memory:\"\n\
                 artifact_dir = \"/tmp\"\n\
                 [mgmt]\nusername = \"admin\"\npassword_hash = \"x\"\n",
            )?;
            let mut cfg = Config::load(Some(std::path::Path::new("raptor.toml"))).unwrap();
            cfg.ddi.header_auth = header_auth(true, &["ca-a"]);
            assert!(header_auth_spoofable(&cfg), "default bind is 0.0.0.0");
            cfg.bind = "127.0.0.1:8088".parse().unwrap();
            assert!(!header_auth_spoofable(&cfg));
            cfg.bind = "0.0.0.0:8088".parse().unwrap();
            cfg.ddi.header_auth.trusted_proxies = vec!["10.0.0.5".parse().unwrap()];
            assert!(!header_auth_spoofable(&cfg));
            Ok(())
        });
    }
}
