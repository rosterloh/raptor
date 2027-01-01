# Proposal: reach everything the TUI lists

## Why

Each list in `raptorctl tui` fetches one page and says nothing about the rest
(#278). Sets and rollouts come back oldest first, so the newest are the ones
missing, and the assign picker's filter only searches the loaded page, by name.

## What Changes

- Sets and rollouts are requested newest first. Targets are sorted by controller
  ID: without a sort, Postgres moves an updated row, so a refresh could drop
  the selected one from the page.
- A list title shows the total when it is larger than what is loaded.
- Selecting the last loaded target loads 200 more. A refresh asks for as many as
  are loaded, in one request.
- The picker's filter runs on the server, over name and version, once typing
  pauses. Until the reply it narrows the loaded sets.

`raptorctl rollout list` keeps its order, since scripts may depend on it. No
server or wire-format change. Rollouts past the newest 50 are counted, not
listed.

## Impact

- `raptor-cli` (`tui/`, `api/rollouts.rs`), the CLI guide and changelog
  fragments.
- Spec: `raptorctl`.
