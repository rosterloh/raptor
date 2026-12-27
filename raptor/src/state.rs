//! `AppState`: the shared, `Clone`-cheap (`Arc`-backed) handle to the db
//! connection, config, artifact store, session store and metrics that every
//! handler receives via axum's `State` extractor.

use crate::config::Config;
use crate::events::Events;
use crate::metrics::Metrics;
use sea_orm::DatabaseConnection;
use std::sync::Arc;

#[derive(Clone)]
pub struct AppState(Arc<Inner>);

pub struct Inner {
    pub db: DatabaseConnection,
    pub cfg: Config,
    pub store: crate::storage::ArtifactStore,
    pub blobs_in_use: crate::domain::artifact::BlobsInUse,
    pub sessions: crate::auth::session::SessionStore,
    pub metrics: Metrics,
    pub events: crate::events::Events,
    /// Present when `[mgmt.oidc]` is configured.
    pub oidc: Option<std::sync::Arc<crate::auth::oidc::Oidc>>,
}

impl AppState {
    /// Construct state with metrics disabled (the default for tests and any
    /// build without OTLP export configured).
    pub fn new(db: DatabaseConnection, cfg: Config, store: crate::storage::ArtifactStore) -> Self {
        Self::with_metrics(db, cfg, store, Metrics::disabled())
    }

    /// Construct state with a live metrics handle (wired up in `main` once the
    /// OTLP meter exists).
    pub fn with_metrics(
        db: DatabaseConnection,
        cfg: Config,
        store: crate::storage::ArtifactStore,
        metrics: Metrics,
    ) -> Self {
        Self::build(db, cfg, store, metrics, Events::default())
    }

    /// Construct state with a caller-supplied event hub (tests that need a
    /// small broadcast capacity).
    pub fn with_events(
        db: DatabaseConnection,
        cfg: Config,
        store: crate::storage::ArtifactStore,
        events: Events,
    ) -> Self {
        Self::build(db, cfg, store, Metrics::disabled(), events)
    }

    fn build(
        db: DatabaseConnection,
        cfg: Config,
        store: crate::storage::ArtifactStore,
        metrics: Metrics,
        events: Events,
    ) -> Self {
        let oidc = crate::auth::oidc::Oidc::from_config(&cfg);
        Self(Arc::new(Inner {
            oidc,
            db,
            cfg,
            store,
            blobs_in_use: Default::default(),
            sessions: Default::default(),
            metrics,
            events,
        }))
    }
}

impl std::ops::Deref for AppState {
    type Target = Inner;
    fn deref(&self) -> &Inner {
        &self.0
    }
}
