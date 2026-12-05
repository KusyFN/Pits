# ADR 0046: A satellite turned on at the room is a baby monitor that another member plays

Status: proposed (2026-12-04). Builds on ADR 0026 (the satellite group),
ADR 0041 (mutual TLS between members) and ADR 0048 (what the Action
button's gestures do). Amends ADR 0004 (a third speaker lane,
and a microphone tap before the gain), ADR 0017 (a tool that plays another
room), ADR 0022 (restarts wait while the baby monitor runs), ADR 0026 (two
calls in `PeerService`, one of them a stream; the intercom note), ADR 0029
(members without a password) and ADR 0032 (a microphone gain per board).
Shares the live lane and the tap with ADR 0037 (calls between satellites,
proposed, not built), which this record now owns.

## Context

- **What the owner asked for.** A babyphone in standalone mode: a satellite
  in the baby's room, heard on another satellite in the house.
- **The first goal is fixed.** Audio leaves the device only after the wake
  word, or when someone starts a request on purpose: with the Action button,
  from the dashboard or from Home Assistant. The ring shows whenever the
  device is listening. A baby monitor sends a room's audio for hours, so it
  has to fit that goal, not change it.
- **ADR 0017: no tool opens the microphone.** An agent can't make the device
  listen without a wake word. ADR 0026 left the intercom out for the same
  reason.
- **ADR 0037 (proposed 2026-11-27, not built)** designs calls between
  members: someone at each end opens their own microphone, the audio is
  16 kHz PCM over UDP with keys derived from the group key, and a third
  speaker lane plays it. It leaves out Drop In, and its limits (30 s without
  speech, 10 minutes a call) don't fit a monitor that runs all night.
- **The group's calls run over mutual TLS** on their own port (ADR 0041).
  Each member pins the others' keys. Every call and answer is an HMAC-signed
  envelope (ADR 0026), but the tag covers no position in a stream and there
  is no replay protection: the LAN is trusted. connectrpc 0.9.1 serves
  server streams. The peer client speaks HTTP/1.1, opens one connection per
  call, and reads exactly one answer.
- **The microphones run for the life of pinnad.** `capture_loop` gets 20 ms
  frames (320 samples, 16 kHz, mono) from `dot_wake` (ADR 0033), skips them
  while muted, keeps a copy before the gain, and applies the AGC (ADR 0004).
  The recording tap (ADR 0030) takes one consumer and ends it when it falls
  2 s behind.
- **The speaker mixes two lanes at 48 kHz.** The voice lane is a queue
  (chimes, the alarm, replies, announcements, messages). The media lane
  holds one source, ends a live stream after 2 s without data, and takes
  only 44.1 or 48 kHz. Anything that plays lowers the wake word's bar to one
  supporting score.
- **The Action button acts on what the ring shows.** A press while Idle
  starts a request at once. A hold of 2 s sends `long_press` to Home
  Assistant and does nothing else. Speech-to-text gets the audio only after
  the end of speech (`pinna-assist`, `listen`).
- **`pinna-vad`'s energy detector is tuned for the end of speech.** Its
  floor rises on loud frames (3 dB a second, 2026-12-04), so it absorbs a
  sound that lasts, which is right for the end of a request and wrong for a
  cry.
- **Updates restart a satellite** the next time it is Idle with no timer set
  and nothing playing (ADR 0022).
