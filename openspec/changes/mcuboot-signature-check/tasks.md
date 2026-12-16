# Tasks

## 1. Server

- [x] 1.1 Migration and entity `sm_type_key` (named unique index on tenant, type, key hash; cascade on type delete)
- [x] 1.2 `domain::mcuboot`: key parsing (P-256, P-384, Ed25519, RSA-2048/3072), key hash, streaming image hash and signature check, unit tests
- [x] 1.3 Keys endpoints and DTOs with round-trip tests; `keys/verify` dry run
- [x] 1.4 Upload verifies the spool before commit when the type has keys
- [x] 1.5 Integration tests with imgtool-signed fixtures: each algorithm valid, wrong key, tampered, unsigned, non-MCUboot, no keys, dry run

## 2. CLI

- [x] 2.1 `raptorctl module type key add|list|rm`
- [x] 2.2 `publish` checks with `keys/verify` before creating the module

## 3. Docs and changelog

- [x] 3.1 Modules & artifacts guide, Zephyr guide, CLI guide, Management API reference; `CHANGELOG.md`
