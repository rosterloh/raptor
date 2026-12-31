# Proposal: show a target's reboots in the console

## Why

raptor stores why a device rebooted and serves it at
`GET /rest/v1/targets/{cid}/reboots`, but the console never asks (#292, part of
#188). A device in a watchdog loop looks healthy on its page.

## What Changes

- The target page's Crashes tab becomes **Diagnostics**, with a Crashes and a
  Reboots section. Both refresh with the page's polling; the crash table used to
  load once.
- Reboots are paged in the order raptor received them, the latest first, because
  the device's own clock may be wrong after a power loss.
- A reboot report gains `abnormal`, set from the list crash-free hours already
  use, so clients need no copy of it. Abnormal reboots get a badge with that word.

Not included: the same in `raptorctl tui` (#286) and a live event for new reports.

## Impact

- `raptor-api-types`, the Management API mapper, `raptor-ui`, the console and
  diagnostics guides, the Management API reference and changelog fragments.
- Specs: `web-console`, `diagnostics`. No migration or config change.
