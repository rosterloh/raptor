//! Software-module and blob deletion shared by the mgmt DELETE handlers and
//! release retention: the DB rows go first (in the caller's transaction), and
//! the blobs they referenced are collected only after that commits.

use crate::entity::{artifact, crash_report, sm_metadata, software_module};
use crate::error::AppError;
use crate::state::AppState;
use sea_orm::{ColumnTrait, Condition, ConnectionTrait, EntityTrait, PaginatorTrait, QueryFilter};
use std::collections::HashMap;
use std::sync::{Mutex, PoisonError};

/// Deletes a software module's own rows — artifacts, metadata, the module —
/// and returns the sha256 of every artifact it held, for [`gc_blob`] once the
/// caller has committed. Does not check whether a distribution set still
/// references the module: callers decide that.
pub(crate) async fn delete_module_rows<C: ConnectionTrait>(
    conn: &C,
    module_id: i64,
) -> Result<Vec<String>, AppError> {
    let shas: Vec<String> = artifact::Entity::find()
        .filter(artifact::Column::ModuleId.eq(module_id))
        .all(conn)
        .await?
        .into_iter()
        .map(|a| a.sha256)
        .collect();
    artifact::Entity::delete_many()
        .filter(artifact::Column::ModuleId.eq(module_id))
        .exec(conn)
        .await?;
    sm_metadata::Entity::delete_many()
        .filter(sm_metadata::Column::ModuleId.eq(module_id))
        .exec(conn)
        .await?;
    software_module::Entity::delete_by_id(module_id)
        .exec(conn)
        .await?;
    Ok(shas)
}

/// Blobs that running uploads have stored, or found in the store, but not yet
/// recorded in a row. [`gc_blob`] would see no reference to them.
///
/// In memory, because raptor is one process per database.
#[derive(Default)]
pub struct BlobsInUse {
    /// Held while [`gc_blob`] counts and deletes, and to add an entry, so an
    /// upload can't match a blob that is about to go.
    gate: tokio::sync::Mutex<()>,
    /// Uploads per sha256. Not under `gate`, so that `Drop` can reach it.
    uploads: Mutex<HashMap<String, usize>>,
}

impl BlobsInUse {
    fn uploads(&self) -> std::sync::MutexGuard<'_, HashMap<String, usize>> {
        self.uploads.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// One upload's claim on a blob: take it before committing the blob to the
/// store, and keep it until its row is written or given up. Ending the claim
/// also removes the blob if nothing references it.
pub struct BlobClaim {
    st: AppState,
    sha256: String,
    held: bool,
}

impl BlobClaim {
    pub async fn new(st: &AppState, sha256: &str) -> Self {
        let _gate = st.blobs_in_use.gate.lock().await;
        *st.blobs_in_use
            .uploads()
            .entry(sha256.to_owned())
            .or_default() += 1;
        Self {
            st: st.clone(),
            sha256: sha256.to_owned(),
            held: true,
        }
    }

    /// Ends the claim, returning once the blob has been collected.
    pub async fn release(mut self) -> Result<bool, AppError> {
        self.end();
        gc_blob(&self.st, &self.sha256).await
    }

    fn end(&mut self) {
        self.held = false;
        let mut uploads = self.st.blobs_in_use.uploads();
        if let Some(n) = uploads.get_mut(&self.sha256) {
            *n -= 1;
            if *n == 0 {
                uploads.remove(&self.sha256);
            }
        }
    }
}

/// For an upload that was cancelled or panicked, and those with no need to wait.
impl Drop for BlobClaim {
    fn drop(&mut self) {
        if !self.held {
            return;
        }
        self.end();
        let (st, sha256) = (self.st.clone(), std::mem::take(&mut self.sha256));
        // No runtime means the process is going down.
        if let Ok(rt) = tokio::runtime::Handle::try_current() {
            rt.spawn(async move {
                if let Err(e) = gc_blob(&st, &sha256).await {
                    tracing::warn!(error = ?e, sha256, "unreferenced blob not removed");
                }
            });
        }
    }
}

/// Remove a blob from the store if no artifact or crash report references its
/// sha256 anymore and no upload has a claim on it, returning whether it went.
/// Irreversible: only call once the DB deletes that dropped the rows are
/// committed. A blob kept for an upload is looked at again when its claim ends.
pub(crate) async fn gc_blob(st: &AppState, sha256: &str) -> Result<bool, AppError> {
    let _gate = st.blobs_in_use.gate.lock().await;
    if st.blobs_in_use.uploads().contains_key(sha256) {
        return Ok(false);
    }
    let refs = artifact::Entity::find()
        .filter(artifact::Column::Sha256.eq(sha256))
        .count(&st.db)
        .await?
        + crash_report::Entity::find()
            .filter(
                Condition::any()
                    .add(crash_report::Column::AttachmentSha256.eq(sha256))
                    .add(crash_report::Column::StacktraceSha256.eq(sha256))
                    .add(crash_report::Column::LogSha256.eq(sha256)),
            )
            .count(&st.db)
            .await?;
    if refs == 0 {
        st.store.remove(sha256).await?;
    }
    Ok(refs == 0)
}
