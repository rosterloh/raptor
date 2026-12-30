# Design: measured crash-free hours

## Decisions

- **Crashes are counted from crash reports.** Reports can be refused by the hourly
  limit and heartbeats evicted from a spool, so neither is complete, and adding
  them would count most crashes twice. A heartbeat's `crashes` only makes its own
  interval not crash-free.
- **Back to the estimate after 3 missed intervals**, counted from when the last
  heartbeat arrived. An interval is the longest one sent, and at least an hour,
  because a shutdown sends one early. The silent hours are not estimated
  afterwards.
- **One timeline: raptor's clock.** The estimate only exists there. An interval
  ends at its `time`, or on arrival if that is still to come. `target_uptime.counted`
  holds the spans already counted, from contacts and heartbeats alike, and a
  heartbeat adds only what is not in them. That covers the switch in both
  directions, repeats, overlaps and late arrivals with one rule, whatever a
  device claims. The estimate can't overlap: it starts at the last contact, and a
  heartbeat is one.
- **Time once estimated stays estimated**, even if a heartbeat for it arrives
  later. Taking it back would need a row per target and hour for every device
  that never sends a heartbeat.
- **Spans, not the heartbeats, decide.** They outlive retention, so a repeat whose
  first report is gone is stored again but adds nothing. They reach back 30 days,
  as long as raptord keeps a report; at most 64 are kept, closing the smallest
  gap. That can lose time, never double it.
- **A clock that is not set** puts an interval in 1970. raptor can't tell what it
  overlaps, so a heartbeat over 30 days old is stored, counts for nothing, and
  does not end the estimate.
- **One lock.** Recording a heartbeat takes the target's `target_uptime` row first
  and does everything in that transaction, so it is stored and counted or
  neither. Crash and reboot reports now take the lock too, as a burst of
  heartbeats could make them run out of compare-and-swap tries. Polls keep the
  compare-and-swap and their 250 ms.
- **Failures by the device's clock.** Report and heartbeat times come from the same
  clock, so a late crash finds its interval however wrong the clock is. Start
  inclusive, end exclusive: a failure where two intervals meet spoils one.
- **Which set**: as for a crash, then the sets the target ran before, since a
  heartbeat may arrive after an update.
- **`report_id` is required.** An agent resends routinely, and there are no
  existing clients to keep working.
- **Upgrade**: everything up to the last contact is taken as counted, because the
  earlier estimate did not record its spans.
- **Limits**: 24 hours per interval, 32 metrics, names of 64 characters, finite
  values. 200 heartbeats an hour lets a week offline catch up at once and 30 days
  in four hours.

## Risks

- A clock that jumps back makes intervals overlap, and that time is lost.
- Clock skew shifts intervals, so the seam with the estimate can lose or misplace
  up to the skew. The total stays at or below the time that went by.
- A heartbeat whose time was all estimated can't spoil the estimate with its
  `crashes`; the crash report does.
