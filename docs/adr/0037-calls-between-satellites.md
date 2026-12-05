# ADR 0037: Members of a satellite group call each other, and someone answers

Status: proposed (2026-11-27), revised (2026-12-05) to build on ADR 0041
(mutual TLS between members), ADR 0046 (the baby monitor's live lane and
microphone tap) and ADR 0048 (the Action button's gestures). Builds on
ADR 0026 (the satellite group), which left the intercom out. Amends ADR 0017
(a tool that opens the microphone), ADR 0022 (restarts wait for a call),
ADR 0026 (four calls in `PeerService`; a message is held during a call),
ADR 0029 (a member without a password can't call; no confirmation during a
call), ADR 0041 (a call has no audio keys of its own) and ADR 0020
(metrics). Built (2026-12-05), but the echo suppressor, which waits for its
measurement.

## Context

- Members of a satellite group (ADR 0026) pass text messages: the brain's
  `send_message` hands the text to another member, which says it in its own
  voice. Nobody can answer, and nothing carries a voice.
- ADR 0026 left the intercom out because it "opens the microphone without a
  wake word", which ADR 0017 refuses: no tool opens the microphone.
- The first goal: audio leaves the device only after the wake word, or when
  someone starts a request on purpose; the ring shows whenever the device is
  listening. Goals are fixed: a call has to fit them.
- **Members call each other over mutual TLS** on the peer port, 6054/tcp
  (ADR 0041). Each pins the others' key hashes, and a removed member is
  refused. Every call and answer is still an HMAC-signed envelope under the
  group key (ADR 0026). The group works in standalone mode only.
- **The baby monitor streams a room to another member** (ADR 0046): the
  listener calls `Monitor`, and the room's satellite answers with a stream of
  signed envelopes. A nonce from the request and a sequence number that rises
  by one each message keep a recorded message from being replayed into the
  stream. The audio is 16 kHz mono PCM, s16, in 100 ms chunks, about
  290 kbit/s. The client reads a stream with an idle limit on each message.
- **The microphone tap before the gain** (ADR 0046) takes `dot_wake`'s 20 ms
  frames (16 kHz, mono, after the echo canceller) before the AGC, at a fixed
  gain from the board description. It feeds several queues and keeps a 1 s
  pre-roll, which mute clears. The wake word's stream is unchanged.
- **The live lane** (ADR 0046) is the speaker's third lane, beside the voice
  lane and the media lane. It plays 16 kHz mono chunks through a jitter
  buffer, resampled on the sender's clock, at its own gain inside the master
  gain. The voice lane ducks it, it ducks media, and it never holds the voice
  queue. Its buffer starts sounding at 200 ms and drops the oldest audio
  above 360 ms; both figures are placeholders, to be measured on Wi-Fi.
  ADR 0046 names it as this record's call lane.
- **The echo canceller has no suppressor**: what the linear filter leaves
  stays in the output. It removed 22–24 dB on an Echo Dot (2nd gen) (ADR
  0033), and 12.7 dB on an Echo (2nd gen) at volume 75 (ADR 0004). After
  silence it converges at about 3 dB a second. That is enough for the wake
  word. For a call, the far end would hear the rest as an echo of its own
  voice, and the longer the delay, the less echo people tolerate
  (ITU-T G.131).
- The wake word fires falsely during playback: about once per 50 s on the
  Echo (2nd gen) at volume 75 in some configurations (ADR 0033).
- **The Action button** (ADR 0048): a press first acts on what the ring
  shows, at press-down: a confirmation, an enrollment, an alarm, a
  calibration, a request, or an announcement or message. Only a press that
  found none of them is a gesture (Press, Double press, Hold), whose actions
  the owner chooses. On a member of a group in standalone mode, Hold turns
  the baby monitor on and off until the owner chooses another action
  (ADR 0046). `StartConversation` works "like pressing the action button"
  and needs no session without a password.

## Decision

### What a call is

- **A call joins two members, and both talk at once.** It starts by voice on
  one satellite, the caller; the other, the callee, rings until someone there
  answers it. Then each satellite sends its microphone to the other and plays
  what it gets, until one of them ends the call.
- **Someone at each end opens its microphone.** The caller's person said the
  wake word and asked for the call. The callee's microphone opens only when
  someone there answers, with the Action button or by saying the wake word
  while it rings. Nothing answers by itself, and neither the dashboard,
  `StartConversation` nor Home Assistant can answer. Both rings show the
  call, in the Listening colour, dimmed and held still, for as long as the
  microphone is open, with the baby monitor's floor of brightness. As there
  (ADR 0046), a request, an alarm, a reply and the volume keep their own
  patterns while they show. The
  audio goes only to the other member, over the group's mutual TLS. No
  service hears it, and neither side records it. This keeps the first goal:
  each satellite's audio leaves it only after someone there started it on
  purpose, and its ring shows it.
- **A call can't outstay the people in it.** It ends when one side has
  carried no speech for 30 s, so the other side can't keep a room open by
  talking into it. It ends after 10 minutes in any case. A call answered by
  the wake word ends if nobody speaks at the callee within 5 s, as a request
  does: a false wake answers nothing for long.
- **Standalone mode only, as the group.** A member in Home Assistant mode
  can't call or be called. The other members' brains list it as out of reach,
  as for messages (ADR 0026).
- **One call at a time, and not beside the baby monitor.** A satellite that
  is calling, ringing or in a call refuses another `Ring` as busy. So does a
  satellite whose baby monitor is on, or that plays a room: both use the tap
  or the live lane for something else.
- **Not built: Drop In**, a call that opens the callee's microphone without
  anyone there. It breaks the first goal.

### Starting a call

- **A device tool, `start_call`,** is offered to the brain on the same terms
  as `send_message` (ADR 0026): only a brain whose tools pinnad runs, and
  only while another member was heard in standalone mode. It has its switch
  on the Assistant page like every tool. `/mcp` doesn't offer it, a member's
  `Call` can't run it, and an agent such as Hermes or OpenClaw doesn't get it
  (ADR 0017).
  - `to` is a member's name, or `all`.
  - The tool rings the callee and answers once each member has taken the
    `Ring` or refused it: "Kitchen is ringing.", or the reason it refused.
    The brain says the result.
- **Amends ADR 0017, "No tool opens the microphone".** `start_call` opens
  the caller's microphone, but only once someone at the callee has answered.
  Only the brain gets it, during a request a person started. A brain that
  calls it unprompted (a model's mistake, or text in a tool's result) makes
  the caller play the ringback tone and show the calling ring, and nothing
  is sent until someone at the callee answers.
- **`all` rings every other member in standalone mode.** Only the Action
  button answers it, not the wake word: the caller saying the wake word
  would answer a member ringing next door. The first member to answer gets
  the call; the caller hangs up on the others ("Answered elsewhere"). It is
  a ring group, not a conference.
- **The request ends without the follow-up window** while the call is
  under way (ADR 0017): a call every member refused leaves the window open,
  so the person can ask for something else. Once the
  reply has played, the caller plays the ringback tone. A callee that answers
  during the reply is connected, but the caller's microphone opens, and its
  connect tone plays, only once the reply has ended.

### Ringing

- **The callee says who is calling and how to answer, then rings**: "Call
  from Kitchen. Press Action or say Alexa to answer.", with the wake word
  that is active; for `all`, "Press Action to answer." It is said in its own
  voice, from the phrase table, as for messages (ADR 0026), with the same
  fallback to English. A callee whose text-to-speech slot hasn't passed its
  check only rings.
- **The ring tone is a short clip, repeated** with a pause, so the alarm or a
  chime waits at most one clip behind it.
- **The ring has a ringing pattern of its own**, not in the Listening colour,
  since the microphone isn't open yet: two pulses and a pause, like a phone.
  The caller shows one segment turning slowly. The colours are settled by eye
  on the device, as the notification's was. `pinna-hal`'s `anim.rs` and
  `design/ring.ts` change together.
- **It rings for 30 s.** Then the caller hangs up and says "Kitchen didn't
  answer." The callee logs a missed call.
- **Answering plays a connect tone on both sides**, and the rings turn to the
  call's.

### The callee refuses

The `Ring`'s answer names the reason, and the caller's brain says it. The
reasons are checked in this order, so the first that holds is the one said:

- it has a dashboard password and the caller has none (as for `Call`,
  `Deliver` and `Monitor`, ADR 0029);
- it is in Home Assistant mode (with its satellite group off, it can't be
  reached);
- *Calls* is off there;
- it is muted;
- it is busy: calling, ringing, in a call, running a request (the follow-up
  window included), ringing an alarm, being calibrated (ADR 0013), recording
  (ADR 0030), waiting for a confirmation (ADR 0029), with its baby monitor
  on, or playing a room (ADR 0046).

A member that can't be reached, or doesn't answer the `Ring` within the
group's call deadline, counts as out of reach. The caller is held to the same
busy list, but for the request that asks for the call: `start_call` is
refused while this satellite records, enrolls a voice, is calibrated, waits
for a confirmation, rings an alarm, has its baby monitor on or plays a room.

Two members that call each other at the same moment refuse each other's
`Ring` as busy. Both brains say so, and either person can try again.

### During the ring and the call

- **The Action button acts on what the ring shows**, before any gesture
  (ADR 0048): ringing, calling and a call join the list of what a press
  finds at press-down. An alarm comes first: one press stops the alarm, the
  next acts on the call.
  - Ringing: a press answers.
  - Calling: a press hangs up.
  - In a call: a press hangs up.

  A press that acts on the call is no gesture, so its hold and its second
  press do nothing: a hold can't turn the baby monitor on during a call.
- **Declining** is muting, *Decline* on the dashboard, or letting it ring
  out. A ring lasts 30 s.
- **The wake word** answers while the satellite rings for a call to it alone.
  While it calls or is in a call, a detection is logged and does nothing,
  since the speaker plays the other side's voice.
- **Muting hangs up**, on either side, and declines a ring. Muted is the
  owner saying "not now" (ADR 0017).
- **No confirmation runs during a call** (amends ADR 0029): `StartConfirmation`
  is refused while the satellite rings, calls or is in a call, so a press
  meant for the call can't grant a browser a recording or a password change.
- **The baby monitor waits**: playing a room is refused during a call, with
  "In a call", on the dashboard and by voice.
- **The dashboard** shows the call on the Overview: "Call from Kitchen",
  "Calling Kitchen" or "In a call with Kitchen", how long it has rung or
  been connected, and a *Hang up* button. It has no *Answer* button:
  answering opens this satellite's microphone, so someone at the satellite
  does it. For 10 seconds after a call ends, the status keeps it, ended,
  with why: the end reason, and for a call every member refused, the
  refusal of a single member. So a card doesn't vanish without a word. While
  the dashboard reconnects, the card stays, its button off, and says it may
  be out of date.
- **A call ends** when either side hangs up, at the limits above, when either
  side's settings make it refuse a call (muted, *Calls* off, Home Assistant
  mode, *Satellite group* off), when the other member is removed from the
  group, and when no audio has arrived for 5 s ("Kitchen dropped the call").
  A short descending tone marks the end on both sides.
