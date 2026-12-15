# Spec Delta

## ADDED Requirements

### Requirement: Signing key shown
`raptorctl module get <id>` SHALL show the module, its artifacts, and its `mcuboot.keyhash` and `mcuboot.version` metadata or `-`. `raptorctl ds get` SHALL show a `signing key` line for each module that has `mcuboot.keyhash`.

#### Scenario: Module with a signed image
- **WHEN** a module's metadata has `mcuboot.keyhash`
- **THEN** `module get` prints it on its `signing key` line
