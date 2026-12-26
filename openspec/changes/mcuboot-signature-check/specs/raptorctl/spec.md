# Spec Delta

## ADDED Requirements

### Requirement: Type signing keys
`raptorctl module type key add <type> <pem-file>`, `key list <type>` and `key rm <type> <key>` SHALL manage a software-module type's signing keys, `<type>` being the type key and `<key>` a key id or a unique prefix of its key hash.

#### Scenario: Add and list
- **WHEN** `module type key add firmware root-ec-p256.pub.pem` runs
- **THEN** `module type key list firmware` shows its id, algorithm and key hash

### Requirement: Publish checks the signature first
When the module type has signing keys, `raptorctl publish` SHALL check the file with `keys/verify` before creating the module, so a rejected file creates nothing. A server without that endpoint SHALL produce a warning and the publish continues.

#### Scenario: Wrong key
- **WHEN** `publish --module-type firmware` gets an image signed by an unregistered key
- **THEN** it exits non-zero with the server's message and no module is created
