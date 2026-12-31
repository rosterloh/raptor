- `raptord` sends an hourly heartbeat with uptime, crashes, and CPU, memory, disk,
  temperature and failed-unit metrics, so crash-free hours are measured. On by
  default; `[heartbeat] interval_secs = 0` turns it off (#272)
