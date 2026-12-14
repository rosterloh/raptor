# Tasks

## 1. Server

- [x] 1.1 `domain::mcuboot`: header and TLV parser with unit tests (KEYHASH, PUBKEY, unsigned, non-MCUboot, truncated)
- [x] 1.2 `[artifacts] inspect_mcuboot` (default false) gates it; artifact upload records `mcuboot.version` / `mcuboot.keyhash`, upserting; quota-full and errors logged and skipped
- [x] 1.3 Integration tests with imgtool-signed fixtures: off by default, KEYHASH, full public key, non-MCUboot, truncated, overwrite, full quota

## 2. Clients

- [x] 2.1 `raptorctl module get`; signing key on `ds get`
- [x] 2.2 Console: signing key on module and distribution-set detail

## 3. Docs and changelog

- [x] 3.1 Modules & artifacts guide, Zephyr guide, CLI and console guides, Management API and configuration reference, `packaging/config.toml`; `CHANGELOG.md`
