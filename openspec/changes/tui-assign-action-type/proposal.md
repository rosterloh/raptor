# Proposal: choose the action type when assigning in the TUI

## Why

Assigning from `raptorctl tui` always creates a `forced` action and nothing on
screen says so (#285). A soft or download-only update needs
`raptorctl target assign --force`.

## What Changes

- The assign picker's title names the target and the action type. `Tab` cycles
  `forced`, `soft` and `downloadonly`; every opening starts at `forced`.
- `Enter` still assigns at once. A long controller ID is shortened in the
  title, never the type. The filter moves to the picker's bottom border.
- `timeforced` and maintenance windows stay out: they need date input.

No server or wire-format change.

## Impact

- `raptor-cli` (`tui/`), the CLI guide and a changelog fragment.
- Spec: `raptorctl`.
