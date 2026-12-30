# Proposal: control rollouts from the TUI

## Why

The only thing `raptorctl tui` can do to a rollout is delete it (#280). An
operator watching one go wrong has to leave the TUI to pause it, and the nearest
key cancels every in-flight action at once.

## What Changes

- With rollouts focused: `a` approve, `d` deny, `s` start, `p` pause, `u` resume
  and `x` stop, each only in the states where the console offers it. The footer
  shows the ones the selected rollout allows.
- Start, stop and deny confirm first and name the rollout. Approve and deny take
  an optional remark. Pause and resume act at once.
- `waiting_for_approval` gets its own glyph, `?`.

No server or wire-format change. Hiding the actions from read-only users (#290)
and showing a rollout's groups (#291) are separate.

## Impact

- `raptor-cli` (`tui/`), the CLI guide, `DESIGN.md` and a changelog fragment.
- Spec: `raptorctl`.