- **The Echo Dot (2nd gen) sometimes takes minutes to join Wi-Fi** after a
  start (15, 52 and 318 s seen on the owner's), and the Echo Dot (5th gen) stalls
  on some 2.4 GHz access points.
- **A product review** (2026-12-04) of the first draft found:
  - a power cut would bring the room back armed with nobody there;
  - the hold of Action ran a request in the nursery for 2 s;
  - several ways to stop the monitor were silent;
  - an alarm that repeats every 30 s trains a parent to ignore it;
  - a noise floor that adapts can swallow a long cry;
  - Home Assistant users got no link status;
  - a brightness of 0 hid the ring.

  This version answers each.

## Decision

### Who takes part

- **Two roles.** *The baby's satellite* is turned on at the room and sends.
  *The listener* is another member that plays it.
- **Both need standalone mode and the satellite group.** A member in Home
  Assistant mode takes neither role: it receives but doesn't send
  (ADR 0026), and a press of Action there runs Home Assistant's pipeline.
- **A listener plays one room at a time.** A baby's satellite takes at most
  3 listeners.

### Turning it on, at the room

- **Holding Action for 2 s runs the hold's action, *Baby monitor*** (ADR
  0048), which turns the baby monitor on and off. It is the hold's action
  until the owner chooses another, on a satellite in standalone mode that
  is in a group. Elsewhere the hold does nothing until the owner chooses,
  as ADR 0048 has it. Like every gesture, it runs only for a press that
  found nothing on the ring to act on: no alarm, reply, announcement,
  notification, confirmation, calibration or enrollment. A press that did
  anything else keeps its job, and its hold does nothing new.
- **Turning it on needs standalone mode, a group and the microphones on.**
  Otherwise the hold refuses: the ring flashes red, and the log says why.
  Home Assistant offers *Baby monitor* for the hold in either mode. The
  dashboard offers it, as it does Prompt, in standalone mode or while it is
  the current choice.
- **A hold while the baby monitor is on turns it off**, whatever the hold's
  action, in either mode, and with the microphones on or off. So it can
  always be turned off where it was turned on.
- **A hold starts no request.** While *Baby monitor* is the hold's action,
  or the monitor is on, a press that would start a request starts it when
  Action is released, as any hold action makes it do (ADR 0048). A hold of
  2 s starts none: no chime, no Listening ring, nothing for speech-to-text.
  Instead it plays the tone for on or off: two rising notes, or two
  falling. Home Assistant still gets `press` and `long_press`.
- **Nothing else turns it on.** Not the dashboard, not Home Assistant, not
  a tool, not `/mcp`, not a member's call. This is what keeps the first
  goal: someone at the room starts it on purpose, with the Action button.
- **On lasts until it is turned off, or until pinnad stops.** The state
  lives in memory only. A restart, a power cut or a crash turns it off, and
  the listeners raise the alarm (below). A room never comes back sending
  after a start that nobody there made.
- **Turning it off** works from anywhere: holding Action again, **Turn off**
  on its dashboard or on another member's (a signed call, below), or Home
  Assistant's *Turn off baby monitor* button. Turning off ends every
  listener's stream with `turned off`. Leaving the group or standalone mode
  doesn't turn it off, and a hold still does.
- **Mute doesn't turn it off.** While muted no frames reach the tap, and the
  heartbeat says so. Unmuting resumes.

### What leaves the room

- **Two modes, chosen by the listener.**
  - *On noise*, the default: audio while the room is loud, with 1 s from
    before the noise and 5 s after it.
  - *Always*: audio for as long as the listener is connected.
- **Between bursts, a heartbeat once a second.** It carries `muted` and
  `capture_ok` (frames arrived in the last second). It carries no level and
  no audio. A silent room and a dead microphone therefore look different.
- **The tap takes frames before the AGC**, at a fixed gain that each board
  description sets (amends ADR 0032; the value is measured per board). The
  AGC would lift a quiet room's hiss and move with the noise. The wake
  word's stream is unchanged. The tap is its own, beside ADR 0030's: it
  feeds several queues and keeps a 1 s pre-roll, which mute clears.
- **Noise is decided on the baby's satellite**, by a detector of its own:
  - the noise floor is the quietest 100 ms of the last 10 s, and never below
    an absolute minimum. A steady sound, such as a white-noise machine,
    becomes the floor within 10 s. A cry is broken by breaths, so between
    them the floor stays at the room's level, however long the cry lasts. A
    sound without a quiet 100 ms for 10 s becomes the floor too;
  - a 100 ms block counts as loud when it is louder than the floor by the
    margin *Sensitivity* sets (Low, Medium, High; a setting of the baby's
    satellite). Noise starts after 3 loud blocks out of 5, and ends 5 s
    after the last loud block;
  - the margins, the absolute minimum and the board gain are measured
    together.
