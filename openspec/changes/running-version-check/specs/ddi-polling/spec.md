# Spec Delta

## MODIFIED Requirements

### Requirement: configData link only when attributes are wanted
The poll SHALL offer `configData` only while the target's `requestAttributes` flag is set. The flag SHALL be set on creation, cleared by any `configData` upload, and re-armable by an operator. When `[ddi] version_attribute` is set, a successful action SHALL also set the flag on a target that has reported that attribute, and an upload SHALL leave it set while the target is version-mismatched.

#### Scenario: After upload
- **WHEN** a device PUTs `configData` and polls again
- **THEN** the poll has no `configData` link

#### Scenario: Version re-requested after success
- **WHEN** `version_attribute` is set, a device has reported it, and its action closes with success
- **THEN** its next poll has a `configData` link

#### Scenario: Still mismatched
- **WHEN** `version_attribute` is set and a device uploads a value that differs from its installed set's version
- **THEN** its next poll still has a `configData` link
