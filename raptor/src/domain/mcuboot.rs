//! MCUboot image inspection on artifact upload (#198): records the image
//! version and the hash of the signing key as software-module metadata, so an
//! operator can see which key signed a release without downloading it.
//! Informational only: an artifact this cannot parse stores nothing and the
//! upload still succeeds.
//!
//! [`verify`] (#197) is the enforcing half: when a module's type has signing
//! keys, the upload must be an image signed by one of them.
//!
//! Layout per mcuboot `boot/bootutil/include/bootutil/image.h` and imgtool's
//! `image.py`: a 32-byte little-endian header, `hdr_size` bytes from the start
//! of the image, then `img_size` payload bytes, then an optional protected TLV
//! area (magic `0x6908`) and the unprotected one (`0x6907`), each led by
//! `{u16 magic, u16 total_len}` with `total_len` counting that 4-byte info.
//! Big-endian images (`imgtool --endian big`) fail the magic check.

use crate::entity::sm_metadata;
use crate::error::AppError;
use crate::state::AppState;
use crate::storage::Spooled;
use futures::StreamExt;
use sea_orm::sea_query::OnConflict;
use sea_orm::{
    ActiveValue::Set, ColumnTrait, EntityTrait, PaginatorTrait, QueryFilter, TransactionTrait,
};
use sha2::{Digest, Sha256, Sha384, Sha512};
use std::ops::Range;

/// Module metadata key holding the lowercase-hex signing-key hash.
pub const KEYHASH_KEY: &str = "mcuboot.keyhash";
/// Module metadata key holding the image version, `major.minor.revision+build`.
pub const VERSION_KEY: &str = "mcuboot.version";

const IMAGE_MAGIC: u32 = 0x96f3_b83d;
const HEADER_SIZE: usize = 32;
const TLV_INFO_MAGIC: u16 = 0x6907;
const TLV_PROT_INFO_MAGIC: u16 = 0x6908;
const TLV_INFO_SIZE: usize = 4;
const TLV_KEYHASH: u16 = 0x01;
const TLV_PUBKEY: u16 = 0x02;
const TLV_SHA256: u16 = 0x10;
const TLV_SHA384: u16 = 0x11;
const TLV_SHA512: u16 = 0x12;
const TLV_RSA2048_PSS: u16 = 0x20;
const TLV_ECDSA_SIG: u16 = 0x22;
const TLV_RSA3072_PSS: u16 = 0x23;
const TLV_ED25519: u16 = 0x24;
const TLV_SIG_PURE: u16 = 0x25;
/// Upper bound of both TLV areas together: each length is a `u16`.
const MAX_TLV_AREA: u64 = 2 * u16::MAX as u64;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImageInfo {
    pub version: String,
    /// `None` for an unsigned image (no `KEYHASH` or `PUBKEY` TLV).
    pub keyhash: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Header {
    protect_tlv_size: u16,
    version: String,
    tlv_off: u64,
}

fn u16_at(b: &[u8], off: usize) -> Option<u16> {
    Some(u16::from_le_bytes(b.get(off..off + 2)?.try_into().ok()?))
}

fn u32_at(b: &[u8], off: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(off..off + 4)?.try_into().ok()?))
}

/// Parses the fixed image header; `None` unless it starts with the MCUboot
/// magic and claims a header at least as large as the struct.
pub fn parse_header(b: &[u8]) -> Option<Header> {
    if u32_at(b, 0)? != IMAGE_MAGIC {
        return None;
    }
    let hdr_size = u16_at(b, 8)?;
    if usize::from(hdr_size) < HEADER_SIZE {
        return None;
    }
    let img_size = u32_at(b, 12)?;
    let (major, minor) = (*b.get(20)?, *b.get(21)?);
    let revision = u16_at(b, 22)?;
    let build = u32_at(b, 24)?;
    Some(Header {
        protect_tlv_size: u16_at(b, 10)?,
        version: format!("{major}.{minor}.{revision}+{build}"),
        tlv_off: u64::from(hdr_size) + u64::from(img_size),
    })
}

impl Header {
    /// Byte range of the blob that holds the TLV areas, clamped to `size`;
    /// `None` if the blob ends before the first TLV info.
    pub fn tlv_range(&self, size: u64) -> Option<Range<u64>> {
        let start = self.tlv_off;
        (start + TLV_INFO_SIZE as u64 <= size).then(|| start..size.min(start + MAX_TLV_AREA))
    }

