# Spec Delta

## ADDED Requirements

### Requirement: Running version check
When `[ddi] version_attribute` is set, a target SHALL be version-mismatched when it has an installed set, it has reported that attribute, and the value differs from the installed set's `version` (exact, surrounding whitespace ignored). With the key unset, no target SHALL be mismatched.

#### Scenario: Attribute not reported
- **WHEN** a target never reports the configured attribute
- **THEN** it is not mismatched

#### Scenario: Check off
- **WHEN** `version_attribute` is unset
- **THEN** no target is mismatched, whatever it reports

### Requirement: Version mismatch shown
Target list and get responses SHALL include `versionMismatch` with `reported` and `expected` for a mismatched target and omit it otherwise. `updateStatus` SHALL NOT change because of a mismatch. The web console and `raptorctl` SHALL show the mismatch.

#### Scenario: Device fell back
- **WHEN** a target's installed set has version `2.0` and it reports `1.0` in the configured attribute
- **THEN** its JSON has `"versionMismatch": {"reported": "1.0", "expected": "2.0"}` and `updateStatus` is unchanged
