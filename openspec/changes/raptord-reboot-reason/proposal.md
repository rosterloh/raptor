# Proposal: raptord reports why the device rebooted

## Why

Reboots are only reported by a shell script that knows two reasons, needs the network
and can't tell a clean reboot from a power cut (#271, part of #265).

## What Changes

- Once per boot `raptord` spools one report. Sources, first match wins: a panic record
  in pstore, a reason file, the watchdog's `bootstatus`, a clean shutdown with or
  without a new version, otherwise `unknown`.
- `raptord reboot-reason <name>` writes the reason file.
- `[reboot] enabled` and `reason_file`. On by default.

Out of scope: uploading the panic's kernel log, and recognising an A/B fallback without
help from the integration.

## Impact

- `raptord` only. No new dependency. The unit starts after `systemd-pstore.service`.
  The server and the wire formats are unchanged.
- Devices that also run the guide's script report each reboot twice.
- Spec: `raptord`, after `raptord-heartbeat`.
