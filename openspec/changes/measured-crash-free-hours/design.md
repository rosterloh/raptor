# Design: measured crash-free hours

## Decisions

- **Crashes are counted from crash reports.** Reports can be refused by the hourly
  limit and heartbeats evicted from a spool, so neither is complete, and adding
  them would count most crashes twice. A heartbeat's `crashes` only makes its own
  interval not crash-free.
- **Back to the estimate after 3 missed intervals**, counted from when the last
  heartbeat arrived. An interval is the longest one sent, and at least an hour,
  because a shutdown sends one early. It is at most 4 hours, so the estimate is
  back within 12: a first heartbeat, or one after an outage, can cover a day and
  says nothing about when the next is due. 4 hours still lets an agent that sends
  up to every 4 hours miss a few. One that sends less often gets some polls
  counted in between; the total stays right, the split leans to "estimated". The
  silent hours are not estimated afterwards.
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
- **Otherwise by arrival.** A failure whose `time` is in no interval that counted,
  such as 1970 or a saved time before NTP sync, belongs to the first interval to
  end after its report arrived, on raptor's clock, if the report arrived in it
  or up to 5 minutes before. The 5 minutes close the gaps between intervals:
  `time` may be in whole seconds, and an agent starts late. When the report
  arrives that interval is still running, so the next heartbeat applies this.
- **A failure can move.** A late crash with a good time looks the same until its
  own heartbeat arrives. That heartbeat then takes it over, and the interval it
  arrived in is crash-free again unless something else spoils it. So the result
  does not depend on the order of arrival, and a failure never spoils both.
  `boot_id` can't replace this: a boot has many intervals.
- **`since` follows the counted time.** A heartbeat that adds time from before it
  moves it back to the start of that time.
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

- A stale time that happens to be in an earlier interval spoils that one.
- Whether a failure can move is decided from the reports still stored. If one
  that also spoiled the interval is already deleted, the interval counts as
  crash-free again.
- A clock that jumps back makes intervals overlap, and that time is lost.
- Clock skew shifts intervals, so the seam with the estimate can lose or misplace
  up to the skew. The total stays at or below the time that went by.
- A heartbeat whose time was all estimated can't spoil the estimate with its
  `crashes`; the crash report does.
