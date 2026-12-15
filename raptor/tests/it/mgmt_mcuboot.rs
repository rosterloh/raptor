//! MCUboot version and signing-key hash recorded as module metadata on
//! artifact upload with `[artifacts] inspect_mcuboot` (#198).
//!
//! Fixtures: imgtool 2.1.0, a throwaway ed25519 key, a 200-byte random payload:
//! `imgtool sign -k key.pem --header-size 0x20 --pad-header --align 4
//! --slot-size 0x1000` plus `--version 1.2.3+4 --security-counter 7`
//! (`signed-keyhash.bin`, KEYHASH TLV and a protected TLV area) or
//! `--version 0.9.0 --public-key-format full` (`signed-pubkey.bin`, PUBKEY TLV);
//! `unsigned.bin` is the same without `-k`, `--version 2.0.0`;
//! `signed-sha512-pubkey.bin` adds `--version 3.1.0 --sha 512
//! --public-key-format full`.

use crate::common;
use crate::common::{create_module, multipart_upload};
use axum::Router;
use axum::http::StatusCode;
use serde_json::{Value, json};
use tower::ServiceExt;

const SIGNED_KEYHASH: &[u8] = include_bytes!("../fixtures/mcuboot/signed-keyhash.bin");
const SIGNED_PUBKEY: &[u8] = include_bytes!("../fixtures/mcuboot/signed-pubkey.bin");
const SIGNED_SHA512_PUBKEY: &[u8] = include_bytes!("../fixtures/mcuboot/signed-sha512-pubkey.bin");
const UNSIGNED: &[u8] = include_bytes!("../fixtures/mcuboot/unsigned.bin");
/// The KEYHASH TLV `imgtool dumpinfo` prints for the fixtures' key.
const KEYHASH: &str = "b834413596e338006bf0678446209faa351abaeaef9347ef35c72fc6c968dba2";
/// The KEYHASH TLV of the same key signed with `--sha 512`.
const KEYHASH_SHA512: &str = "f897203baf57f17352f28c09e3134677ddd10f3594c2f444473b12a5bb002e67267d6c449de98a3313bc17524016a0bbf229ddbf9053c1044ac80050480a5af1";

async fn upload(app: &Router, module: i64, name: &str, bytes: &[u8]) {
    let resp = app
        .clone()
        .oneshot(multipart_upload(
            &format!("/rest/v1/softwaremodules/{module}/artifacts"),
            name,
            bytes,
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::CREATED);
}

async fn metadata(app: &Router, module: i64) -> Vec<Value> {
    let resp = app
        .clone()
        .oneshot(common::req(
            "GET",
            &format!("/rest/v1/softwaremodules/{module}/metadata"),
            None,
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    common::body_json(resp).await["content"]
        .as_array()
        .unwrap()
        .clone()
}

fn entry(key: &str, value: &str) -> Value {
    json!({"key": key, "value": value, "targetVisible": false})
}

async fn inspecting() -> Router {
    common::setup_with(|c| c.artifacts.inspect_mcuboot = true)
        .await
        .0
}

#[tokio::test]
async fn off_by_default_stores_nothing() {
    let (app, _) = common::setup().await;
    let id = create_module(&app, "app").await;
    upload(&app, id, "zephyr.signed.bin", SIGNED_KEYHASH).await;
    assert!(metadata(&app, id).await.is_empty());
}

#[tokio::test]
async fn signed_image_records_keyhash_and_version() {
    let app = inspecting().await;
    let id = create_module(&app, "app").await;
    upload(&app, id, "zephyr.signed.bin", SIGNED_KEYHASH).await;
    assert_eq!(
        metadata(&app, id).await,
        vec![
            entry("mcuboot.keyhash", KEYHASH),
            entry("mcuboot.version", "1.2.3+4"),
        ]
    );
}

#[tokio::test]
async fn full_public_key_image_records_same_keyhash() {
    let app = inspecting().await;
    let id = create_module(&app, "app").await;
    upload(&app, id, "zephyr.signed.bin", SIGNED_PUBKEY).await;
    assert_eq!(
        metadata(&app, id).await,
        vec![
            entry("mcuboot.keyhash", KEYHASH),
            entry("mcuboot.version", "0.9.0+0"),
        ]
    );
}

#[tokio::test]
async fn sha512_full_public_key_image_hashes_with_sha512() {
    let app = inspecting().await;
    let id = create_module(&app, "app").await;
    upload(&app, id, "zephyr.signed.bin", SIGNED_SHA512_PUBKEY).await;
    assert_eq!(
        metadata(&app, id).await,
        vec![
            entry("mcuboot.keyhash", KEYHASH_SHA512),
            entry("mcuboot.version", "3.1.0+0"),
        ]
    );
}

#[tokio::test]
async fn non_mcuboot_and_truncated_artifacts_store_nothing() {
    let app = inspecting().await;
    let id = create_module(&app, "app").await;
    upload(&app, id, "rootfs.ext4", b"hello world").await;
    upload(&app, id, "short.bin", &SIGNED_KEYHASH[..8]).await;
    upload(
        &app,
        id,
        "truncated.bin",
        &SIGNED_KEYHASH[..SIGNED_KEYHASH.len() - 1],
    )
    .await;
    assert!(metadata(&app, id).await.is_empty());
}

#[tokio::test]
async fn later_upload_replaces_values() {
    let app = inspecting().await;
    let id = create_module(&app, "app").await;
    let resp = app
        .clone()
        .oneshot(common::req(
            "POST",
            &format!("/rest/v1/softwaremodules/{id}/metadata"),
            Some(json!([{"key": "mcuboot.version", "value": "hand-set", "targetVisible": true}])),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::CREATED);
    upload(&app, id, "a.bin", SIGNED_KEYHASH).await;
    upload(&app, id, "b.bin", SIGNED_PUBKEY).await;
    assert_eq!(
        metadata(&app, id).await,
        vec![
            entry("mcuboot.keyhash", KEYHASH),
            entry("mcuboot.version", "0.9.0+0"),
        ]
    );
    // An unsigned image must not keep the previous image's key hash.
    upload(&app, id, "c.bin", UNSIGNED).await;
    assert_eq!(
        metadata(&app, id).await,
        vec![entry("mcuboot.version", "2.0.0+0")]
    );
}

#[tokio::test]
async fn full_metadata_quota_skips_without_failing_upload() {
    let (app, _) = common::setup_with(|c| {
        c.artifacts.inspect_mcuboot = true;
        c.quota.max_metadata_entries_per_software_module = 1;
    })
    .await;
    let id = create_module(&app, "app").await;
    let resp = app
        .clone()
        .oneshot(common::req(
            "POST",
            &format!("/rest/v1/softwaremodules/{id}/metadata"),
            Some(json!([{"key": "owner", "value": "fw-team"}])),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::CREATED);
    upload(&app, id, "a.bin", SIGNED_KEYHASH).await;
    let keys: Vec<_> = metadata(&app, id)
        .await
        .iter()
        .map(|m| m["key"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(keys, ["owner"]);
}
