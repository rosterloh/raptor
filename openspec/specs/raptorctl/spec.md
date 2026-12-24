# raptorctl Specification

## Purpose

`raptorctl`, a separate command-line and terminal UI client that drives a
running raptor over the public Management API.

## Requirements

### Requirement: Pure API client
`raptorctl` SHALL use only the public Management API and need no server-side changes.

#### Scenario: Remote server
- **WHEN** an operator points `raptorctl` at any reachable raptor
- **THEN** every command works over HTTP

### Requirement: Credentials
`raptorctl login` SHALL verify credentials against the server, then save them to `~/.config/raptor/cli.toml` with mode `0600`. `logout` SHALL delete that file. `RAPTOR_URL`, `RAPTOR_USER` and `RAPTOR_PASS` SHALL override it, and flags SHALL override both. When `RAPTOR_TOKEN` is set, requests SHALL send it as a bearer token instead of Basic credentials.

#### Scenario: CI use
- **WHEN** `RAPTOR_URL`, `RAPTOR_USER` and `RAPTOR_PASS` are set
- **THEN** commands run without a saved config

#### Scenario: OIDC token in CI
- **WHEN** `RAPTOR_URL` and `RAPTOR_TOKEN` are set
- **THEN** commands authenticate with `Authorization: Bearer <token>`

### Requirement: Machine-readable output
Every command SHALL accept `--json` to print the server's raw response instead of a table.

#### Scenario: Pipe to jq
- **WHEN** an operator runs `raptorctl target list --json`
- **THEN** stdout is the paged JSON envelope

### Requirement: Safe destructive commands
Destructive commands (`ds invalidate`, `rollout stop`, `rollout delete`) SHALL ask for confirmation when stdin is a TTY unless `-y` is given. `ds invalidate` SHALL leave actions and rollouts alone unless asked otherwise. `ds delete` and `module delete` SHALL NOT prompt: the server refuses them while an action or a distribution set references the entity.

#### Scenario: Scripted stop
- **WHEN** `rollout stop` runs with stdin not a TTY
- **THEN** it proceeds without prompting

#### Scenario: Delete a rollout on a TTY
- **WHEN** an operator runs `raptorctl rollout delete 3` without `-y`
- **THEN** it names the rollout and asks before deleting it

#### Scenario: Delete a set an action references
- **WHEN** `raptorctl ds delete 7` runs and an action references set 7
- **THEN** the server's `409` is reported and nothing is deleted

### Requirement: Publish is atomic from the user's view
`publish` SHALL validate types and the file before writing anything, and delete the module it created if a later step fails.

#### Scenario: Upload fails
- **WHEN** the artifact upload in `publish` fails
- **THEN** the module created for it is deleted

### Requirement: Terminal UI
`raptorctl tui` SHALL show the fleet, the selected target's status and actions, and running rollouts, refresh on an interval (default 5 s, `0` off), honour `NO_COLOR`, and mark data stale after a failed refresh. `Tab` SHALL move focus between the targets and rollouts panels, the focused panel carrying the accent border; target keys SHALL act only while targets are focused.

#### Scenario: Server unreachable
- **WHEN** a refresh fails or times out
- **THEN** the header shows `⚠ stale` until a fetch succeeds

#### Scenario: Target keys while rollouts are focused
- **WHEN** rollouts are focused and the operator presses `a`
- **THEN** no assign picker opens

### Requirement: Deleting from the terminal UI
In `raptorctl tui`, `Del` SHALL delete the highlighted distribution set in the assign picker, or the selected rollout while rollouts are focused, each only after a `y` to a prompt naming it.

#### Scenario: Delete a rollout from the TUI
- **WHEN** rollouts are focused and the operator presses `Del` on rollout 3
- **THEN** a prompt names rollout 3, `y` deletes it, and `n` or `Esc` sends nothing

### Requirement: User commands
`raptorctl user list|create|set|delete` SHALL manage users through `/rest/v1/users`. `create` and `set --password` SHALL prompt for the password on a TTY and read it from stdin otherwise, never from a flag. `delete` SHALL confirm on a TTY unless `-y` is given.

#### Scenario: Create a read-only user
- **WHEN** an admin runs `raptorctl user create bob --role read_only` and types a password
- **THEN** `bob` is created with role `read_only`
