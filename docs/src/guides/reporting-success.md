# Reporting Success After Boot

raptor believes what a device reports. When a controller posts
`execution: closed` with `finished: success`, the action becomes `finished`,
the target becomes `in_sync`, its installed set becomes the one that action
delivered, and a rollout counts the target toward its group's success
threshold. raptor does not check that the new image actually booted. hawkBit
works the same way (eclipse-hawkbit/hawkbit#3185).

So **when** a client sends that report decides what `in_sync` means.

## The rule

Report `closed`/`success` only once the device has booted into the new image
and judged it good. Until then, report progress (`proceeding`) and leave the
action open.

If a client reports success as soon as the image is written, before the
reboot, two things go wrong when an A/B device then falls back to its old
slot:

- The target stays `in_sync` with the new set as installed, while the device
  runs the old image. raptor won't offer the update again, because it thinks
  the device already has it.
- A rollout whose groups advance on success has already counted the target.
  The rollout can move to the next group, or finish, without a single device
  having booted the new software.

An install that fails after the reboot should close with
`closed`/`failure`, so the target shows `error` and the rollout's error
threshold sees it.

## The sequence

```text
device                                              raptor
──────                                              ──────
download, write the inactive slot
feedback: proceeding ("installed, rebooting")  ──▶  action still running
reboot into the new slot
health check passes, mark the slot good
feedback: closed / success                     ──▶  action finished, target in_sync
```

The client has to remember the action id across the reboot, so the report
after the reboot can name it. If the device falls back to the old slot, the
old image finds that stored id and should report `closed`/`failure` for it,
not success.

## RAUC

RAUC leaves the "is this slot good?" decision to the system: after the
reboot, a health check runs `rauc status mark-good` (or `mark-bad`). Report
success from the same place, after `mark-good`, and only if the booted slot
is the one the update was written to:

```sh
#!/bin/sh
# post-boot health check, run once after an update
set -e
booted=$(rauc status --output-format=json | jq -r .booted)
if [ "$booted" = "$(cat /data/update/target-slot)" ] && health-check; then
    rauc status mark-good
    report-feedback "$(cat /data/update/action-id)" closed success
else
    rauc status mark-bad
    report-feedback "$(cat /data/update/action-id)" closed failure
fi
```

`report-feedback` stands in for whatever posts the DDI feedback in your
client, and the `/data/update` files are ones your installer writes before
the reboot.

**rauc-hawkbit-updater** reports `closed`/`success` as soon as RAUC finishes
the install, before it reboots (`post_update_reboot`), and has no option to
wait for the next boot (rauc/rauc-hawkbit-updater#161). Devices that use it
as it stands hit exactly the fallback problem above, and are what
[checking the running version](#checking-the-running-version) is for.

## Zephyr and MCUboot

Zephyr's hawkbit client already reports after the reboot. It stores the
action id in `settings` before rebooting into the new image. On the next
boot, the probe refuses to run until the running image is confirmed
(`boot_write_img_confirmed()`, done by the client at init with
`CONFIG_HAWKBIT_CONFIRM_IMG_ON_INIT`, or by your application), and then
reports `closed`/`success` for the stored action id.

Two things to watch:

- With `CONFIG_HAWKBIT_CONFIRM_IMG_ON_INIT`, the image is confirmed as soon
  as the client starts, before any check of your own. To decide yourself,
  turn it off and call `boot_write_img_confirmed()` once your application
  has proved itself.
- If the new image resets before it is confirmed, MCUboot swaps the old one
  back. The stored action id survives in `settings`, so the old image
  reports success for an update it isn't running.

## SWUpdate

SWUpdate's suricatta reports the outcome after the reboot, from the
`ustate` your post-boot health check sets. See
[Using raptor with SWUpdate](./swupdate.md#cause-2-only-ustate2-closes-the-action).

## Checking the running version

When a client can't wait for the boot, or to catch a fallback that a client
reports wrongly anyway, raptor can compare the version a device says it runs
with the set it recorded as installed. Name the
[`configData`](../reference/ddi-api.md#configdata) attribute that carries it:

```toml
[ddi]
version_attribute = "sw_version"
```

The device has to fill that attribute from the image it actually booted, not
from a static file. With rauc-hawkbit-updater, generate the `[device]`
section at boot, before the updater starts:

```ini
# /etc/systemd/system/rauc-hawkbit-updater.service.d/version.conf
[Service]
ExecStartPre=/bin/sh -c 'sed -i "s/^sw_version *=.*/sw_version = $(. /etc/os-release; echo $VERSION_ID)/" /etc/rauc-hawkbit-updater/config.conf'
```

The value is compared with the installed distribution set's `version`, as an
exact string with surrounding whitespace ignored. So version your sets the way
the image reports itself.

With the check on:

- **Mismatch.** If the reported value differs from the installed set's
  version, the target carries `versionMismatch` in the
  [Management API](../reference/management-api.md#version-mismatch), shows
  `≠ reports <version>` in the console and `raptorctl`, and raptor logs a
  warning. `updateStatus` stays `in_sync`: the action did report success.
- **Asking again.** DDI clients only send attributes when the poll offers the
  `configData` link. After a successful update, raptor offers it again to
  every device that has reported the attribute before, and keeps offering it
  while the value still mismatches. A report sent before the reboot is
  therefore followed by one from the image that booted. A device that stays
  on its old slot re-sends its attributes on every poll until it's fixed.
- **Rollouts.** A finished target that mismatches counts toward neither its
  group's success nor its error threshold, so the group waits for the device
  to report the new version instead of advancing on an install nobody has seen
  boot. A device that fell back holds the group until an operator acts, for
  example by reassigning the set or stopping the rollout.
- **No attribute.** A device that never reports the attribute is never
  flagged, never re-asked, and counts in rollouts exactly as before. Leaving
  `version_attribute` unset turns the whole check off.
