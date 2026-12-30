# Spec Delta

## ADDED Requirements

### Requirement: Crashes from systemd-coredump
`raptord` SHALL turn each crash that `systemd-coredump` logs into a crash report with the boot id, time, program, signal, the build-ids in the entry, and the software version. The version SHALL be the content of `software_version_file`, or else `VERSION_ID` of `/etc/os-release`. `[coredump] enabled = false` SHALL turn this off.

#### Scenario: Two crashes in one program
- **WHEN** a program crashes in two different places
- **THEN** raptor has two reports, in two crash groups

### Requirement: Position in the journal
`raptord` SHALL continue after the last entry it dealt with, after a restart and after a reboot, also if the clock went back. Without a saved position it SHALL start with the current boot. A crash from the previous boot SHALL have the software version of that boot; one from any other earlier boot SHALL have none.

#### Scenario: Crash while stopped
- **WHEN** a program crashes while `raptord` is stopped, and `raptord` starts
- **THEN** the crash is reported once

#### Scenario: Update after a crash
- **WHEN** a program crashes while `raptord` is stopped, and the device reboots into a new release
- **THEN** the report has the version of the old release

### Requirement: Entries that are too large
No single journal entry SHALL stop crashes from being forwarded or reports from being uploaded, also across restarts. An entry that takes too much memory to read SHALL be skipped and logged, and not read again after a restart.

#### Scenario: Oversized entry
- **WHEN** a local user logs an entry of 200 MB as a crash, and a program crashes after it
- **THEN** `raptord` stays within its memory limit, and the crash is reported

### Requirement: Crash frames
The report SHALL have the frames of every thread in the entry's backtrace, with the crashed thread marked. A backtrace that is missing or can't be read SHALL NOT stop the core from being sent. With neither, the crash SHALL still be reported.

#### Scenario: Several threads
- **WHEN** a thread other than the main thread crashes
- **THEN** that thread is marked as crashed

#### Scenario: systemd without libdw
- **WHEN** the entry has no backtrace
- **THEN** the report has the core and no stacktrace

### Requirement: Cores
The core SHALL be attached, unless it is over `spool.max_core_bytes`, is no longer there, or `[coredump] attach_core = false`; the rest of the report is then sent without it. Only an ELF core SHALL be attached, whatever the journal entry names as its file.

#### Scenario: Cores turned off
- **WHEN** a program crashes with `attach_core = false`
- **THEN** the core is not read, and the report has the frames only

#### Scenario: Forged entry
- **WHEN** a local user logs an entry that names `/etc/shadow` as its core
- **THEN** nothing of that file is spooled or sent

### Requirement: Crash limit
At most `[coredump] max_per_hour` crashes SHALL be forwarded in any hour, 5 by default, counted across restarts and reboots; `0` SHALL turn the limit off. Further ones SHALL be dropped and logged, but not one line each. A dropped crash SHALL NOT be sent after a restart or reboot, except one dropped in the last minute before `raptord` was killed or lost power. The position SHALL NOT be written to flash for each dropped crash.

#### Scenario: Crash loop
- **WHEN** a program crashes 12 times in a few minutes and `raptord` is restarted in between
- **THEN** 5 reports are sent

#### Scenario: Restart long after a crash loop
- **WHEN** a program crashes 12 times within a minute, and `raptord` is restarted two hours later
- **THEN** none of the 7 dropped crashes is sent
