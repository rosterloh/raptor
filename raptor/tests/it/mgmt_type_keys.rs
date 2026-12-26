//! Signing keys on software-module types and the upload check (#197).
//!
//! Fixtures in `fixtures/mcuboot/sig/`: imgtool 2.5.1, a 200-byte random
//! payload, one throwaway key per algorithm (`imgtool keygen -t <alg>`; only
//! the public halves, from `imgtool getpub -e pem`, are kept) and
//! `imgtool sign -k <alg>.pem --header-size 0x20 --pad-header --align 4
//! --slot-size 0x1000 --version 1.0.0`, plus `--sha 512`
//! (`ed25519-sha512.bin`), `--public-key-format full`
//! (`ecdsa-p256-pubkey.bin`) and `--pure` (`ed25519-pure.bin`).
//! `other-p256.bin` is signed by a key no test registers; `unsigned.bin` has
//! no `-k`. `rsa-4096.pub.pem` is from `openssl genrsa 4096`.

use crate::common;
use crate::common::{body_json, create_module, multipart_upload, req};
use axum::Router;
use axum::http::StatusCode;
use raptor::state::AppState;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tower::ServiceExt;

macro_rules! fixture {
    ($name:literal) => {
        include_bytes!(concat!("../fixtures/mcuboot/sig/", $name))
    };
}

const P256_PEM: &[u8] = fixture!("ecdsa-p256.pub.pem");
const RSA3072_PEM: &[u8] = fixture!("rsa-3072.pub.pem");
/// The KEYHASH TLV `imgtool dumpinfo` prints for `ecdsa-p256.bin`.
const P256_KEYHASH: &str = "89a46b0761904a43524e237bf6be1420bf75e65a77a178657c853802b12fca80";
/// The KEYHASH TLV of `other-p256.bin`.
const OTHER_KEYHASH: &str = "cd681f2c59b7492dec4742a634bd4f65543238519daadf212d4720376fecbd02";

async fn type_id(app: &Router, key: &str) -> i64 {
    let resp = app
        .clone()
        .oneshot(req("GET", "/rest/v1/softwaremoduletypes", None))
        .await
        .unwrap();
    body_json(resp).await["content"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["key"] == key)
        .unwrap()["id"]
        .as_i64()
        .unwrap()
}

async fn add_key(app: &Router, type_id: i64, pem: &[u8]) -> (StatusCode, Value) {
    let resp = app
        .clone()
        .oneshot(req(
            "POST",
            &format!("/rest/v1/softwaremoduletypes/{type_id}/keys"),
            Some(json!({"pem": std::str::from_utf8(pem).unwrap()})),
        ))
        .await
        .unwrap();
    (resp.status(), body_json(resp).await)
}

async fn upload(app: &Router, module: i64, bytes: &[u8]) -> (StatusCode, Value) {
    let resp = app
        .clone()
        .oneshot(multipart_upload(
            &format!("/rest/v1/softwaremodules/{module}/artifacts"),
            "zephyr.signed.bin",
            bytes,
        ))
        .await
        .unwrap();
    (resp.status(), body_json(resp).await)
}

async fn dry_run(app: &Router, type_id: i64, bytes: &[u8]) -> (StatusCode, Value) {
    let resp = app
        .clone()
        .oneshot(multipart_upload(
            &format!("/rest/v1/softwaremoduletypes/{type_id}/keys/verify"),
            "zephyr.signed.bin",
            bytes,
        ))
        .await
        .unwrap();
    (resp.status(), body_json(resp).await)
}

async fn artifact_count(app: &Router, module: i64) -> usize {
    let resp = app
        .clone()
        .oneshot(req(
            "GET",
            &format!("/rest/v1/softwaremodules/{module}/artifacts"),
            None,
        ))
        .await
        .unwrap();
    body_json(resp).await.as_array().unwrap().len()
}

async fn stored(st: &AppState, bytes: &[u8]) -> bool {
    st.store
        .exists(&hex::encode(Sha256::digest(bytes)))
        .await
        .unwrap()
}

/// An `os` module whose type has the P-256 key registered.
async fn keyed() -> (Router, AppState, i64, i64) {
    let (app, st) = common::setup().await;
    let os = type_id(&app, "os").await;
    assert_eq!(add_key(&app, os, P256_PEM).await.0, StatusCode::CREATED);
    let module = create_module(&app, "fw").await;
    (app, st, os, module)
}

#[tokio::test]
async fn key_crud() {
    let (app, _) = common::setup().await;
    let os = type_id(&app, "os").await;
    let (status, k) = add_key(&app, os, P256_PEM).await;
    assert_eq!(status, StatusCode::CREATED);
    assert_eq!(k["algorithm"], "ecdsa-p256");
    assert_eq!(k["keyHash"], P256_KEYHASH);
    let (status, _) = add_key(&app, os, P256_PEM).await;
    assert_eq!(status, StatusCode::CONFLICT);
    let (status, body) = add_key(&app, os, fixture!("rsa-4096.pub.pem")).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(
        body["message"].as_str().unwrap().contains("RSA-4096"),
        "{body}"
    );
    assert_eq!(
        add_key(&app, os, b"not a key").await.0,
        StatusCode::BAD_REQUEST
    );
    let (status, r) = add_key(&app, os, RSA3072_PEM).await;
    assert_eq!(status, StatusCode::CREATED);
    assert_eq!(r["algorithm"], "rsa-3072");

    let keys_uri = format!("/rest/v1/softwaremoduletypes/{os}/keys");
    let list = body_json(
        app.clone()
            .oneshot(req("GET", &keys_uri, None))
            .await
            .unwrap(),
    )
    .await;
    let hashes: Vec<_> = list
        .as_array()
        .unwrap()
        .iter()
        .map(|k| k["keyHash"].clone())
        .collect();
    assert_eq!(hashes, vec![k["keyHash"].clone(), r["keyHash"].clone()]);

    let one = format!("{keys_uri}/{}", k["id"]);
    assert_eq!(
        common::status(&app, req("DELETE", &one, None)).await,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        common::status(&app, req("DELETE", &one, None)).await,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        common::status(
            &app,
            req("GET", "/rest/v1/softwaremoduletypes/999/keys", None)
        )
        .await,
        StatusCode::NOT_FOUND
    );
}

