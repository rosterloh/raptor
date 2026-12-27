# Spec Delta

## ADDED Requirements

### Requirement: Blobs in use by an upload are kept
Blob collection SHALL NOT delete a blob that a running crash or artifact upload has stored or matched but not yet recorded. When such an upload ends in any way, including an error, a cancelled request or a panic, a blob that nothing references SHALL be deleted.

#### Scenario: Dropped upload and its retry
- **WHEN** a device drops a crash upload while its retry with the same core is running
- **THEN** the retry's report is stored and its core can be downloaded
