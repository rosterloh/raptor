# Proposal: reject MCUboot artifacts not signed by a registered key

## Why

raptor accepts any artifact (#197). An MCUboot image signed with the wrong
key, such as MCUboot's public dev key when sysbuild has no
`SB_CONFIG_BOOT_SIGNATURE_KEY_FILE`, uploads, publishes and rolls out; each
device then refuses it at swap. #198 records which key signed an image; this
change enforces a per-type key list at upload, with public keys only.

## What Changes

- New `sm_type_key` table: public keys (PEM) registered on a software-module
  type. Zero keys means no check, which is today's behaviour; no config key.
- `GET/POST /rest/v1/softwaremoduletypes/{id}/keys`,
  `DELETE .../keys/{keyId}` (raptor extension). POST accepts ECDSA P-256,
  P-384, Ed25519 and RSA-2048/3072 SubjectPublicKeyInfo PEM.
- Artifact upload to a module whose type has keys verifies the spooled file
  before it is committed to storage: MCUboot header and TLVs (parser from
  #198), image hash over header + body + protected TLVs against the hash TLV,
  then the signature TLV against the key `KEYHASH` (or a `PUBKEY` TLV's hash)
  picks. Anything else is `400`, naming the key hash found and the hashes
  accepted.
- `POST /rest/v1/softwaremoduletypes/{id}/keys/verify` runs the same check on
  a file without storing it. `raptorctl publish` calls it before creating the
  module when the type has keys.
- `raptorctl module type key add|list|rm`.

## Out of scope

Signing and key generation (stay in the firmware build), SWUpdate `.swu`,
pure Ed25519 (`SIG_PURE`) images, re-checking artifacts uploaded before a key
was added, and a console view of keys.

## Impact

- `migration`, `raptor` (entity, `domain::mcuboot`, storage spool hook, mgmt
  handlers), `raptor-api-types`, `raptor-cli`, docs, `CHANGELOG.md`.
- New direct dependencies `p256`, `p384`, `ed25519-dalek`, `rsa`, all already
  in `Cargo.lock` through `jsonwebtoken`.
- Specs: `software-modules`, `entity-types`, `raptorctl`.