- **Everything else on the speaker:**
  - Music is ducked under the call, as under the live lane.
  - Chimes, the alarm and Home Assistant's announcements play on the voice
    lane over the call, and duck it.
  - Group messages are held until the call ends (amends ADR 0026).
- **The phase doesn't change.** The call is its own field in `Status`, as
  the baby monitor is (ADR 0046), so automations that act on Listening aren't
  misled.

### Calls between members

Four calls join `PeerService` (amends ADR 0026), each signed and refused
like the others, over the group's mutual TLS (ADR 0041):

- **`Ring`**, caller to callee: a call id (16 random bytes), the audio
  format, and whether it rings everyone. The answer, sent at once, is
  *ringing* or *refused*, with the reason.
- **`PickUp`**, callee to caller, when someone there answers: the call id.
  The answer is *connected*, or *gone* if the caller hung up or someone else
  answered first. The callee opens its microphone only on *connected*.
- **`HangUp`**, either way: the call id and the reason: hung up, declined,
  unanswered, answered elsewhere, muted, no speech (a limit of silence),
  time limit, no audio, *Calls* off (also when this satellite leaves
  standalone mode or the group, or the other member was removed), or
  restarting. A hang-up for a call that has ended is answered and ignored.
- **`CallAudio`, answered by a stream**, as `Monitor` is: each side, once
  connected, calls the other with the call id and 16 random bytes, the
  stream's nonce, and the other streams its microphone back.
  - Each streamed message is a signed envelope (the purpose
    `CallAudio/answer`) with that nonce and a sequence number that rises by
    one each message: `audio`, `gap` (how many chunks were dropped) or
    `ended`, once the call is no longer served. The receiver drops a message
    with another nonce or a number it has seen, and reconnects after a
    number that skips ahead, as the listener does (ADR 0046). It stops
    reading at `ended`; the `HangUp` call carries why the call ended.
  - A member accepts `CallAudio` only from the member it is connected with,
    by that member's pinned key, and only for that call.
  - So a call's audio needs no keys of its own. A removed member is refused
    by the others' TLS (ADR 0041) and can't get a call's audio by keeping the
    group key (amends ADR 0041).

