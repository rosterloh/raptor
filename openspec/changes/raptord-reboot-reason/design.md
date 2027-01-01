# Design: raptord reboot reasons

## Decisions

- **Shutdown or service stop: `systemctl is-system-running`.** After SIGTERM it answers
  `stopping` if `shutdown.target` is active or queued, which systemd documents as "The
  manager is shutting down". That covers reboot, poweroff, kexec and soft reboot, also
  without logind. In VMs it took 400 to 465 ms during a shutdown. `raptord` waits up to
  5 seconds, after the last heartbeat is spooled. The rest of the stop is writing small
  files, so it fits into `TimeoutStopSec=10`.
- **A soft reboot keeps the boot id.** The next start in the same boot therefore takes
  the mark of the clean shutdown back.
- **A panic is a record that starts with `Panic#`**, which the kernel writes. pstore
  also has oopses, console logs and, with `printk.always_kmsg_dump`, every shutdown.
- **A record is known by its CRC and length, not its name.** ramoops uses
  `dmesg-ramoops-0` each time, and `systemd-pstore` moves the file and overwrites the
  last one. pstore is looked at before the archive, so a record that is being moved is
  not missed.
- **Records stay remembered when they are gone.** The archive may be on the slot's
  rootfs, and a fallback brings its old records back. Up to 1024 are remembered, as EFI
  can write dozens for one panic. Over that the ones not seen for longest are dropped,
  but none that is there now.
- **Nothing in pstore is deleted.** Clearing it is the job of `systemd-pstore`, and
  `/sys` is read-only in the unit's sandbox.
- **The boot id is the `report_id`.** The state is written before the report with what
  follows from it, and again after. If `raptord` or the power fails in between, the
  report's id in the spool tells whether it was complete. A server gets one report per
  boot even if that fails.
- **The report has the version of the last boot**, as raptor counts a fault against the
  set that was running.
- **`bootstatus` from sysfs.** Opening `/dev/watchdog` would start the watchdog, and the
  sandbox hides it.

## A/B fallback

Read in the documentation of SWUpdate and RAUC:

- SWUpdate: after a fallback the bootloader script sets `ustate` to `3` (FAILED).
  SWUpdate sets the same value after a failed installation and the hawkBit client resets
  it after reporting. The name is a build option, the script belongs to the project, and
  reading it takes `fw_printenv` and access to the device.
- RAUC: no flag. A `boot-status` of `bad` for the other slot also comes from an
  interrupted installation, `mark-bad` and `prevent-late-fallback`, and it persists.
- The version: going back to the last one is a fallback or a wanted rollback. If the new
  image never started `raptord`, it doesn't change.

So there is no rule that holds in general. `raptord` does not guess
`firmware_update_failed`, the page says that a fallback can look like `firmware_update`
or `software_reset`, and has a recipe that sets the reason from the slot. The rule is in
one function, `after_shutdown`.

## Risks

- A fallback without the recipe is reported as `firmware_update` or `software_reset`.
- If systemd takes longer than the timeout to answer, a clean reboot is `unknown`.
- A board that restarts through its watchdog may report each reboot as
  `hardware_watchdog`.
- If the report can't be written, as on a full disk, only a restart of `raptord` tries
  again in this boot.