#[tokio::test]
async fn upload_signed_by_a_registered_key_is_accepted() {
    let (app, _, os, module) = keyed().await;
    assert_eq!(add_key(&app, os, RSA3072_PEM).await.0, StatusCode::CREATED);
    assert_eq!(
        upload(&app, module, fixture!("ecdsa-p256.bin")).await.0,
        StatusCode::CREATED
    );
    let other = create_module(&app, "fw2").await;
    assert_eq!(
        upload(&app, other, fixture!("rsa-3072.bin")).await.0,
        StatusCode::CREATED
    );
}

#[tokio::test]
async fn wrong_key_is_rejected_naming_both_hashes() {
    let (app, st, _, module) = keyed().await;
    let img = fixture!("other-p256.bin");
    let (status, body) = upload(&app, module, img).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let msg = body["message"].as_str().unwrap();
    assert!(
        msg.contains(OTHER_KEYHASH) && msg.contains(P256_KEYHASH),
        "{msg}"
    );
    assert_eq!(artifact_count(&app, module).await, 0);
    assert!(
        !stored(&st, img).await,
        "a rejected upload must not reach the store"
    );
}

#[tokio::test]
async fn tampered_unsigned_and_non_mcuboot_are_rejected() {
    let (app, st, _, module) = keyed().await;
    let mut tampered = fixture!("ecdsa-p256.bin").to_vec();
    tampered[0x40] ^= 1;
    for (bytes, expect) in [
        (&tampered[..], "does not match its contents"),
        (fixture!("unsigned.bin"), "not signed"),
        (b"a rootfs image", "not an MCUboot image"),
    ] {
        let (status, body) = upload(&app, module, bytes).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        assert!(body["message"].as_str().unwrap().contains(expect), "{body}");
        assert!(!stored(&st, bytes).await);
    }
    assert_eq!(artifact_count(&app, module).await, 0);
}

#[tokio::test]
async fn type_without_keys_accepts_anything() {
    let (app, _, _, _) = keyed().await;
    let resp = app
        .clone()
        .oneshot(req(
            "POST",
            "/rest/v1/softwaremodules",
            Some(json!([{"name": "app", "version": "1", "type": "application"}])),
        ))
        .await
        .unwrap();
    let app_module = body_json(resp).await[0]["id"].as_i64().unwrap();
    assert_eq!(
        upload(&app, app_module, fixture!("other-p256.bin")).await.0,
        StatusCode::CREATED
    );
    assert_eq!(
        upload_named(&app, app_module, b"rootfs").await,
        StatusCode::CREATED
    );
}

async fn upload_named(app: &Router, module: i64, bytes: &[u8]) -> StatusCode {
    common::status(
        app,
        multipart_upload(
            &format!("/rest/v1/softwaremodules/{module}/artifacts"),
            "rootfs.ext4",
            bytes,
        ),
    )
    .await
}

#[tokio::test]
async fn dry_run_checks_without_storing() {
    let (app, st, os, _) = keyed().await;
    let (status, body) = dry_run(&app, os, fixture!("ecdsa-p256.bin")).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body, json!({"keyHash": P256_KEYHASH}));
    let img = fixture!("other-p256.bin");
    let (status, body) = dry_run(&app, os, img).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(
        body["message"].as_str().unwrap().contains(OTHER_KEYHASH),
        "{body}"
    );
    assert!(!stored(&st, img).await);
    assert!(!stored(&st, fixture!("ecdsa-p256.bin")).await);

    let fw = type_id(&app, "application").await;
    assert_eq!(
        dry_run(&app, fw, img).await,
        (StatusCode::OK, json!({"keyHash": null}))
    );
}

#[tokio::test]
async fn deleting_a_type_deletes_its_keys() {
    let (app, _) = common::setup().await;
    let resp = app
        .clone()
        .oneshot(req(
            "POST",
            "/rest/v1/softwaremoduletypes",
            Some(json!([{"key": "mcu", "name": "MCU"}])),
        ))
        .await
        .unwrap();
    let id = body_json(resp).await[0]["id"].as_i64().unwrap();
    assert_eq!(add_key(&app, id, P256_PEM).await.0, StatusCode::CREATED);
    let uri = format!("/rest/v1/softwaremoduletypes/{id}");
    assert_eq!(
        common::status(&app, req("DELETE", &uri, None)).await,
        StatusCode::OK
    );
    assert_eq!(
        common::status(&app, req("GET", &format!("{uri}/keys"), None)).await,
        StatusCode::NOT_FOUND
    );
}