A `Ring` with a call id the callee is ringing for already is ignored: the
answer is *ringing* again.

### Audio

- **The tap before the gain** (ADR 0046), at the board's fixed gain. A call
  takes its own queue on the tap, **without the pre-roll**: nothing from
  before the answer is sent.
- **16 kHz mono PCM, s16, in 20 ms chunks**: one capture frame each, without
  a codec. Shorter than the baby monitor's 100 ms, because delay matters
  most in a call. About 330 kbit/s each way with the envelopes and TLS.
- **The live lane plays it**, with a buffer aimed at 60 ms for a call instead
  of the baby monitor's 200 ms, and at the reply volume. The figures are
  measured on Wi-Fi with the rest.
- **A slow side skips ahead.** Each side's queue holds 200 ms and drops the
  oldest chunks, and sends `gap`. A stream that doesn't move for 5 s ends the
  call.
- **TCP's resends add delay on a lost segment.** The measurement below sees
  them. If they keep a model over the delay bar, the audio moves to UDP
  datagrams sealed with the group key, as the wake word claims are
  (ADR 0041), and this record is amended.
- **A log line at the end of each call** gives its length, why it ended, and
  the chunks dropped each way.

### Echo

- **A suppressor runs on the call's queue, after the echo canceller.** The
  wake word's stream and the baby monitor's audio are unchanged. While the
  other side's voice plays and this satellite's microphone carries little
  more than its echo would be, it lowers what the satellite sends. It learns
  how loud the echo is from the live lane's level and the microphone's. It
  has two settings:
  - *full duplex*: it lowers the sound by up to 30 dB, and when both sides
    talk the louder one comes through, as on a speakerphone;
  - *voice switching*: while the other side's voice plays, this side sends
    silence, so one side talks at a time, switching by voice.
