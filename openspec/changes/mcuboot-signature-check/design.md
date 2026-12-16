# Design: MCUboot signature check

## What imgtool signs (imgtool 2.5.1)

- Image hash: the hash TLV (`SHA256` 0x10, `SHA384` 0x11, `SHA512` 0x12) over
  `hdr_size + img_size` bytes plus the protected TLV area.
- ECDSA P-256 / P-384 (`ECDSA_SIG` 0x22): DER signature over the payload with
  SHA-256 / SHA-384, which is the image hash, so it verifies as a prehash.
  Old imgtool `--pad-sig` appends zero bytes; the DER length bounds it.
- RSA (`RSA2048_PSS` 0x20, `RSA3072_PSS` 0x23): PSS, MGF1-SHA256, salt 32,
  over the payload with SHA-256: again a prehash of the image hash.
- Ed25519 (0x24): signs the image hash bytes as its message.
- `KEYHASH` is the image hash algorithm over imgtool's public-key bytes:
  SubjectPublicKeyInfo DER for ECDSA and Ed25519, PKCS#1 DER for RSA.

## Decisions

- **Verify the spool, not the stored blob.** A storage hook runs the check on
  the spooled file before commit, so a rejected blob never reaches fs or S3,
  and there is no blob GC race with a concurrent upload of the same bytes.
- **RustCrypto, not ring.** The image is hashed as a stream; ring has no
  prehash API. The crates are already built for `jsonwebtoken`.
- **Key hash per image.** Stored `keyHash` is SHA-256 of the public bytes;
  matching recomputes it with the image's hash algorithm.
- **Fail closed.** With keys on the type, a non-MCUboot file, an unsigned
  image, a hash mismatch, an unknown key, a bad signature or `SIG_PURE` is
  rejected.
- **Dry-run endpoint for publish**, so the one verifier stays on the server;
  an older server's 404 makes publish warn and continue.
