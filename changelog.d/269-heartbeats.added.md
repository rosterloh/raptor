- Devices can send heartbeats with their uptime and metrics to
  `/{tenant}/diag/v1/{controllerId}/heartbeats`, listed on
  `/rest/v1/targets/{id}/heartbeats`; the limits are
  `[diagnostics] max_heartbeats_per_hour` and `heartbeat_retention_days` (#269)