    /// Walks the TLV areas, `area` starting at [`Self::tlv_range`]'s start.
    /// `None` if they are missing or run past `area` (truncated image).
    pub fn parse_tlvs(&self, area: &[u8]) -> Option<ImageInfo> {
        let t = self.walk_tlvs(area)?;
        Some(ImageInfo {
            version: self.version.clone(),
            keyhash: t.keyhash().map(hex::encode),
        })
    }

    /// The unprotected TLVs this module reads; the last of a kind wins.
    fn walk_tlvs<'a>(&self, area: &'a [u8]) -> Option<Tlvs<'a>> {
        let mut off = 0usize;
        if u16_at(area, 0)? == TLV_PROT_INFO_MAGIC {
            let tot = u16_at(area, 2)?;
            if self.protect_tlv_size != 0 && tot != self.protect_tlv_size {
                return None;
            }
            off = usize::from(tot);
        }
        if u16_at(area, off)? != TLV_INFO_MAGIC {
            return None;
        }
        let end = off + usize::from(u16_at(area, off + 2)?);
        if end > area.len() {
            return None;
        }
        off += TLV_INFO_SIZE;
        let mut t = Tlvs::default();
        while off < end {
            let kind = u16_at(area, off)?;
            let len = usize::from(u16_at(area, off + 2)?);
            let value = area
                .get(off + 4..off + 4 + len)
                .filter(|_| off + 4 + len <= end)?;
            match kind {
                TLV_KEYHASH => t.keyhash = Some(value),
                TLV_PUBKEY => t.pubkey = Some(value),
                TLV_SHA256 | TLV_SHA384 | TLV_SHA512 => t.hash = Some((kind, value)),
                TLV_RSA2048_PSS | TLV_ECDSA_SIG | TLV_RSA3072_PSS | TLV_ED25519 => {
                    t.sig = Some((kind, value))
                }
                TLV_SIG_PURE => t.pure = true,
                _ => {}
            }
            off += 4 + len;
        }
        Some(t)
    }

    /// Bytes the image hash covers: header, body and protected TLVs.
    fn hashed_len(&self) -> u64 {
        self.tlv_off + u64::from(self.protect_tlv_size)
    }
}

