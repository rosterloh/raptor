# Spec Delta

## ADDED Requirements

### Requirement: Controlling rollouts from the terminal UI
While rollouts are focused, `raptorctl tui` SHALL offer, in the footer and by key, only the actions the selected rollout's state allows: approve and deny in `waiting_for_approval`, start in `ready`, pause and stop in `running`, resume and stop in `paused`. Pause and resume SHALL act at once. A refusal by the server SHALL be shown.

#### Scenario: Pause a running rollout
- **WHEN** a running rollout is selected and the operator presses `p`
- **THEN** it is paused without a prompt

#### Scenario: Action the state does not allow
- **WHEN** a finished rollout is selected and the operator presses `x`
- **THEN** nothing happens

#### Scenario: State changed meanwhile
- **WHEN** the operator pauses a rollout that has just been stopped elsewhere
- **THEN** the server's error is shown and the rollouts are fetched again

### Requirement: One request per rollout action in the terminal UI
`raptorctl tui` SHALL show a rollout action in the footer as soon as it is sent, and SHALL ignore repeats of it on the same rollout until it fails or a rollouts list requested after its success arrives. A key pressed with Ctrl or Alt SHALL NOT trigger a rollout action. A rollouts list older than the one shown SHALL be ignored.

#### Scenario: Key held down
- **WHEN** the operator holds `p` on a running rollout
- **THEN** one request is sent, and `p` works again if that request fails or times out

#### Scenario: Chord
- **WHEN** the operator presses `Ctrl+P` on a running rollout
- **THEN** nothing is sent

#### Scenario: Late list
- **WHEN** a rollouts list requested before an action arrives after the one fetched following it
- **THEN** the older list is ignored

### Requirement: Prompts for rollout actions in the terminal UI
In `raptorctl tui`, start, stop and deny SHALL act only after a `y` to a prompt naming the rollout, and approve and deny SHALL first take an optional remark. An action SHALL go to the rollout selected when its key was pressed.

#### Scenario: Deny with a remark
- **WHEN** the operator presses `d` on a rollout awaiting approval, types a remark, presses `Enter` and then `y`
- **THEN** the rollout is denied with that remark, and `n` or `Esc` instead sends nothing

#### Scenario: Selection moves while a prompt is open
- **WHEN** a refresh puts another rollout under the cursor while the stop prompt for rollout 3 is open
- **THEN** `y` stops rollout 3
