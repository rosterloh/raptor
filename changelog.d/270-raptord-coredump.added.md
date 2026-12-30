- `raptord` forwards crashes from `systemd-coredump`, also those that happened
  while it was not running, with the core and the frames of every thread. At most
  5 an hour; `[coredump] attach_core = false` keeps cores on the device (#270)
