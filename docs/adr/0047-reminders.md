# ADR 0047: Reminders

Status: proposed (2026-12-05), revised after a product review the same day;
built (2026-12-05), tested with unit tests and `just e2e`, not yet on a device.
Amends ADR 0017 (standalone mode: the tools, the alarm, when an update
restarts the satellite). Touches ADR 0038 (whose reminder a request sees),
ADR 0042 (the guard the reminder tools share) and ADR 0044 (the calendar read
a reminder's time may follow).

## Context

- **What the owner asked for.** In standalone mode, reminders: "Remind me at
  six to call the plumber", "Wake me at seven on weekdays". They should be
  durable, work with the calendars, and reach someone who is there.
- **Timers are the closest thing today** (ADR 0017): at most 10, each at most
  24 hours, a duration and a name. They are saved in `timers.toml` and survive
  a restart; one overdue by more than 5 minutes after a restart is dropped. A
  switch of mode deletes them. A timer that comes due ends a running request
  (`timer_finished`), and its alarm rings for 5 minutes (`RING_TIMEOUT`),
  without checking mute. Nobody stopping it leaves no trace. The timer's name
  is never spoken.
- **Calendars don't remind.** `add_event` adds events with no reminder, so
  they ring nowhere (ADR 0044). The satellite stores no event, not even for a
  while: each read asks the servers. Reminder lists (VTODO) are left out.
- **The calendar writes already share the notes guard** (ADR 0042), with one
  difference: the calendar's own read doesn't make them refuse
  (`RunNotes::refuses_calendar`). The `time` tool's result does, although
  pinnad writes it.
- **Pinna senses no presence.** None of the Echos it runs on has a motion
  sensor. Amazon offers ultrasound motion detection on the Echo Dot (5th gen),
  which Pinna doesn't have. A person is known only when they talk to the
  satellite: recognition runs on a request's audio (ADR 0038), and is a
  convenience, not a lock.
- **Held messages** (ADR 0026) wait until the satellite is idle, but stay in
  RAM: at most 5, gone after 12 hours or a restart.
- **The ring's notification** is an effect on the satellite itself. Today only
  Home Assistant's *Notification* switch turns it on. The Action button acts
  on what the ring shows: it dismisses an alarm, and clears a notification
  that shows.
- **The clock.** pinnad trusts a wall-clock time only once systemd-timesyncd
  has synced (`clock::synced`). The time zone is a setting; without it, the
  brain's context and the calendar read times in UTC. `jiff` and the tzdb are
  in the image.
- **Speech comes over the network:** from OpenAI's API or a server like it,
  or from ElevenLabs. The audio is MP3 at 64 kbit/s, about 8 kB a second.
  Nothing on the satellite speaks text by itself.
- **Updates restart the satellite** the next time it is Idle with no timer set
  and nothing playing (ADR 0017). Automatic installs run in a window, 03:00
  to 05:00 unless the owner changes it (ADR 0022), close to an early alarm.
- **Home Assistant** has everything the device can do (goals: "Be a good Home
  Assistant voice satellite"). In Home Assistant mode, Home Assistant runs the
  conversation, timers included.
- **Space:** `/var` is the `userdata` partition: 1264 MiB on the Echo Dot
  (2nd gen) (ADR 0019), a UBIFS volume on the Echo Dot (5th gen) whose size
  isn't recorded here.

## Decision

### What a reminder is

- **A time, and optionally the person's words.** With words, it is a
  reminder: when it comes due, the satellite plays the alarm sound once and
  speaks the words. Without words, it is an alarm: it rings as a timer's
  alarm does. "Wake me at seven" sets an alarm.
- **It can repeat:** every day, on weekdays (Monday to Friday), on weekends,
  or on chosen days of the week. No other rules.
- **A reminder is kept as a local date and time, and its repeat.** It is
  turned into a moment in the satellite's time zone each time it is
  scheduled. So "seven" stays seven after a change of daylight saving time
  and after the owner changes the time zone. A time that a change skips rings
  the length of the gap later (02:30 rings at 03:30); a time that occurs
  twice rings the first time. This is RFC 5545's rule and jiff's
  `compatible`.

### Setting one: `set_reminder`

- **Arguments:**
  - `at`: a local date and time, `2026-12-05T18:00`. For a repeating
    reminder, its first time.
  - `repeat`: `none` (the default), `daily`, `weekdays`, `weekends`, or a
    list of days.
  - `text`: the words to speak, 1 to 200 characters. Left out, it is an
    alarm.
  - `for`: `me` (the default) or `everyone`, as for notes (ADR 0042).
- **The words are recorded before the tool answers,** with the voice the
  satellite speaks with (about a second), and kept with the reminder. A
  reminder then speaks at seven in the morning even if the network or the
  voice service is down. If the words can't be recorded, the reminder isn't
  set: "The voice service couldn't record the words. Try again." No reminder
  exists without its recording. An alarm has nothing to record.
- **Refused, with the reason:**
  - without the satellite's time zone: "Set the satellite's time zone under
    System first." Without it, the brain's clock is UTC: "at six" would ring
    at six UTC, and every reminder would move once the zone is set. A zone of
    UTC that the owner chose counts as set;
  - a one-off time that has passed, a date that doesn't exist
    (`2026-02-30`), or a time more than 366 days ahead;
  - a `repeat` with an empty list of days;
  - empty words, or more than 200 characters;
  - a full satellite (below).
- **The result reads back** the reminder's id, whose it is, the day, the
  time, the repeat and the words: "Reminder r3 for Anna, Saturday 5 December
  at 18:00: call the plumber." The tool's description tells the brain to say
  the day, the time and the words in its reply, so a misheard reminder is
  heard at once.
- **The brain works out the time** from the context's local time: "in twenty
  minutes", "tomorrow at six", "an hour before the dentist".
- **To correct one,** the brain cancels it and sets a new one in the same
  round: "No, at seven."

### Listing and cancelling

- **`list_reminders`** lists the reminders the request sees, with their ids,
  in the order they come due. With none: "No reminders."
- **`cancel_reminder`** removes one by id. For a repeating reminder it removes
  all of its times; skipping one time is not in this record. An id the
  request doesn't see is refused as unknown. Cancelling one that rings stops
  it.

### Only the person's words, and a time from the calendar

- **The words rule holds** (ADR 0042): every word of `text` is a word of the
  request's text. A reminder never speaks words that only a tool returned.
- **The order rule follows the calendar writes' rule** (ADR 0044), with the
  results pinnad writes itself added: `set_reminder` and `cancel_reminder`
  refuse once the brain has seen another tool's result, except those of
  `calendar_events` and `time`, and of the note and reminder tools, whose
  results hold only people's words. So "remind me an hour
  before the dentist" works: the brain reads the calendar, then sets the
  reminder at a time it found, with the person's words.
- **The risk this takes:** an invitation from a stranger can sit in a calendar
  and so decide when a reminder rings, if the person asks for one "before my
  next appointment". Its words stay the person's, the read-back says the
  time, and the dashboard shows it.
- **A reminder doesn't follow the event.** If the dentist moves, the reminder
  stays at the time it was set for.

### Whose reminder

- **As notes** (ADR 0042): a request that runs as a person sets reminders for
  that person or for everyone; Everyone else and a typed question set them
  for everyone. A request lists and cancels only the reminders it sees: its
  person's and everyone's.
- **A reminder isn't private.** It rings for the room, whoever's it is, and a
  missed one is spoken to whoever presses Action (below). The dashboard says
  so.

### When it comes due

- **It plays at once, unless something else is going on:**
  - Idle, or with only music playing: it plays on the voice lane, and the
    music ducks.
  - While a request runs: it plays when the reply that is playing ends, and
    that reply opens no follow-up window. Unlike a timer, it doesn't end the
    request: whoever is talking is there to hear it next. A chain of
    follow-ups can't hold it back for longer than one reply.
  - While an alarm rings, a message, an announcement or `speak` plays, the
    calibration runs, or a person enrolls: it waits until that ends.
  - Two reminders due together play one after the other. Alarms due together
    ring as one, and stopping it stops all of them.
  - A timer that finishes while a reminder or an alarm rings takes over. The
    reminder isn't counted as rung; it rings again from its first round once
    the timer's alarm is stopped.
- **With the microphones muted, it rings anyway.** Muting means "don't
  listen", not "don't remind me", and an alarm clock has to ring at night.
  The Action button stops it; the wake word can't hear.
- **A reminder plays three times**, 20 seconds apart: the alarm sound once,
  then its words. **An alarm** rings for 5 minutes, as a timer's does.
- **Stopping it counts as heard:** the wake word (which starts no request, as
  for a timer's alarm), the Action button, Stop on the dashboard,
  `cancel_request` (from this satellite or another member of the group), or
  a switch of mode. A one-off reminder is then removed; a repeating one waits
  for its next time.
- **A missing recording** (a damaged file) plays the alarm sound alone, and
  the reminder counts as missed, so its words show on the dashboard.

### Missed reminders: waiting for someone

- **A reminder nobody stopped is missed.** It is kept, and the ring shows its
  notification effect, on the satellite itself, with or without Home
  Assistant. No new ring effect: `design/ring.ts` and `anim.rs` don't change.
- **It is spoken when someone is there:**
  - when a request that ran as its person ends, for a person's reminder;
  - when anyone's request ends, for a reminder for everyone;
  - at a press of the Action button, every missed reminder. The press acts on
    what the ring shows (ADR 0048): a missed reminder being spoken stops, as
    an announcement does, and the missed reminders come before Home
    Assistant's notification, which a second press clears. Like the
    notification, they don't take the press while the microphones are off.
    Only a press that finds none of these runs the Press gesture's action.
- **Spoken, it is done.** It plays once, the same sound and words, with no
  repeats.
- **A missed reminder is kept for 24 hours** after its time, then removed,
  with a log line. A repeating reminder keeps only its latest missed time.
- **A missed alarm is never spoken:** a missed wake-up is no use later. The
  dashboard lists it as missed for 24 hours, and the ring shows nothing.
- **While muted,** the ring shows Muted as it does today, and missed
  reminders wait.

### Durable

- **Saved in `reminders.toml`** beside `notes.toml` under `/var/lib/pinna/`,
  mode 0600, written durably as `notes.toml` is. Written only when a reminder
  changes: set, cancelled, rung, missed, spoken. The recordings are kept in
  `/var/lib/pinna/reminders/`. A reminder keeps its recording when the voice
  changes later; editing it on the dashboard records it again.
- **It rings only on a trusted clock.** Until systemd-timesyncd has synced,
  nothing rings. Once it has, for what came due before:
  - a reminder due less than 5 minutes ago rings now, as a timer does; one
    due longer ago is missed (above);
  - an alarm due less than an hour ago rings now: a late wake-up after a power
    cut is better than none. An older one is missed, listed on the dashboard;
  - one due more than 24 hours ago is removed, or, if it repeats, moved on
    without being missed: it would be removed as missed at once;
  - a repeating one then waits for its next time.
- **A clock correction or a change of time zone** takes effect at once:
  pinnad checks the due times against the wall clock, not against a timer
  started earlier. A one-off that a change of zone puts in the past is
  handled as one due before the clock synced.
- **An update waits.** The restart after an install waits while a reminder or
  an alarm rings, waits, or comes due in the next 10 minutes (amends ADR 0017).
- **Reminders survive** a restart, an update and a switch of mode.
- **In Home Assistant mode they don't ring.** They are standalone mode's, as
  device timers are: in Home Assistant mode, Home Assistant runs the
  conversation and the timers, and it has everything the device does. They
  are kept, and the dashboard lists them as waiting for standalone mode.
  Switching back handles what came due meanwhile as if the clock had just
  synced. The switch to Home Assistant mode, on the dashboard or by voice,
  says how many reminders won't ring.
- **Removing a person removes their reminders.** A factory reset removes all
  of them, with the rest of `/var/lib/pinna` (ADR 0010).
- **A repeating reminder's first time may have passed** when it is set:
  "every weekday at seven", said at eight, starts tomorrow. The read-back
  names the next time.
- **Each reminder has a short id** (`r1`, `r2`, ..., never reused) for the
  brain and the dashboard.

### Limits

- At most 30 reminders and alarms on a satellite, missed ones included.
- Words: 1 to 200 characters. A recording: at most 200 kB, so all of them
  take at most 6 MB.
- At most 366 days ahead.

### Switches

- `set_reminder`, `list_reminders` and `cancel_reminder` are device tools of
  the brain only, in the Timers topic, which the dashboard calls "Timers and
  reminders". Each has an owner's switch, on by default. The guard is why
  they start on, as for notes (ADR 0042).
- **`/mcp` doesn't offer them**, and an agent brain doesn't get them: an MCP
  client has no spoken text to check, as for notes.

### On the dashboard

- **A Reminders page under Assistant** lists every reminder and alarm: whose,
  its next time, its repeat, its words, and whether it waits, was missed, or
  waits for standalone mode. The owner can add, edit and remove them; edits
  carry a revision, as notes' do. Words the owner types skip the words rule:
  the owner wrote them. A save that can't record the words fails with the
  same sentence as the tool.
- **The Overview** shows the next reminder and how many were missed. Stop
  stops a ringing one, as it stops an alarm today.
- **The page says** that reminders ring for the room whoever's they are, that
  missed ones wait for someone to talk to the satellite or press Action, that
  the time zone must be set, and that reminders ring only in standalone mode.
- **RPCs in `AssistantService`:** `GetReminders`, `SetReminder` and
  `DeleteReminder`. `Status` gains the count of missed reminders.
- **No Home Assistant entity:** reminders don't ring in Home Assistant mode,
  so Home Assistant still has everything the device does there.

### Log, timeline and metrics

- Tool calls are logged and counted as every tool call is (ADR 0017). The log
  says when a reminder rings, is stopped, is missed, is spoken late or is
  removed, by its id, never its words.
- Refusals are counted by reason (`pinna_reminders_refused_total{reason}`:
  `order`, `words`, `too_long`, `no_time_zone`, `bad_time`, `full`,
  `not_recorded`, `unknown_reminder`, and `no_list` when the request's person
  was removed while it ran).
- `pinna_reminders_total{outcome}` counts each time that comes due as
  `heard`, `missed`, `spoken_late` or `expired`, so the 24 hours and the
  three rounds can be checked against real use.

### The satellite group

- **A reminder belongs to the satellite it was set on, and rings there.**
  `set_reminder` takes no `satellite`, and ADR 0026's list of tools that act
  on another member doesn't change.
- **Planned, not decided:** reminders as an entry kind on ADR 0043's merge,
  so that one survives its satellite being unplugged, and a missed person's
  reminder is spoken on whichever member hears the person next. That needs a
  rule for which member rings, and its own record. The identity it needs can
  be added when pinnad starts, as ADR 0043 did for notes.

## Consequences

- An Echo becomes an alarm clock and a reminder in standalone mode, without
  Home Assistant and without the network at the time it rings.
- A reminder nobody hears isn't lost: it waits up to a day for someone to
  talk to the satellite or press Action.
- **A false wake while a reminder plays marks it heard:** from a TV, a radio,
  or the reminder's own words if the echo canceller (ADR 0033) lets them
  through. It has to fall in the minute the reminder plays. The outcome
  metric shows how often reminders are heard.
- Setting a reminder takes about a second longer than a timer, for the
  recording.
- pinnad keeps one more file, and a little audio, of things people asked for;
  the owner sees all of it.
- **New:** `reminders.toml` and its store, the three tools, the scheduler on
  the wall clock, the missed state in the voice state machine and the Action
  button, the recordings, the update restart rule, three RPCs, the Reminders
  page, two metrics, and the website.
- **Tests:**
  - unit tests for the store (limits, ids, revisions, removing a person),
    repeats, invalid dates, daylight saving gaps and overlaps, a change of
    zone, the clock wait at boot, and the missed rules;
  - the guard: words, the order rule, a calendar read or `time` before
    `set_reminder`, weather before it;
  - the voice state machine: ringing, stopping by wake word, Action and
    dashboard, muted, after a reply with no follow-up window, the missed
    delivery after a person's request and at an Action press, Home Assistant
    mode;
  - the update restart waiting for a reminder;
  - `just e2e` for a spoken "remind me" that sets a reminder and reads it
    back;
  - `just web-check` for the dashboard.
- **Website:** the standalone page (the tools), a Reminders page (setting,
  missed reminders, the time zone, standalone mode only, what is kept on the
  satellite).

## Open after building

- **Whether three rounds and 24 hours are right.** The outcome metric shows
  how often reminders are missed and spoken late.
- **Whether speaking a missed reminder after a request annoys** more than it
  helps, with real people on the owner's satellites.
- **The size of `userdata` on the Echo Dot (5th gen)**, measured on the unit,
  against the 6 MB of recordings.

## Alternatives not taken

- **Reminders in the calendar**, as events with an alarm (VALARM) or entries
  in a reminder list (VTODO). The satellite would have to poll the servers and
  store what is coming up, which ADR 0044 rules out, and a reminder would
  depend on a server answering at the time. Google's calendars need OAuth.
- **Ringing for calendar events' own alerts.** The same polling and storing,
  and the words would be event titles that strangers can write. Its own
  record, if wanted.
- **Speaking the words only at the time.** A network or voice service that is
  down at seven in the morning would leave an alarm sound and no words.
- **Presence from the microphones** (any voice nearby). A TV or a radio counts
  as a person, and it would listen for a new purpose.
- **Presence from Home Assistant.** Home Assistant is optional. It may come
  later as an extra that holds a reminder back, never one it needs.
- **Ringing in Home Assistant mode.** Home Assistant would need entities for
  them to keep the goal that it has everything the device does, and it
  already runs the timers in that mode.
- **Dropping a missed reminder, as a timer's alarm is dropped.** Nobody at
  home when it rings is exactly when a reminder matters later.
- **Ending a request when a reminder comes due, as a timer does.** The person
  talking would lose their request, and is there to hear the reminder next.
- **The wake word silences without marking heard.** Whoever said it to stop
  the reminder would hear it again after their next request. A false wake in
  the minute it plays is rarer than that.
- **Every missed time of a repeating reminder.** Seven missed "take the
  pills" are no better than one.
- **Repeat rules of any kind (RRULE).** More for the brain to get wrong and
  the dashboard to show. The fixed set covers alarm clocks and the usual
  reminders.
- **Snooze.** "Remind me in ten minutes", said after stopping it, is a second
  request that works with this record.
- **Reminders for another person** ("remind Ben ..."). It needs a rule for
  who may write to whose list. Later, with "when Ben is next heard".
- **Reminders across the group now.** It needs a rule for which member rings,
  and a new entry kind on the merge (above).
- **An identity for the group now.** Nothing would use it; ADR 0043 shows it
  can be added to saved entries when pinnad starts.
- **Refusing to ring while muted, as messages wait.** An alarm clock that
  stays silent because the microphones were muted for the night fails at its
  one job.
- **Keeping a reminder without its recording** when the voice service fails
  at set time. It would fail exactly when the network is down at its time.
