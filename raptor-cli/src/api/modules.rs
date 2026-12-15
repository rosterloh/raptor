use super::ListArgs;
use crate::client::Client;
use crate::hash::sha256_file;
use anyhow::{Result, bail};
use raptor_api_types::{ArtifactRest, MetadataRest, PagedList, SmCreate, SmRest};
use std::path::Path;

pub async fn list(c: &Client, args: &ListArgs) -> Result<PagedList<SmRest>> {
    c.get(&format!("/rest/v1/softwaremodules{}", args.query_string()))
        .await
}

pub async fn get(c: &Client, module_id: i64) -> Result<SmRest> {
    c.get(&format!("/rest/v1/softwaremodules/{module_id}"))
        .await
}

/// MCUboot details the server records as module metadata when an artifact is
/// a signed MCUboot image (#198).
#[derive(Debug, Default, PartialEq)]
pub struct Mcuboot {
    pub keyhash: Option<String>,
    pub version: Option<String>,
}

impl Mcuboot {
    pub fn from_metadata(entries: &[MetadataRest]) -> Self {
        let find = |key: &str| {
            entries
                .iter()
                .find(|m| m.key == key)
                .map(|m| m.value.clone())
        };
        Self {
            keyhash: find("mcuboot.keyhash"),
            version: find("mcuboot.version"),
        }
    }
}

// shortcut: one page of 1000 entries, 10x the default per-module metadata
// quota; page through if an operator raises the quota past it.
pub async fn mcuboot(c: &Client, module_id: i64) -> Result<Mcuboot> {
    let page: PagedList<MetadataRest> = c
        .get(&format!(
            "/rest/v1/softwaremodules/{module_id}/metadata?limit=1000"
        ))
        .await?;
    Ok(Mcuboot::from_metadata(&page.content))
}

pub async fn create(c: &Client, body: &SmCreate) -> Result<SmRest> {
    c.post("/rest/v1/softwaremodules", &vec![body.clone()])
        .await
        .map(|mut v: Vec<SmRest>| v.remove(0))
}

/// Deletes the module with its artifacts. The server refuses (409) while any
/// distribution set references it.
pub async fn delete(c: &Client, module_id: i64) -> Result<()> {
    c.delete(&format!("/rest/v1/softwaremodules/{module_id}"))
        .await
}

pub async fn artifact_list(c: &Client, module_id: i64) -> Result<Vec<ArtifactRest>> {
    c.get(&format!("/rest/v1/softwaremodules/{module_id}/artifacts"))
        .await
}

/// Uploads `path` streamed (no full read into memory) and checks the
/// server-reported sha256 against a locally computed one before returning —
/// a mismatch means a corrupted upload reached the fleet's artifact store,
/// which for an OTA server is the one check that has to be there.
pub async fn artifact_upload(c: &Client, module_id: i64, path: &Path) -> Result<ArtifactRest> {
    let filename = path
        .file_name()
        .ok_or_else(|| anyhow::anyhow!("not a file: {}", path.display()))?
        .to_string_lossy()
        .to_string();
    let (local_sha256, size) = sha256_file(path).await?;
    let file = tokio::fs::File::open(path).await?;
    let artifact: ArtifactRest = c
        .upload_file(
            &format!("/rest/v1/softwaremodules/{module_id}/artifacts"),
            filename,
            file,
            size,
        )
        .await?;
    if artifact.hashes.sha256 != local_sha256 {
        bail!(
            "sha256 mismatch after upload: local {local_sha256}, server {} — upload is corrupted",
            artifact.hashes.sha256
        );
    }
    Ok(artifact)
}

pub async fn artifact_delete(c: &Client, module_id: i64, artifact_id: i64) -> Result<()> {
    c.delete(&format!(
        "/rest/v1/softwaremodules/{module_id}/artifacts/{artifact_id}"
    ))
    .await
}
