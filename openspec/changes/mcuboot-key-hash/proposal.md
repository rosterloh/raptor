# Proposal: record which key signed an MCUboot artifact

## Why

When a key rotates, or a dev-key image slips through, nothing on the server
says which key signed which release; the operator has to download the artifact
and run `imgtool verify` (#198). Enforcement against a key registry is #197;
this change only records and shows the key.

## What Changes

- Opt-in `[artifacts] inspect_mcuboot` (default false); unset, nothing below
  happens. With it, on artifact upload raptor reads the MCUboot header and TLV areas of the
  stored blob (two ranged reads) and upserts module metadata
  `mcuboot.version` (`major.minor.revision+build`) and, for a signed image,
  `mcuboot.keyhash` (hex of the `KEYHASH` TLV, or the image hash algorithm over
  a `PUBKEY` TLV). `targetVisible` is false.
- A non-MCUboot, truncated or big-endian artifact records nothing. A read
  error, a DB error or a full metadata quota is logged and skipped; the upload
  never fails because of this.
- A later MCUboot upload on the module overwrites both entries (an unsigned
  one removes `mcuboot.keyhash`); deleting the artifact leaves them.
- New `raptorctl module get`; `ds get` and the console module and
  distribution-set pages show the key hash. No key names until #197 adds a
  registry.

## Impact

- `raptor` (`domain::mcuboot`, artifact upload), `raptor-cli`, `raptor-ui`,
  `config`, docs, example config, `CHANGELOG.md`. No schema or wire-format
  change; existing configs keep working.
- Specs: `software-modules`, `raptorctl`.
