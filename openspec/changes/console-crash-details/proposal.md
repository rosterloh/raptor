# Proposal: show a crash's details in the console

## Why

The API returns a crash's signal, uptime, device time, boot ID, build IDs and
sizes, and the console drops them (#293, part of #188). Reading a stacktrace or
a log means downloading a file.

## What Changes

- The crash table, on the target page and the crash group page, gains the signal
  and the uptime at the crash, and each report opens to the rest.
- For admins an open report shows the crashed thread as `module+offset` frames
  and the log as text. Both are fetched only then.
- A stacktrace over 1 MiB (the server's own limit for reading frames), or
  without documented frames, is offered as a download only. The size checked is
  the stacktrace's, never that of a core sent with it.
- Core dumps stay download-only, and frames are not symbolicated.

No server or wire-format change.

## Impact

- `raptor-ui`, the console and diagnostics guides and a changelog fragment.
- Spec: `web-console`.
