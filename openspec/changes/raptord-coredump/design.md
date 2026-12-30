# Design: raptord and systemd-coredump

## What systemd does

Read in systemd's source at the tags from v234 to v263, and seen in VMs with 257 and
262:

- **`COREDUMP_TID` came with v261**; v260 does not have it. Before that the crashed
  thread is the first one in the backtrace, because the kernel writes it to the core
  first. That also holds with 80 threads.
- **The backtrace is only in `MESSAGE`**: at most 64 threads of 64 frames, as
  `#0  0x… symbol (module + 0xoffset)`. Before v244 there is no offset.
- **`COREDUMP_PACKAGE_JSON` has a build-id only for modules with a `.note.package`
  note.** Distributions add that to packages; a program built without it is not
  listed.
- **Yocto**: up to `wrynose` (v259) `coredump` and `elfutils` are both off, unless
  `DISTRO_FEATURES` has `minidebuginfo` (`kirkstone` ignores that). From `blacksail`
  (v261), the release we ship in, `coredump` is on, but `elfutils` still needs
  `minidebuginfo`. Such an image logs `Process … dumped core.` with no backtrace and
  no package JSON. Read in the recipes; no image was built.

## Decisions

- **A thread of its own** that runs `journalctl --follow` and blocks. Compressing a
  core takes seconds, and must not hold up the uploader or SIGTERM. SIGTERM ends the
  process in the middle of a core; the entry is read again after the start.
- **Position, limit and version in one small file** next to the spool. It is synced,
  as a power cut could otherwise lift the limit.
- **Earlier boots are read on their own**, then the current one from its beginning.
  `journalctl` looks up a cursor by the wall clock if the journal it came from is
  gone, as it is after every reboot with a volatile journal. If the clock has gone
  back, one `--after-cursor` skips the new boot's crashes; a VM confirmed it.
- **At the first start, the current boot counts.** Older crashes may come from
  another release, and would use up the limit.
- **A crash of the previous boot has the version of that boot.** Otherwise the crash
  that made someone update would count against the new release.
- **Crashes over the limit are dropped**, not queued: a crash loop would fill any
  queue with the same crash. A crash is counted before its core is read, so an entry
  that gets `raptord` killed is tried 5 times an hour, not without end.
- **An entry is not trusted.** Any local user can log one, with any file as its
  core, and `coredumpctl` opens that as root. `raptord` sends nothing but an ELF
  core, and gives up after 5 minutes. Checking `_SYSTEMD_UNIT` instead would lose
  crashes: it was missing in 2 of the first 16 real entries, as journald looks it up
  after the sender may have exited.
- **`coredumpctl dump` reads the core**, as it knows the compression and
  `Storage=journal`. systemd stores cores as `root:root` `0640` and the journal is
  owned by root, so a root without capabilities can read both.
- **A crash with neither core nor backtrace is still sent**, with an empty
  `threads`: it counts, and is grouped by program and signal.

## Risks

- A power cut between writing a report and saving the position sends that crash
  twice, as two reports.
- A user who can log to the journal can use up the hourly limit. They could do that
  by crashing a program, too.
- A forged entry can name another user's core. It goes to raptor, not to the user.
- The offsets of the same crash differ between two builds, so each release has its
  own groups. That is so for all stacktraces.