- **The format is 16 kHz mono PCM, s16**, in 100 ms chunks, without a codec:
  about 290 kbit/s with the envelope, per listener. Nothing is recorded or
  stored on either satellite, and no log line carries audio.

### The ring and the phase

- **The baby's satellite** shows a pilot while on: one dim segment in the
  Listening colour. While audio leaves, the whole ring glows steadily in the
  Listening colour, dimmed, without the pulse of a request. A request, an
  alarm, mute, a confirmation, calibration and pairing keep their own
  patterns.
- **The listener** shows the same pilot while it plays a room, and while
  the link is lost, Error's three red flashes, repeated every 4 s, so the
  ring doesn't light the room in between.
- **These patterns keep a floor of brightness**, so a ring brightness of 0
  can't hide that a room is heard.
- **The look is settled by eye on the device, in the dark.** A nursery is
  dark, and the ring shouldn't light it. `pinna-hal`'s `anim.rs` and
  `design/ring.ts` change together.
- **The phase doesn't change.** The baby monitor is its own field in
  `Status`, as a recording is (ADR 0030), so automations that act on
  Listening aren't misled.

### Calls between members

Two calls join `PeerService` (amends ADR 0026):

- **`Monitor`, listener to baby's satellite, answered by a stream.**
  - The signed request carries the mode and 16 random bytes, the stream's
    nonce.
  - Each streamed message is a signed envelope (the purpose
    `Monitor/answer`) with that nonce and a sequence number that rises by
    one each message: `started`, `heartbeat`, `audio`, `gap` (how many
    chunks were dropped) or `ended` (why).
  - The listener drops a message with another nonce or a number that doesn't
    rise, and treats a jump that `gap` didn't announce as a broken link. The
    envelope's tag covers no position, so without these a recorded
    heartbeat could be replayed to hide a dead link.
- **`MonitorOff`, a member to the baby's satellite**: turns it off. Signed,
  unary, answered at once.
- **Refusals**, with the reason the listener says or shows:
  - the baby monitor is off ("The baby monitor on Nursery is off. Hold
    Action on it for 2 seconds.");
  - the satellite is in Home Assistant mode. With *Satellite group* off, the
    satellite doesn't serve the peer port at all, so the listener finds it
    unreachable;
  - 3 listeners already play it;
  - ADR 0029's rule, extended to both calls: a satellite with a dashboard
    password refuses a member without one (amends ADR 0029).
- **A slow listener skips ahead; it isn't cut off.**
  - Each listener has its own queue of 2 s, which drops the oldest chunks
    and sends `gap`.
  - The peer listener sets a small send buffer on its sockets, so a stalled
    listener shows in the queue, not in hyper's and the kernel's buffers,
    which hold about 13 s at this rate with hyper's default of about 400 KiB.
  - A listener whose stream doesn't move for 10 s is dropped, freeing its
    place.
- **The stream ends** when the baby monitor is turned off (`turned off`), when
  pinnad stops (`restarting`, when it still can), when the listener is
  removed from the group, and when *Satellite group* is turned off on either
  side.
- **The client reads the stream** with an idle limit on each message, not a
  limit on the whole call: a stream lasts all night.

### The listener

- **Starting.** By voice (below) or on the dashboard, with a room and a mode.
  A new room replaces the old one, and the listener says so. Without a room,
  and with two rooms on, it refuses and names both. At volume 0 it refuses
  and says why.
- **It keeps playing across its own restarts.** The room (by MAC) and the
  mode are saved in `standalone.toml` with the group. After a start it
  reconnects and says "Playing Nursery again".
- **Quiet ends.** Only `turned off` and the listener's own stop end it without
  an alarm. It says once that the room's baby monitor was turned off. The
  listener's own stop is a stop on it (by voice, the dashboard or Home
  Assistant), and also this satellite leaving its group, turning *Satellite
  group* off or leaving standalone mode: someone at the listener did that.
- **Every other end is a broken link.** That covers `restarting`, a refusal,
  a removal, *Satellite group* off, no message for 5 s, a jump in the
  sequence numbers, and `capture_ok` false. The listener reconnects after
  1, 2 and 4 s, then every 5 s.
