# Tasks

## 1. Agent

- [x] 1.1 Crate, config and identity files
- [x] 1.2 Spool: atomic writes, limits, eviction
- [x] 1.3 Uploader: backoff, `Retry-After`, drops
- [x] 1.4 `raptord status`
- [x] 1.5 `sd_notify`, SIGTERM and the systemd unit

## 2. Tests

- [x] 2.1 Integration tests against an in-process raptor: offline then online, a lost response, `429` with and without `Retry-After`, wrong credentials, a stuck report
- [x] 2.2 Full spool, and a kill between write and rename
- [x] 2.3 The binary: `READY=1`, and SIGTERM during an upload
- [x] 2.4 Clock jump, a long time offline, refused and oversized cores, slow cores, damaged entries, a long log
- [x] 2.5 `systemd-analyze verify`; binary size and idle memory

## 3. Docs and changelog

- [x] 3.1 `docs/src/reference/raptord.md`, architecture page, `changelog.d/`