- **The measurement picks the setting for each model**, before the release,
  on the owner's Echo Dot (2nd gen) and Echo (2nd gen):
  - Offline first, with no new device code: recorded speech plays through the
    media lane at reply volumes 50 and 70, someone talks over half of it from
    1 m, and ADR 0030's recording captures the canceller's output. A
    prototype of the suppressor runs on the recordings.
  - Then the delay between two satellites, from one's microphone to the
    other's speaker, and the jitter over Wi-Fi.
  - Full duplex passes on a model when, with a delay under 300 ms, the far
    end's own voice coming back is at least 30 dB under that voice, both
    while only the far end talks and while both talk, including during a
    call's first 10 s. Otherwise that model uses voice switching. The Echo
    Dot (5th gen) uses voice switching until it is measured.
  - Calls are dropped from the release if voice switching leaves the far
    end's voice less than 30 dB down, or the delay is over 400 ms.
- The rest of the build doesn't depend on the result, so it goes ahead while
  the measurement runs.

### Settings

- ***Calls***, on by default: this satellite accepts calls. It is a field of
  `settings.toml`, owned by the voice state machine and set through
  `DeviceService`'s settings, like *Group messages* (ADR 0026). It is a Home
  Assistant switch, so an automation can turn calls off at night, and a
  switch on the dashboard's Satellite group page. It does nothing in Home
  Assistant mode or while *Satellite group* is off. Turning it off ends a
  call that is under way.
