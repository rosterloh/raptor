# Software Modules & Artifacts

A **software module** is a named, versioned unit of updatable content. An
**artifact** is a file belonging to a module (the actual firmware image, package,
etc.).

## Module types

raptor seeds four software-module types: `os`, `firmware`, `runtime`, and
`application`, and you can add your own under `/rest/v1/softwaremoduletypes`
(see the [Management API reference](../reference/management-api.md#types)).
You reference a type by key when creating a module.

```bash
curl -u admin:pw -X POST localhost:8088/rest/v1/softwaremodules \
  -H 'Content-Type: application/json' \
  -d '[{"name":"rootfs","version":"1.0","type":"os","vendor":"ACME"}]'
```

The combination of name + version + type is unique; a duplicate returns `409
Conflict`.

## Uploading artifacts

Artifacts are uploaded as `multipart/form-data`. raptor streams the upload to
disk while computing the SHA-1, MD5, and SHA-256 hashes in one pass:

```bash
curl -u admin:pw -X POST localhost:8088/rest/v1/softwaremodules/1/artifacts \
  -F 'file=@rootfs.img'
```

The response includes the computed hashes and the byte size. Maximum upload size
is governed by `max_artifact_size`, and the number of artifacts one module may
hold by `[quota] max_artifacts_per_software_module` (default 50) — exceeding it
is a `429`. See the
[Configuration Reference](../reference/configuration.md#quota--per-entity-growth-caps).

## MCUboot images: signing key and version

With [`[artifacts] inspect_mcuboot = true`](../reference/configuration.md#artifacts--artifact-inspection),
when an uploaded artifact is a signed MCUboot image (the `zephyr.signed.bin`
that `west build` or `imgtool sign` produces), raptor reads its header and TLV
area and records two entries in the module's
[metadata](../reference/management-api.md#software-modules--artifacts):

| Key | Value |
|---|---|
| `mcuboot.keyhash` | lowercase hex of the `KEYHASH` TLV: the signing public key hashed with the image's hash algorithm (SHA-256 by default; SHA-384 or SHA-512 for an image signed with `--sha 384` or `--sha 512`) |
| `mcuboot.version` | the header's image version, `major.minor.revision+build` |

An image signed with `imgtool sign --public-key-format full` carries the whole
public key instead; raptor hashes it with the image's hash algorithm, which
gives the value `KEYHASH` would have held. An image with a `PUBKEY` but no
SHA-256, SHA-384 or SHA-512 hash TLV records no `mcuboot.keyhash`. An unsigned
image records only `mcuboot.version`.

`raptorctl module get` and `ds get` and the console's module and
distribution-set pages show the key hash, so you can see which key signed a
release without downloading it and running `imgtool verify`. These entries are
informational only: to refuse images signed by any other key, register the key
on the module type ([below](#rejecting-images-not-signed-by-a-registered-key)).
To get the hash of a
key to compare with, hash its raw public key with the image's algorithm
(`sha384sum` or `sha512sum` for `--sha 384` or `--sha 512` images;
`imgtool getpubhash` is always SHA-256):

```bash
imgtool getpub -k root-ed25519.pem -e raw -o key.pub && sha256sum key.pub
```

- Off by default: without the key, uploads read nothing back and record no
  `mcuboot.*` entries.
- Anything else — a rootfs, a `.swu`, a truncated or big-endian image — records
  nothing, and the upload succeeds as before.
- Each MCUboot upload overwrites both entries, including values set by hand, so
  a module holding several images shows the last one uploaded. An unsigned
  image removes `mcuboot.keyhash`.
- Deleting the artifact leaves the entries; delete them through the metadata
  API if they no longer apply.
- The entries count towards `[quota] max_metadata_entries_per_software_module`.
  When the module is full, raptor logs a warning and skips them; the upload
  still succeeds.
- `targetVisible` is `false`, so devices don't see them.

## Rejecting images not signed by a registered key

Register public keys on a software-module type, and every artifact uploaded to
a module of that type must be an MCUboot image signed by one of them. A type
with no keys accepts anything, as before, so nothing changes until you add a
key. Only public keys go to raptor; signing stays in the firmware build.

```console
$ imgtool getpub -k root-ec-p256.pem -e pem > root-ec-p256.pub.pem
$ raptorctl module type key add firmware root-ec-p256.pub.pem
added ecdsa-p256 key 89a46b07…2fca80 to module type firmware (key 1)
$ raptorctl module type key list firmware
$ raptorctl module type key rm firmware 89a4     # by id or key-hash prefix
```

Accepted keys are ECDSA P-256 and P-384, Ed25519, and RSA-2048 and RSA-3072, as
SubjectPublicKeyInfo PEM (`BEGIN PUBLIC KEY`). The key hash shown is SHA-256,
the `KEYHASH` of an image hashed with SHA-256 (`imgtool getpubhash -e raw | xxd -p`).

On upload, raptor reads the header and TLVs, recomputes the image hash over the
header, body and protected TLVs, and checks it against the image's hash TLV.
It then verifies the signature with the registered key that the `KEYHASH` TLV
names (or the `PUBKEY` TLV, hashed). The upload is refused with `400`, and
nothing is stored, when the artifact:

- is signed by a key that is not registered. The message names the image's
  key hash and the registered ones, hashed with the image's algorithm
- is unsigned, tampered with or truncated, or has a signature that does not
  verify
- is not an MCUboot image at all: a type with keys takes nothing else, so keep
  rootfs images and `.swu` files on another type
- is a pure Ed25519 image (`imgtool sign --pure`, `SIG_PURE` TLV), which raptor
  does not support yet

`raptorctl publish` runs the same check before it creates the module, through
`POST /rest/v1/softwaremoduletypes/{id}/keys/verify`, so a refused image leaves
nothing behind. Artifacts uploaded before a key was registered are not
re-checked. This check needs no `[artifacts] inspect_mcuboot`.

## Content-addressed storage

Blobs are stored **once per SHA-256**, laid out git-object-style:

```
<artifact_dir>/<sha256[0..2]>/<sha256>
```

With `[storage] backend = "s3"` the same `<sha256[0..2]>/<sha256>` key is used
in the bucket (under an optional prefix); see the
[`[storage]` reference](../reference/configuration.md#storage--artifact-backend).

Uploading identical content twice stores the bytes once and adds a second
reference; the blob is removed from storage only when the last artifact row
referencing it is deleted. This dedup is transparent — each module still sees its
own artifact row with its own filename.

## Listing, downloading, deleting

```bash
# list a module's artifacts
curl -u admin:pw localhost:8088/rest/v1/softwaremodules/1/artifacts

# download (operator side)
curl -u admin:pw -O localhost:8088/rest/v1/softwaremodules/1/artifacts/1/download

# delete
curl -u admin:pw -X DELETE localhost:8088/rest/v1/softwaremodules/1/artifacts/1
```

Deleting a **module** (`DELETE /rest/v1/softwaremodules/{id}`) removes its
metadata, artifact rows, and any blobs that lose their last reference. A module
that belongs to a distribution set is refused with `409 Conflict` and nothing is
deleted — remove it from the set first, and note that a distribution set already
referenced by actions cannot be deleted either. Re-publishing content under a
version number that has already been rolled out therefore means bumping the
version rather than deleting and recreating.

## Device-side download

Devices fetch artifacts through the DDI API, not the Management API:

```
GET /{tenant}/controller/v1/{cid}/softwaremodules/{moduleId}/artifacts/{filename}
```

This endpoint supports **HTTP Range** requests (RFC 7233), so an interrupted
download resumes rather than restarting — important for large firmware images
over flaky links. A companion `{filename}.MD5SUM` endpoint returns the
md5sum-file format some clients verify against.
