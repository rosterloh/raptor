# Spec Delta

## ADDED Requirements

### Requirement: Signing keys on software-module types
A software-module type SHALL hold zero or more public signing keys. `POST /rest/v1/softwaremoduletypes/{id}/keys` with `{"pem": "..."}` SHALL accept an ECDSA P-256, ECDSA P-384, Ed25519, RSA-2048 or RSA-3072 SubjectPublicKeyInfo PEM and return `201` with `id`, `algorithm`, `keyHash` and `pem`; any other key SHALL be `400` and a duplicate `409`. `GET .../keys` SHALL list them, `DELETE .../keys/{keyId}` SHALL remove one, and deleting the type SHALL delete its keys.

#### Scenario: Register a key
- **WHEN** an imgtool `getpub --encoding pem` P-256 key is posted to type `firmware`
- **THEN** the response is `201` with `algorithm` `ecdsa-p256` and `keyHash` equal to the `KEYHASH` TLV of a SHA-256 image signed with it

#### Scenario: Unsupported key
- **WHEN** an RSA-4096 key or a non-PEM body is posted
- **THEN** the response is `400` and no key is stored
