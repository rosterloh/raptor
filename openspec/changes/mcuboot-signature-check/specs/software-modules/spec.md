# Spec Delta

## ADDED Requirements

### Requirement: Artifacts verified against the type's signing keys
When a module's type has signing keys, an artifact upload SHALL be accepted only if it is a little-endian MCUboot image whose hash TLV matches its header, body and protected TLVs and whose signature verifies against the registered key its `KEYHASH` or `PUBKEY` TLV names. Otherwise the upload SHALL be `400`, SHALL store nothing, and SHALL name the key hash found and the key hashes accepted.

#### Scenario: Type without keys
- **WHEN** any file is uploaded to a module whose type has no keys
- **THEN** the upload behaves as before

#### Scenario: Signed by a registered key
- **WHEN** an image signed by a key registered on the module's type is uploaded
- **THEN** the response is `201`

#### Scenario: Wrong key
- **WHEN** an image signed by another key is uploaded
- **THEN** the response is `400` naming that image's key hash and the registered ones

#### Scenario: Tampered or unsigned
- **WHEN** a signed image with a changed payload byte, an unsigned image, or a non-MCUboot file is uploaded
- **THEN** the response is `400` and the module has no new artifact

### Requirement: Dry-run signature check
`POST /rest/v1/softwaremoduletypes/{id}/keys/verify` with a multipart `file` SHALL run the same check without storing anything, returning `200` with the matched `keyHash`, or the same `400` as an upload. With no keys on the type it SHALL return `200` with no `keyHash`.

#### Scenario: Wrong key checked
- **WHEN** an image signed by an unregistered key is posted to `keys/verify`
- **THEN** the response is the `400` an upload would give and nothing is stored
