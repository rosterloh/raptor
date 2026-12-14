# Spec Delta

## ADDED Requirements

### Requirement: MCUboot image metadata
When `[artifacts] inspect_mcuboot` is true and an uploaded artifact is a little-endian MCUboot image, the server SHALL set the module's metadata `mcuboot.version` to the header version as `major.minor.revision+build` and, for a signed image, `mcuboot.keyhash` to the lowercase hex of the signing-key hash. Both entries SHALL have `targetVisible` false and SHALL replace existing entries with those keys; an unsigned image SHALL remove `mcuboot.keyhash`.

#### Scenario: KEYHASH TLV
- **WHEN** an image signed by imgtool with `--version 1.2.3+4` is uploaded to a module
- **THEN** the module has `mcuboot.version` `1.2.3+4` and `mcuboot.keyhash` equal to the image's `KEYHASH` TLV in hex

#### Scenario: Full public key
- **WHEN** the image carries a `PUBKEY` TLV instead of `KEYHASH`
- **THEN** `mcuboot.keyhash` is the hex of the image hash algorithm (the `SHA256`, `SHA384` or `SHA512` TLV's) over the key, and with none of those TLVs no `mcuboot.keyhash` is recorded

#### Scenario: Off by default
- **WHEN** `[artifacts] inspect_mcuboot` is unset and a signed MCUboot image is uploaded
- **THEN** the upload reads nothing back from the stored blob and no `mcuboot.*` metadata is added

### Requirement: MCUboot inspection never fails an upload
An artifact that is not an MCUboot image, or is truncated, SHALL record nothing. A full metadata quota or a storage read error SHALL skip recording and SHALL NOT fail the upload.

#### Scenario: Not an MCUboot image
- **WHEN** a rootfs image or a truncated MCUboot image is uploaded
- **THEN** the upload returns `201` and no `mcuboot.*` metadata is added

#### Scenario: Quota full
- **WHEN** the module already holds `max_metadata_entries_per_software_module` entries
- **THEN** the upload returns `201` and no `mcuboot.*` metadata is added