#[derive(Default)]
struct Tlvs<'a> {
    keyhash: Option<&'a [u8]>,
    pubkey: Option<&'a [u8]>,
    hash: Option<(u16, &'a [u8])>,
    sig: Option<(u16, &'a [u8])>,
    pure: bool,
}

impl Tlvs<'_> {
    /// The `KEYHASH` TLV, or else the image hash algorithm over the `PUBKEY`
    /// TLV: imgtool's KEYHASH is that hash over the same key bytes it embeds
    /// as PUBKEY with `--public-key-format full`. With no known hash TLV we
    /// can't tell which algorithm, so there is no key hash.
    fn keyhash(&self) -> Option<Vec<u8>> {
        if let Some(k) = self.keyhash {
            return Some(k.to_vec());
        }
        Some(HashAlg::from_tlv(self.hash?.0)?.digest(self.pubkey?))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HashAlg {
    Sha256,
    Sha384,
    Sha512,
}

impl HashAlg {
    fn from_tlv(kind: u16) -> Option<Self> {
        match kind {
            TLV_SHA256 => Some(Self::Sha256),
            TLV_SHA384 => Some(Self::Sha384),
            TLV_SHA512 => Some(Self::Sha512),
            _ => None,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Sha256 => "sha256",
            Self::Sha384 => "sha384",
            Self::Sha512 => "sha512",
        }
    }

    fn digest(self, b: &[u8]) -> Vec<u8> {
        let mut h = Hasher::new(self);
        h.update(b);
        h.finalize()
    }
}

enum Hasher {
    Sha256(Sha256),
    Sha384(Sha384),
    Sha512(Sha512),
}

impl Hasher {
    fn new(alg: HashAlg) -> Self {
        match alg {
            HashAlg::Sha256 => Self::Sha256(Sha256::new()),
            HashAlg::Sha384 => Self::Sha384(Sha384::new()),
            HashAlg::Sha512 => Self::Sha512(Sha512::new()),
        }
    }

    fn update(&mut self, b: &[u8]) {
        match self {
            Self::Sha256(h) => h.update(b),
            Self::Sha384(h) => h.update(b),
            Self::Sha512(h) => h.update(b),
        }
    }

    fn finalize(self) -> Vec<u8> {
        match self {
            Self::Sha256(h) => h.finalize().to_vec(),
            Self::Sha384(h) => h.finalize().to_vec(),
            Self::Sha512(h) => h.finalize().to_vec(),
        }
    }
}

/// Parses a whole image held in memory.
pub fn parse_image(b: &[u8]) -> Option<ImageInfo> {
    let h = parse_header(b)?;
    let r = h.tlv_range(b.len() as u64)?;
    h.parse_tlvs(b.get(r.start as usize..r.end as usize)?)
}

async fn read_range(st: &AppState, sha256: &str, r: Range<u64>) -> std::io::Result<Vec<u8>> {
    let mut stream = st.store.open(sha256, Some(r)).await?;
    let mut out = Vec::new();
    while let Some(chunk) = stream.next().await {
        out.extend_from_slice(&chunk?);
    }
    Ok(out)
}

/// Reads the header and TLV areas of a stored blob back with two ranged reads.
async fn inspect(st: &AppState, sha256: &str, size: u64) -> std::io::Result<Option<ImageInfo>> {
    if size < HEADER_SIZE as u64 {
        return Ok(None);
    }
    let head = read_range(st, sha256, 0..HEADER_SIZE as u64).await?;
    let Some(h) = parse_header(&head) else {
        return Ok(None);
    };
    let Some(r) = h.tlv_range(size) else {
        return Ok(None);
    };
    let area = read_range(st, sha256, r).await?;
    Ok(h.parse_tlvs(&area))
}

/// Records an uploaded artifact's MCUboot version and key hash on its module,
/// replacing earlier values. Never fails the upload: a read or DB error, or a
/// full metadata quota, is logged and the metadata skipped. Does nothing
/// unless `[artifacts] inspect_mcuboot` is set.
pub async fn record_upload(st: &AppState, module_id: i64, sha256: &str, size: i64) {
    if !st.cfg.artifacts.inspect_mcuboot {
        return;
    }
    let info = match inspect(st, sha256, size.max(0) as u64).await {
        Ok(Some(info)) => info,
        Ok(None) => return,
        Err(e) => {
            tracing::warn!(module_id, sha256, error = %e, "reading artifact for MCUboot header");
            return;
        }
    };
    if let Err(e) = store(st, module_id, &info).await {
        tracing::warn!(module_id, sha256, error = ?e, "MCUboot metadata not recorded");
    }
}

async fn store(
    st: &AppState,
    module_id: i64,
    info: &ImageInfo,
) -> Result<(), crate::error::AppError> {
    let mut entries = vec![(VERSION_KEY, info.version.clone())];
    if let Some(k) = &info.keyhash {
        entries.push((KEYHASH_KEY, k.clone()));
    }
    let keys: Vec<&str> = entries.iter().map(|(k, _)| *k).collect();
    let of_module =
        || sm_metadata::Entity::find().filter(sm_metadata::Column::ModuleId.eq(module_id));
    let current = of_module().count(&st.db).await?;
    let present = of_module()
        .filter(sm_metadata::Column::Key.is_in(keys.clone()))
        .count(&st.db)
        .await?;
    crate::domain::quota::assert_quota(
        current,
        keys.len() as u64 - present,
        st.cfg.quota.max_metadata_entries_per_software_module,
        "metadata",
        &format!("software module {module_id}"),
    )?;
    let rows = entries.into_iter().map(|(k, v)| sm_metadata::ActiveModel {
        module_id: Set(module_id),
        key: Set(k.to_string()),
        value: Set(v),
        target_visible: Set(false),
        ..Default::default()
    });
    let txn = st.db.begin().await?;
    if info.keyhash.is_none() {
        // An unsigned image replaces a signed one: its old key hash would lie.
        sm_metadata::Entity::delete_many()
            .filter(sm_metadata::Column::ModuleId.eq(module_id))
            .filter(sm_metadata::Column::Key.eq(KEYHASH_KEY))
            .exec(&txn)
            .await?;
    }
    sm_metadata::Entity::insert_many(rows)
        .on_conflict(
            OnConflict::columns([sm_metadata::Column::ModuleId, sm_metadata::Column::Key])
                .update_columns([
                    sm_metadata::Column::Value,
                    sm_metadata::Column::TargetVisible,
                ])
                .to_owned(),
        )
        .exec(&txn)
        .await?;
    txn.commit().await?;
    Ok(())
}

// --- Signature check (#197) -------------------------------------------------
//
// What imgtool 2.5.1 signs: ECDSA (DER, `ECDSA_SIG`) and RSA-PSS (MGF1-SHA256,
// 32-byte salt) sign the payload with the same hash as the image hash TLV
// (imgtool allows no other pairing), so they verify as a prehash of it.
// Ed25519 signs the image hash bytes as its message, unless `SIG_PURE`.

enum Verifier {
    P256(p256::ecdsa::VerifyingKey),
    P384(p384::ecdsa::VerifyingKey),
    Ed25519(ed25519_dalek::VerifyingKey),
    Rsa(rsa::RsaPublicKey),
}

/// A public key an image may be signed with, parsed from SubjectPublicKeyInfo
/// PEM (`imgtool getpub --encoding pem`).
pub struct SigningKey {
    /// `ecdsa-p256`, `ecdsa-p384`, `ed25519`, `rsa-2048` or `rsa-3072`.
    pub algorithm: &'static str,
    verifier: Verifier,
    /// The bytes imgtool hashes into `KEYHASH`: SubjectPublicKeyInfo DER for
    /// ECDSA and Ed25519, PKCS#1 `RSAPublicKey` DER for RSA.
    imgtool_bytes: Vec<u8>,
}

impl SigningKey {
    /// `Err` names why the PEM is not an accepted key.
    pub fn from_pem(pem: &str) -> Result<Self, String> {
        // ed25519-dalek 3 implements the pkcs8 0.11 traits; the other key types use 0.10.
        use ed25519_dalek::pkcs8::{DecodePublicKey as _, EncodePublicKey as _};
        use p256::pkcs8::{DecodePublicKey, EncodePublicKey};
        use rsa::pkcs1::EncodeRsaPublicKey;
        use rsa::traits::PublicKeyParts;
        let pem = pem.trim();
        let der_err = |e: &dyn std::fmt::Display| format!("encoding the public key: {e}");
        if let Ok(k) = p256::PublicKey::from_public_key_pem(pem) {
            return Ok(Self {
                algorithm: "ecdsa-p256",
                imgtool_bytes: k.to_public_key_der().map_err(|e| der_err(&e))?.into_vec(),
                verifier: Verifier::P256(k.into()),
            });
        }
        if let Ok(k) = p384::PublicKey::from_public_key_pem(pem) {
            return Ok(Self {
                algorithm: "ecdsa-p384",
                imgtool_bytes: k.to_public_key_der().map_err(|e| der_err(&e))?.into_vec(),
                verifier: Verifier::P384(k.into()),
            });
        }
        if let Ok(k) = ed25519_dalek::VerifyingKey::from_public_key_pem(pem) {
            return Ok(Self {
                algorithm: "ed25519",
                imgtool_bytes: k.to_public_key_der().map_err(|e| der_err(&e))?.into_vec(),
                verifier: Verifier::Ed25519(k),
            });
        }
        if let Ok(k) = rsa::RsaPublicKey::from_public_key_pem(pem) {
            let algorithm = match k.size() * 8 {
                2048 => "rsa-2048",
                3072 => "rsa-3072",
                bits => {
                    return Err(format!(
                        "RSA-{bits} keys are not supported by MCUboot: use 2048 or 3072 bits"
                    ));
                }
            };
            return Ok(Self {
                algorithm,
                imgtool_bytes: k.to_pkcs1_der().map_err(|e| der_err(&e))?.into_vec(),
                verifier: Verifier::Rsa(k),
            });
        }
        Err("not a PEM public key (BEGIN PUBLIC KEY) for ECDSA P-256, ECDSA P-384, Ed25519, RSA-2048 or RSA-3072".into())
    }

    /// Lowercase hex SHA-256 of the key, which is the `KEYHASH` of a SHA-256 image.
    pub fn key_hash(&self) -> String {
        hex::encode(HashAlg::Sha256.digest(&self.imgtool_bytes))
    }

    fn key_hash_for(&self, alg: HashAlg) -> Vec<u8> {
        alg.digest(&self.imgtool_bytes)
    }

    /// Checks `sig` (a signature TLV of `kind`) over an image whose `alg`
    /// hash is `digest`.
    fn verify(&self, kind: u16, alg: HashAlg, digest: &[u8], sig: &[u8]) -> Result<(), String> {
        use p256::ecdsa::signature::hazmat::PrehashVerifier;
        let mismatch = || {
            format!(
                "a {} key cannot check a {} image with signature TLV 0x{kind:02x}",
                self.algorithm,
                alg.name()
            )
        };
        let bad = || {
            format!(
                "signature does not verify against {} key {}",
                self.algorithm,
                self.key_hash()
            )
        };
        // imgtool `--pad-sig` (MCUboot < 1.5) pads ECDSA DER with zeros.
        let der = |sig: &[u8]| sig.get(..2 + usize::from(*sig.get(1)?)).map(<[u8]>::to_vec);
        match &self.verifier {
            Verifier::P256(k) if kind == TLV_ECDSA_SIG && alg == HashAlg::Sha256 => {
                let s = der(sig).and_then(|d| p256::ecdsa::Signature::from_der(&d).ok());
                s.and_then(|s| k.verify_prehash(digest, &s).ok())
                    .ok_or_else(bad)
            }
            Verifier::P384(k) if kind == TLV_ECDSA_SIG && alg == HashAlg::Sha384 => {
                let s = der(sig).and_then(|d| p384::ecdsa::Signature::from_der(&d).ok());
                s.and_then(|s| k.verify_prehash(digest, &s).ok())
                    .ok_or_else(bad)
            }
            Verifier::Ed25519(k) if kind == TLV_ED25519 => {
                use ed25519_dalek::Verifier as _;
                let s = ed25519_dalek::Signature::from_slice(sig).ok();
                s.and_then(|s| k.verify(digest, &s).ok()).ok_or_else(bad)
            }
            Verifier::Rsa(k)
                if alg == HashAlg::Sha256
                    && matches!(
                        (kind, self.algorithm),
                        (TLV_RSA2048_PSS, "rsa-2048") | (TLV_RSA3072_PSS, "rsa-3072")
                    ) =>
            {
                let pss = rsa::Pss::new::<rsa::sha2::Sha256>();
                k.verify(pss, digest, sig).map_err(|_| bad())
            }
            _ => Err(mismatch()),
        }
    }
}

/// A software-module type's signing keys, loaded for one upload.
pub struct TypeKeys {
    type_key: String,
    keys: Vec<SigningKey>,
}

impl TypeKeys {
    pub async fn load(st: &AppState, type_id: i64) -> Result<Self, AppError> {
        use crate::entity::{sm_type_key, software_module_type};
        let t = software_module_type::Entity::find_by_id(type_id)
            .one(&st.db)
            .await?
            .ok_or(AppError::NotFound("software module type"))?;
        let rows = sm_type_key::Entity::find()
            .filter(sm_type_key::Column::SmTypeId.eq(type_id))
            .all(&st.db)
            .await?;
        let keys = rows
            .iter()
            .map(|r| {
                SigningKey::from_pem(&r.pem).map_err(|e| {
                    AppError::Io(std::io::Error::other(format!(
                        "stored key {} on software module type {}: {e}",
                        r.id, t.key
                    )))
                })
            })
            .collect::<Result<_, _>>()?;
        Ok(Self {
            type_key: t.key,
            keys,
        })
    }

    /// `Ok(None)` without keys (no check), else [`verify`]'s key hash.
    pub async fn check(&self, sp: &Spooled) -> Result<Option<String>, AppError> {
        if self.keys.is_empty() {
            return Ok(None);
        }
        verify(sp, &self.type_key, &self.keys).await.map(Some)
    }
}

async fn read_spooled(sp: &Spooled, r: Range<u64>) -> std::io::Result<Vec<u8>> {
    let mut stream = sp.open(Some(r)).await?;
    let mut out = Vec::new();
    while let Some(chunk) = stream.next().await {
        out.extend_from_slice(&chunk?);
    }
    Ok(out)
}

/// Checks a spooled upload against the signing keys of software-module type
/// `type_key`, returning the hex key hash of the key that signed it. The
/// `400` names the key hash found and the ones accepted.
pub async fn verify(sp: &Spooled, type_key: &str, keys: &[SigningKey]) -> Result<String, AppError> {
    let reject = |why: String| {
        AppError::BadRequest(format!(
            "artifact rejected: {why}; software module type '{type_key}' only accepts MCUboot images signed by one of its {} registered key(s)",
            keys.len()
        ))
    };
    let size = sp.meta.size.max(0) as u64;
    let not_mcuboot = || reject("not an MCUboot image (or a truncated or big-endian one)".into());
    if size < HEADER_SIZE as u64 {
        return Err(not_mcuboot());
    }
    let head = read_spooled(sp, 0..HEADER_SIZE as u64).await?;
    let h = parse_header(&head).ok_or_else(not_mcuboot)?;
    let r = h.tlv_range(size).ok_or_else(not_mcuboot)?;
    let area = read_spooled(sp, r).await?;
    let t = h.walk_tlvs(&area).ok_or_else(not_mcuboot)?;
    if t.pure {
        return Err(reject(
            "pure signatures (SIG_PURE TLV) are not supported".into(),
        ));
    }
    let Some((hash_kind, expected)) = t.hash else {
        return Err(reject(
            "the image has no SHA256, SHA384 or SHA512 hash TLV".into(),
        ));
    };
    let alg = HashAlg::from_tlv(hash_kind).ok_or_else(not_mcuboot)?;
    let accepted = || {
        keys.iter()
            .map(|k| hex::encode(k.key_hash_for(alg)))
            .collect::<Vec<_>>()
            .join(", ")
    };
    let Some((sig_kind, sig)) = t.sig else {
        return Err(reject(format!(
            "the image is not signed; accepted key hashes ({}): {}",
            alg.name(),
            accepted()
        )));
    };
    let Some(found) = t.keyhash() else {
        return Err(reject(
            "the image has no KEYHASH or PUBKEY TLV naming its key".into(),
        ));
    };
    let Some(key) = keys.iter().find(|k| k.key_hash_for(alg) == found) else {
        return Err(reject(format!(
            "signed by key hash {} ({}), which is not registered; accepted key hashes: {}",
            hex::encode(&found),
            alg.name(),
            accepted()
        )));
    };
    let mut hasher = Hasher::new(alg);
    let mut stream = sp.open(Some(0..h.hashed_len().min(size))).await?;
    while let Some(chunk) = stream.next().await {
        hasher.update(&chunk?);
    }
    if hasher.finalize() != expected {
        return Err(reject(
            "the image hash does not match its contents (tampered or corrupt)".into(),
        ));
    }
    key.verify(sig_kind, alg, expected, sig).map_err(reject)?;
    Ok(hex::encode(found))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Hand-built little-endian image: header, payload, optional protected
    /// TLV area, then the unprotected TLVs given.
    fn image(version: (u8, u8, u16, u32), prot: &[(u16, &[u8])], tlvs: &[(u16, &[u8])]) -> Vec<u8> {
        let area = |magic: u16, tlvs: &[(u16, &[u8])]| {
            let mut body = Vec::new();
            for (t, v) in tlvs {
                body.extend_from_slice(&t.to_le_bytes());
                body.extend_from_slice(&(v.len() as u16).to_le_bytes());
                body.extend_from_slice(v);
            }
            let mut a = magic.to_le_bytes().to_vec();
            a.extend_from_slice(&((body.len() + 4) as u16).to_le_bytes());
            a.extend(body);
            a
        };
        let prot_area = if prot.is_empty() {
            vec![]
        } else {
            area(TLV_PROT_INFO_MAGIC, prot)
        };
        let payload = [0xa5u8; 64];
        let mut b = Vec::new();
        b.extend_from_slice(&IMAGE_MAGIC.to_le_bytes());
        b.extend_from_slice(&0u32.to_le_bytes()); // load addr
        b.extend_from_slice(&0x200u16.to_le_bytes()); // hdr_size
        b.extend_from_slice(&(prot_area.len() as u16).to_le_bytes());
        b.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        b.extend_from_slice(&0u32.to_le_bytes()); // flags
        b.push(version.0);
        b.push(version.1);
        b.extend_from_slice(&version.2.to_le_bytes());
        b.extend_from_slice(&version.3.to_le_bytes());
        b.resize(0x200, 0);
        b.extend_from_slice(&payload);
        b.extend(prot_area);
        b.extend(area(TLV_INFO_MAGIC, tlvs));
        b
    }

    #[test]
    fn keyhash_and_version() {
        let kh = [0x11u8; 32];
        let b = image(
            (1, 2, 3, 4),
            &[(0x50, &[1, 0, 0, 0])],
            &[(TLV_SHA256, &[0; 32]), (TLV_KEYHASH, &kh), (0x22, &[0; 64])],
        );
        assert_eq!(
            parse_image(&b),
            Some(ImageInfo {
                version: "1.2.3+4".into(),
                keyhash: Some(hex::encode(kh)),
            })
        );
    }

    #[test]
    fn pubkey_hashed_with_image_hash_algorithm() {
        let key = b"public key bytes";
        let b = image(
            (0, 1, 0, 0),
            &[],
            &[(TLV_SHA256, &[0; 32]), (TLV_PUBKEY, key)],
        );
        assert_eq!(
            parse_image(&b).unwrap().keyhash,
            Some(hex::encode(Sha256::digest(key)))
        );
        let b = image(
            (0, 1, 0, 0),
            &[],
            &[(TLV_SHA384, &[0; 48]), (TLV_PUBKEY, key)],
        );
        assert_eq!(
            parse_image(&b).unwrap().keyhash,
            Some(hex::encode(Sha384::digest(key)))
        );
        let b = image(
            (0, 1, 0, 0),
            &[],
            &[(TLV_SHA512, &[0; 64]), (TLV_PUBKEY, key)],
        );
        assert_eq!(
            parse_image(&b).unwrap().keyhash,
            Some(hex::encode(Sha512::digest(key)))
        );
    }

    #[test]
    fn pubkey_without_known_hash_tlv_records_no_keyhash() {
        let key = b"public key bytes";
        for tlvs in [
            &[(TLV_PUBKEY, &key[..])][..],
            &[(0x13, &[0; 32][..]), (TLV_PUBKEY, &key[..])][..],
        ] {
            let info = parse_image(&image((0, 1, 0, 0), &[], tlvs)).unwrap();
            assert_eq!(info.keyhash, None);
        }
    }

    #[test]
    fn rejects_protected_area_size_mismatch() {
        let mut b = image(
            (1, 0, 0, 0),
            &[(0x50, &[1, 0, 0, 0])],
            &[(TLV_KEYHASH, &[0x11; 32])],
        );
        assert!(parse_image(&b).is_some());
        let prot = u16_at(&b, 10).unwrap();
        b[10..12].copy_from_slice(&(prot + 4).to_le_bytes());
        assert_eq!(parse_image(&b), None);
    }

    #[test]
    fn unsigned_image_has_version_only() {
        let b = image((2, 0, 0, 0), &[], &[(TLV_SHA256, &[0; 32])]);
        assert_eq!(
            parse_image(&b),
            Some(ImageInfo {
                version: "2.0.0+0".into(),
                keyhash: None
            })
        );
    }

    #[test]
    fn rejects_non_mcuboot_and_truncated() {
        assert_eq!(parse_image(b"hello world"), None);
        assert_eq!(parse_image(&[0u8; 4096]), None);
        let b = image((1, 0, 0, 0), &[], &[(TLV_KEYHASH, &[0x11; 32])]);
        for cut in [10, HEADER_SIZE, 0x200 + 10, b.len() - 1] {
            assert_eq!(parse_image(&b[..cut]), None, "cut at {cut}");
        }
    }

    mod signature {
        use super::super::*;
        use crate::storage::ArtifactStore;

        macro_rules! fixture {
            ($name:literal) => {
                include_bytes!(concat!("../../tests/fixtures/mcuboot/sig/", $name))
            };
        }

        fn key(pem: &[u8]) -> SigningKey {
            SigningKey::from_pem(std::str::from_utf8(pem).unwrap()).unwrap()
        }

        async fn check(bytes: &[u8], keys: &[SigningKey]) -> Result<String, String> {
            let dir = tempfile::tempdir().unwrap();
            let store = ArtifactStore::new(dir.path().to_path_buf()).unwrap();
            let chunk = bytes::Bytes::copy_from_slice(bytes);
            let sp = store
                .spool(futures::stream::iter([Ok::<_, std::io::Error>(chunk)]))
                .await
                .unwrap();
            verify(&sp, "firmware", keys).await.map_err(|e| match e {
                AppError::BadRequest(m) => m,
                other => panic!("{other:?}"),
            })
        }

        fn tlv_keyhash(bytes: &[u8]) -> String {
            parse_image(bytes).unwrap().keyhash.unwrap()
        }

        #[test]
        fn key_hash_matches_imgtool_keyhash() {
            for (pem, img, alg) in [
                (
                    &fixture!("ecdsa-p256.pub.pem")[..],
                    &fixture!("ecdsa-p256.bin")[..],
                    "ecdsa-p256",
                ),
                (
                    fixture!("ed25519.pub.pem"),
                    fixture!("ed25519.bin"),
                    "ed25519",
                ),
                (
                    fixture!("rsa-2048.pub.pem"),
                    fixture!("rsa-2048.bin"),
                    "rsa-2048",
                ),
                (
                    fixture!("rsa-3072.pub.pem"),
                    fixture!("rsa-3072.bin"),
                    "rsa-3072",
                ),
            ] {
                let k = key(pem);
                assert_eq!(k.algorithm, alg);
                assert_eq!(k.key_hash(), tlv_keyhash(img), "{alg}");
            }
            let k = key(fixture!("ecdsa-p384.pub.pem"));
            assert_eq!(
                hex::encode(k.key_hash_for(HashAlg::Sha384)),
                tlv_keyhash(fixture!("ecdsa-p384.bin"))
            );
            let k = key(fixture!("ed25519.pub.pem"));
            assert_eq!(
                hex::encode(k.key_hash_for(HashAlg::Sha512)),
                tlv_keyhash(fixture!("ed25519-sha512.bin"))
            );
        }

        #[test]
        fn rejects_unsupported_keys() {
            let e =
                SigningKey::from_pem(std::str::from_utf8(fixture!("rsa-4096.pub.pem")).unwrap())
                    .err()
                    .unwrap();
            assert!(e.contains("RSA-4096"), "{e}");
            assert!(SigningKey::from_pem("hello").is_err());
            // A private key is not a public key.
            assert!(
                SigningKey::from_pem(
                    "-----BEGIN PRIVATE KEY-----\nAA==\n-----END PRIVATE KEY-----"
                )
                .is_err()
            );
        }

        #[tokio::test]
        async fn accepts_each_algorithm() {
            for (pem, img) in [
                (
                    &fixture!("ecdsa-p256.pub.pem")[..],
                    &fixture!("ecdsa-p256.bin")[..],
                ),
                (
                    fixture!("ecdsa-p256.pub.pem"),
                    fixture!("ecdsa-p256-pubkey.bin"),
                ),
                (fixture!("ecdsa-p384.pub.pem"), fixture!("ecdsa-p384.bin")),
                (fixture!("ed25519.pub.pem"), fixture!("ed25519.bin")),
                (fixture!("ed25519.pub.pem"), fixture!("ed25519-sha512.bin")),
                (fixture!("rsa-2048.pub.pem"), fixture!("rsa-2048.bin")),
                (fixture!("rsa-3072.pub.pem"), fixture!("rsa-3072.bin")),
            ] {
                let keys = [key(fixture!("other-p256.pub.pem")), key(pem)];
                let found = check(img, &keys).await.unwrap();
                assert_eq!(found, tlv_keyhash(img));
            }
        }

        #[tokio::test]
        async fn rejects_wrong_key_naming_both_hashes() {
            let k = key(fixture!("ecdsa-p256.pub.pem"));
            let e = check(fixture!("other-p256.bin"), &[k]).await.unwrap_err();
            assert!(e.contains(&tlv_keyhash(fixture!("other-p256.bin"))), "{e}");
            assert!(
                e.contains(&key(fixture!("ecdsa-p256.pub.pem")).key_hash()),
                "{e}"
            );
        }

        #[tokio::test]
        async fn rejects_tampered_payload_and_signature() {
            for (pem, img) in [
                (
                    &fixture!("ecdsa-p256.pub.pem")[..],
                    &fixture!("ecdsa-p256.bin")[..],
                ),
                (fixture!("ed25519.pub.pem"), fixture!("ed25519.bin")),
                (fixture!("rsa-2048.pub.pem"), fixture!("rsa-2048.bin")),
            ] {
                let keys = [key(pem)];
                let mut b = img.to_vec();
                b[0x40] ^= 1;
                let e = check(&b, &keys).await.unwrap_err();
                assert!(e.contains("does not match its contents"), "{e}");
                let mut b = img.to_vec();
                // The signature is the last TLV.
                *b.last_mut().unwrap() ^= 1;
                let e = check(&b, &keys).await.unwrap_err();
                assert!(e.contains("signature does not verify"), "{e}");
            }
        }

        #[tokio::test]
        async fn rejects_unsigned_non_mcuboot_and_pure() {
            let keys = [key(fixture!("ed25519.pub.pem"))];
            let e = check(fixture!("unsigned.bin"), &keys).await.unwrap_err();
            assert!(
                e.contains("not signed") && e.contains(&keys[0].key_hash()),
                "{e}"
            );
            let e = check(b"just a rootfs", &keys).await.unwrap_err();
            assert!(e.contains("not an MCUboot image"), "{e}");
            let img = fixture!("ecdsa-p256.bin");
            let e = check(&img[..img.len() - 8], &keys).await.unwrap_err();
            assert!(e.contains("not an MCUboot image"), "{e}");
            let e = check(fixture!("ed25519-pure.bin"), &keys)
                .await
                .unwrap_err();
            assert!(e.contains("SIG_PURE"), "{e}");
        }

        #[tokio::test]
        async fn rejects_key_of_another_algorithm_with_same_hash_slot() {
            // A P-256 key cannot check an RSA signature even if it were named.
            let k = key(fixture!("ecdsa-p256.pub.pem"));
            let e = k
                .verify(TLV_RSA2048_PSS, HashAlg::Sha256, &[0; 32], &[0; 256])
                .unwrap_err();
            assert!(e.contains("cannot check"), "{e}");
        }
    }
}