- **The alarm.** After 20 s without a working stream:
  - a tone pinnad makes itself, at a floor volume, so it sounds without
    Wi-Fi and without a text-to-speech service;
  - the Error pattern on the ring;
  - "Lost the connection to Nursery", or "Nursery's baby monitor turned off
    after a restart" when the last message said so, spoken only if
    text-to-speech answers.

  It repeats every 2 minutes while the link is down, so a slow Wi-Fi join
  doesn't ring ten times. When the link comes back it says "Connected to
  Nursery again".
- **Mute at the room** is said once ("Nursery's microphones are off"), and
  once again when they're back on. It isn't an alarm: someone at the room
  did it.
- **The spoken sentences** come from the phrase table, as messages do
  (ADR 0026), with the same fallback to English.

### The live lane

- **A third lane on the speaker** (amends ADR 0004), beside the voice lane
  and the media lane. The media lane can't carry it: it holds one source,
  drops a stream after 2 s of silence, and takes only 44.1 or 48 kHz.
- It takes 16 kHz mono chunks into a jitter buffer that aims at one or two
  chunks and drops the oldest above about three. The figures are measured on
  Wi-Fi. It duplicates mono to stereo and resamples to the speaker's rate
  with the resampler that follows a live sender's clock (`VarResampler`,
  whose rate control moves out of the media code to be shared).
- **It follows the volume.** It has its own gain inside the master gain, not
  the reply volume's.
- **Ducking.** The voice lane and the listener's own requests duck it. It
  ducks media.
- **It never holds the voice queue**, so an alarm still rings over it, and
  Action and *Cancel request* don't stop it.
- **It counts as playing for the speaker's own idle checks**, but not for
  the wake word: the detector's bar doesn't drop while a room plays. The echo
  canceller hears it like everything else the speaker plays.
- ADR 0037's call lane is this lane.

### By voice, on the listener