- Calling needs no switch of its own: `start_call` follows the brain's tool
  switches (ADR 0017).
- **The device's status carries the call**: its state (ringing, calling,
  connected), the other member's name and when it started. `DeviceService`
  gets `HangUp`.

### Restarts, metrics and the timeline

- **An update doesn't restart a satellite during a call** (amends ADR 0022):
  pinnad counts a call as busy, as it does the baby monitor.
- **Metrics** (amends ADR 0020): calls by outcome (answered, unanswered,
  declined, refused by reason, failed), calls ended by reason, and call
  seconds.
- **The debugging timeline** (ADR 0036) shows a call's ring, answer and end.
  It carries no call audio.

### Tests

- The call's rules as a pure state machine: ring, answer, decline, refuse,
  every way of ending, the 5 s, 30 s, 30 s of silence and 10 minute limits,
  and the first answer winning for `all`.
- The `CallAudio` stream: a wrong nonce, a sequence number that doesn't rise,
  `gap`, a caller that isn't the member in the call, and no pre-roll sent.
- Two pinnads in one test, over loopback with the group's TLS: a call rung,
  answered, carrying audio both ways, and hung up from either side.
- `just e2e` covers the Action button and the wake word during a ring.

## Consequences

- People in two rooms can talk through their satellites. Nobody can listen
  in on a room through one unless someone there answered, and then only
  while both sides keep talking.
- Calls are one to one. `all` reaches whoever presses Action first.
- On a model that uses voice switching, people take turns: words said while
  the other side talks are lost.
- A call costs about 330 kbit/s each way on the LAN, and some CPU for the
  suppressor, the resampler and TLS.
- The call reuses the baby monitor's tap, live lane and stream, and adds no
  cryptography of its own. A satellite can't take part in a call and the baby
  monitor at once.
- A request can't run during a call: the wake word does nothing there.
- Left out for now:
  - Drop In, which breaks the first goal;
  - calls of three or more members;
  - calls in Home Assistant mode, and calls from Home Assistant;
  - a missed call shown on the callee's ring;
  - starting a call from the dashboard: a click there could open another
    room's microphone as soon as someone answers the other end, from
    anywhere on the LAN;
  - a codec, if a LAN turns out not to carry PCM.

## Alternatives not taken

- **UDP with keys of its own** (this record's first draft, 2026-11-27).
  It would avoid TCP's resends, but it needed its own key derivation, nonces
  and replay rules, and a removed member that kept the group key could
  decrypt recorded packets. The group's TLS and `Monitor`'s stream already
  give pinned keys, encryption and replay protection. UDP stays the fallback
  if the delay measurement asks for it.
- **A hold of Action to decline.** The hold is the owner's gesture
  (ADR 0048), and the baby monitor's by default in a group (ADR 0046).
