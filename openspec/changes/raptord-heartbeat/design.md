# Design: raptord heartbeat

## Decisions

- **`CLOCK_BOOTTIME` for `uptime_ms` and `duration_ms`.** It ignores the wall clock and
  goes on in a suspend, like the `/proc/uptime` of the guide's script. raptor takes an
  interval as the unbroken `duration_ms` before `time`; without the suspended time it
  would be too short, and a crash from before the suspend would fall outside it.
- **The interval starts where the last heartbeat ended**, by a small file with the boot
  id and the uptime. In a new boot, or without the file, it starts at boot. The file is
  written after the heartbeat and not synced: after a power cut the boot id differs.
  Killed between the two, `raptord` sends that time again, and raptor counts it once.
- **A heartbeat that can't be written is not retried** before the next is due, which
  then covers both intervals. A full disk is not written to every minute.
- **The collector counts crashes**, as only it sees those over the hourly limit. The
  count since boot is saved together with the journal position, so an entry that is read
  again counts once. A heartbeat has the difference to the last one.
- **`systemctl show --property=NFailedUnits`** rather than a D-Bus crate, as the
  coredump collector runs `journalctl`. 5 seconds at most, while uploads go on. Not at
  shutdown, where systemd is busy and units fail by being stopped.
- **A disk must be a mount point.** For a directory whose filesystem is not mounted,
  `statvfs` would describe the one below.
- **Heartbeats are worth less than crashes.** They are evicted first and displace only
  each other. A server that doesn't take them would otherwise make them push out cores.
  The limit of 720 is 30 days, as far back as raptor counts.

## Risks

- After a hard power-off the time since the last heartbeat is lost.
- A device that sleeps a lot collects crash-free hours while asleep.
- `systemd-coredump` logs a crash seconds after it happened. If a heartbeat falls in
  between, the next one has the crash, and raptor takes neither interval as crash-free.
- `statvfs` on a dead network mount blocks `raptord`.