- **A tool, `baby_monitor`**, with `action` (`listen` or `stop`), `satellite`
  (a member's name) and an optional `mode`. It is offered to the brain
  whose tools pinnad runs, while the group has another member, on the same
  terms as `send_message` (ADR 0026), and has its switch on the Assistant
  page like every tool. `/mcp` doesn't offer it, and a member's `Call` can't
  run it. `stop` always works.
- **Amends ADR 0017, "No tool opens the microphone".** That rule stays: no
  tool opens a microphone, here or on another member. `baby_monitor` plays a
  room on this satellite's speaker, and only a room that someone at that room
  turned on with the Action button. A brain that calls it unprompted (a
  model's mistake, or text in a tool's result) makes the listener play an
  armed room aloud, in the listener's room. It sends nothing anywhere else.

### The dashboard, settings and Home Assistant

- **A *Baby monitor* page** under Assistant, beside *Satellite group*:
  - *This satellite*: off, or on since a time and who plays it; **Turn
    off**; "Hold Action for 2 seconds to turn it on"; *Sensitivity*.
  - *Play a room*: a member, the mode, **Play** or **Stop**, and the state:
    playing, link lost since a time, or the room's microphones off.
  - *Other members*: members whose baby monitor is on, each with **Turn
    off**.

  UI text doesn't use the phase word Listening for these states.
- **Calls on `AssistantService`**, beside the group's:
  - `TurnOffBabyMonitor` (this satellite, or a member by MAC);
  - `PlayBabyMonitor` (a member and a mode);
  - `StopPlayingBabyMonitor`.

  The state is in `Status`, so `WatchStatus` carries it. Each member's
  sender facts say whether its baby monitor is on, so the group's view lists
  the rooms that can be played. *Sensitivity* is in
  `Settings`, saved in `settings.toml` like the wake word's sensitivity.
- **Home Assistant** (goal: be a good Home Assistant satellite):
  - on the baby's satellite: *Baby monitor* (binary sensor), *Turn off baby
    monitor* (button), *Baby monitor sensitivity* (select);
  - on the listener: *Baby monitor room* (text sensor, empty when none),
    *Baby monitor link* (binary sensor, problem), *Stop playing baby
    monitor* (button).

  There is no switch to turn it on, for the reason above.

### Restarts and updates

- **An update doesn't restart a satellite that is on or playing a room**
  (amends ADR 0022): pinnad counts both as busy, as it does a timer, and
  restarts once neither runs.

### Logs

- Owner-readable lines when the monitor is turned on or off and how, when a
  member starts or stops playing it, when a link breaks and comes back, and,
  at each stream's end, how long it ran, how many chunks were dropped and
  why it ended. No audio, and no levels.

## Consequences

- A household with two satellites in standalone mode has a baby monitor
  without another device or service. Nobody can hear a room through it
  unless someone at that room turned it on, and the room's ring shows it for
  as long as it is on.
- **It isn't a certified baby monitor.** It needs power and Wi-Fi at both
  ends. If the listener itself loses power or is silent, nothing alarms. The
  website says so in plain words, and that it doesn't detect breathing, and
  that *On noise* can miss a quiet sound.
- Two satellites in earshot of each other feed back: the listener's echo
  canceller removes its own playback, and the baby's satellite can't tell
  the listener's speaker from the baby. The website says to keep them apart.
- Anyone in the house can ask a listener to play a room that is on.
- A request said near the baby's satellite while it sends also reaches the
  listener.
- On a member of a group in standalone mode, holding Action for 2 s now
  does something, and a press of Action starts a request at its release.
- A listener sends about 290 kbit/s of the LAN's airtime per room it plays.
  The work on the baby's satellite (a TLS stream and an HMAC per chunk) is
  small next to the wake word.
- The live lane and the tap before the gain are built once. ADR 0037, if it
  goes ahead, uses them and is revised to the group's mutual TLS.
- **Measured before release**, on the owner's Echo Dot (2nd gen) as the
  baby's satellite and Echo (2nd gen) as the listener:
  - the board gain and the three *Sensitivity* values, with bursts and with
    a recorded cry of several minutes;
  - the delay, the jitter buffer's target, and the airtime;
  - the time to the alarm with the access point off and with the baby's
    satellite unplugged;
  - the ring in a dark room;
  - an 8-hour *Always* stream, with pinnad's memory checked.
- Left out for now:
  - a phone as the listener: the dashboard is plain HTTP, so it gets no Web
    Push, and a locked phone suspends the page. A notification through a
    service the owner runs, such as ntfy, may come later;
  - playing a room in a browser;
  - Home Assistant mode in either role, and a noise sensor in Home
    Assistant;
  - recognizing a cry from other sounds;
  - playing two rooms at once;
  - Drop In, which breaks the first goal.

## Alternatives not taken

- **Multicast.** Access points send it at the lowest rate, without
  acknowledgements or retries, and hold it for sleeping clients. At this
  rate it would take more airtime than a few unicast streams, lose more, and
  give up mutual TLS. A baby monitor has one or two listeners.
- **ADR 0037's UDP with its own keys.** It suits a two-way call, where
  delay matters most. A baby monitor tolerates a few hundred milliseconds
  and needs to know at once when the link breaks, which a stream over the
  group's mutual TLS gives without new cryptography.
- **Turning it on from the dashboard with a press of Action** (ADR 0029's
  confirmation). It takes two steps and a phone at bedtime. The hold is one
  step at the device, and is just as much someone at the room.
- **Turning it on by voice.** The brain would call a tool that opens the
  microphone, which ADR 0017 refuses: text in a tool's result could do it.
- **Keeping it on across a restart.** After a power cut at night, the room
  would send again with nobody there having started it.
- **`pinna-vad`'s detector for the noise.** Its floor follows a sound that
  lasts, so a long cry would fade into it.
- **The media lane for the room's audio.** It would stop the music, drop
  the stream in every quiet gap, and needs 44.1 or 48 kHz.
- **The listener checking for feedback.** Its echo canceller removes its own
  playback from its microphone, so it can't hear the loop.
- **A dashboard password as a requirement.** ADR 0030 needs one because a
  recording goes to a browser. Here the audio goes only to members, whose
  keys the group has pinned, and plays aloud in their rooms.
