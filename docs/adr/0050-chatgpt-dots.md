# ADR 0050: Calls to ChatGPT Dots through a dotdot bridge

Status: proposed (2026-12-11). Builds on ADR 0007 (settings from the
dashboard), ADR 0037 (the call tap and the live lane, for calls between
satellites) and ADR 0048 (what the Action button does). Fork-only: Pits, not
upstream Pinna.

## Context

- **What the owner asked for.** Say a wake word, such as "Hey Dot", or press
  Action, and talk to the ChatGPT Dot of their own ChatGPT account, in a
  natural back-and-forth voice conversation. Home Assistant mode, standalone
  mode, the agents, the dashboard and music keep working as they do.
- **ChatGPT Dots has no public API.** The only way in is the ChatGPT web app,
  signed in to the owner's account. A call there is a WebRTC voice session in
  the browser.
- **dotdot already does the browser side.**
  [dotdot](https://github.com/buddyh/dotdot) (MIT, read at commit `e02bb08`)
  runs a bridge on a Linux computer: Chrome or Chromium on the owner's saved
  profile, driven over the Chrome DevTools Protocol (CDP) on loopback, with
  its microphone and speaker on private PipeWire nodes. Its satellite side
  targets Nura (postmarketOS), not Pinna, and needs its own LED, button and
  socket paths.
- **dotdot's wire protocol is small and versioned.** One WebSocket to `/ws`,
  with `Authorization: Bearer <token>`; a missing or wrong token gets
  401 Unauthorized during the handshake. JSON text frames carry control
  messages (`hello`, `welcome`, `trigger`, `mute`, `state`, `earcon`, `ping`,
  `pong`, `error`). Binary frames carry audio: one kind byte (`0x01` up,
  `0x02` down), a 4-byte big-endian sequence number, then 20 ms of 16 kHz
  mono `pcm_s16le` (640 bytes). The bridge keeps one active client: a new
  connection replaces the old one.
- **Pinna already has the audio pieces.** The call tap gives 20 ms frames of
  the echo-cancelled microphone, before the automatic gain, at a fixed gain
  (ADR 0037). The speaker's live lane plays a stream with a jitter buffer
  sized for calls (`LiveBuffer::CALL`). Both run at 16 kHz mono, which is
  dotdot's format, so nothing is resampled.
- **The satellite is small.** The Echo Dot (2nd gen) has an MT8163, which
  runs Pinna in 32-bit ARM mode, and about 480 MB of memory, shared with the
  wake word, the beamformer and the echo canceller. A browser on the
  satellite is out of the question.

## Decision

### Where each part runs

- **The server runs dotdot's bridge, unmodified.** The owner installs dotdot
  on a Linux computer at home, signs in with `dotdot login` in a visible
  browser window, and runs `dotdot bridge` as a systemd user service. Pits
  ships none of dotdot's code that drives the browser. A change on the
  ChatGPT side is dotdot's to follow: the owner updates dotdot, and the
  satellite stays as it is.
- **The satellite speaks dotdot's protocol.** A new library crate,
  `pinna-dots`, holds the protocol (ported from dotdot's `protocol.rs`), the
  address rules, the reconnect backoff and a sans-IO session that decides
  every message and frame. It has no sockets, no clock and no async runtime,
  so every rule is tested on its own. `pinnad`'s `dots` module owns the
  socket, the microphone subscription, the live lane, the settings file and
  the `DotsService` RPCs.
- **No speech-to-text or text-to-speech on the way.** The satellite sends the
  microphone and plays what comes back. The ChatGPT voice session does the
  rest.

### When audio leaves the satellite

The session (`pinna_dots::Session`) opens the microphone uplink only when all
of these hold, and the satellite drops any frame sent while one doesn't:

- the call was started on this satellite, by a wake word routed to ChatGPT
  Dots, by Action, or from the dashboard. A bridge that reports a call it
  wasn't asked for gets no audio;
- the bridge has said `listening` or `speaking` since that start;
- the microphones are on. A mute, from the button or the dashboard, closes the
  uplink at once and tells the bridge.

An end closes the uplink first, then drops frames still queued for the socket,
then tells the bridge. A lost link, a stop from the bridge, the idle timeout,
the longest call, and the start timeout (20 s without `listening`) all end the
call the same way. Nothing is recorded: frames go from the tap to the socket
and from the socket to the live lane.

### Starting and ending a call

- **Wake word.** The owner picks which wake word starts a call: none (the
  default), one of the satellite's wake words, or all of them. A detected
  wake word that is routed here starts a call instead of a request. One that
  isn't goes to Home Assistant or the standalone brain, as before. During a
  call any wake word is ignored, so that the conversation can't trigger it.
- **"Hey Dot".** Pinna has no built-in "Hey Dot" model. The owner adds one as
  a custom wake word (openWakeWord, `.onnx` or `.tflite`) on the **Wake
  words** page and routes it here. Nothing in this ADR depends on that word.
  Pits trains the model with openWakeWord's own training script, in a
  container on the owner's GPU (`scripts/hey-dot/`, `docs/pits-hey-dot.md`).
  The model stays with the owner: the negative features it trains on are
  CC BY-NC-SA 4.0, and `blobs/` is never committed.
- **Not dotdot's wake word engine.** dotdot (at `e02bb08`) has no "Hey Dot"
  model either. With `enable_wake_word = true` its satellite runs open
  vocabulary keyword spotting: sherpa-onnx's general English model
  `sherpa-onnx-kws-zipformer-gigaspeech-3.3M-2024-01-01` searches for the
  phrase in the config (`"hey dot"`, split into `▁HEY ▁DOT` by the model's
  vocabulary), so the phrase changes without training. The owner installs
  onnxruntime, a self-built `libsherpa-onnx-c-api.so` and the model, and dotdot
  loads them with `dlopen`, on postmarketOS for aarch64 with a dynamically
  linked binary. It is off by default; Action starts a session. Pits keeps
  Pinna's engine (ADR 0013) instead:
  - Pinna's daemons are static musl binaries for armv7, with no dynamic
    loader to `dlopen` from. Taking dotdot's engine would add onnxruntime and
    sherpa-onnx's C API to the image, two large native libraries, against
    AGENTS.md's rule that every dependency ships to the device. Whether they
    build and run fast enough for 32-bit armhf on the MT8163 hasn't been
    checked.
  - A second engine would duplicate what Pinna already has and tests: the
    wake word settings, the upload checks for a custom model, the
    sensitivity page, **Recent wakes**, and the guard that ignores wake words
    during a call. A word from either engine would also need its own path
    into `dots_takes_wake`.
  - The cost is that changing the phrase means training a new model, which
    takes hours on a GPU, where dotdot changes one line of its config.
  If an open vocabulary engine runs within budget on the Echo Dot (2nd gen)
  later, it belongs in Pinna's wake word layer, for every assistant, and in an
  ADR of its own.
- **Action.** With **Action button** on, a press with nothing else on the ring
  starts a call. It comes after everything ADR 0048 lists, so a confirmation,
  an alarm or a running request takes the press first. During a call a press
  always ends it, whether or not the switch is on.
- **One conversation at a time.** Every start, from a wake word, Action or
  the dashboard, goes through the Brain and one check
  (`Brain::dots_refusal`). A start is refused while the microphones are off,
  while a request, a local run, a call between satellites or another Dots
  call runs, while an alarm rings, and while a calibration, a recording, a
  presence check or the baby monitor uses the microphones. The dashboard
  gets the reason as its error; a wake word or a press gets the error tone.
- **The start claim.** An accepted start marks the satellite busy at once,
  before the connection task reports the call, for at most 30 s. Until the
  task reports the call or its end, no wake word, request, local run, call
  between satellites or calibration starts. The task reports a start it
  drops (`StartDropped`), which releases the claim.
- **Starts expire.** A start carries the time it was asked for. The task
  drops a start that waited in the queue for 10 s or longer
  (`START_REQUEST_TTL`), for example behind a connection attempt. The claim
  (30 s) outlasts that, and the build fails if it doesn't: a start the task
  takes in time shows as a call before the claim lapses, and no call opens
  after the claim lapsed, when another voice path may have the speaker and
  the microphones.
- **Ends and mutes are never queued.** Starts and connection tests go
  through a bounded queue, which refuses a start when it is full. A stop and
  a mute don't: they change a value the task watches (a count of stops and
  the mute flag), so a full queue can't hold them back or lose them. A
  start carries the count of stops when it was asked for, and the task
  drops a start that an end has overtaken. An alarm or a reminder that
  starts ringing ends the call first.
- **Timeouts.** A message to the bridge that the socket doesn't take within
  5 s, and a close that doesn't finish within 2 s, drop the link. A link on
  which nothing arrives for longer than the liveness timeout is dropped too.
  A dropped link ends the call (`link_lost`) and closes the uplink before
  the reconnect starts. While a send waits on a stalled link, the task
  can't act on a stop or a mute; when the send goes through, the task
  applies the newest stop and mute before it takes another microphone
  frame, so no frame captured after a stop or a mute is sent. On the
  satellite a mute also stops the capture loop from feeding the call at
  once, whatever the link does.
- **Compatibility.** The `welcome` must name protocol version 1 and the
  audio format the satellite sends, 16 kHz mono `pcm_s16le` in 20 ms frames,
  or have no format (dotdot's default). Otherwise the satellite drops the
  link, starts no call and reports an `incompatible` error that names what
  the bridge sent.

### The ring and the tones

| Call | Ring | Sound |
| --- | --- | --- |
| Idle | As before | |
| Wake word detected | Wake animation, as before | |
| Connecting | Thinking | |
| Listening | Listening | Call-connected tone, once per call |
| Speaking | Speaking | |
| Ended | Back to idle | Call-ended tone |
| Failed (start timeout, lost link, refused token, login needed) | Error | Error tone |
| Microphones off | Muted (red), as before | |

The phases come from the same `refresh()` as everything else, so they never
fight the other states. The ring words are the proto's.

### Settings and the dashboard

- **`dots.toml`, next to `settings.toml`, mode 0600.** It holds: on or off,
  the bridge's address, the token, the wake word, Action, the idle timeout
  (15 to 600 s, default 90), the longest call (60 to 7200 s, default 1800),
  reconnect (default on) and the longest wait between attempts (5 to 600 s,
  default 30). A revision number refuses a save made from stale settings.
- **The token is write-only.** The API, the dashboard and the logs show
  whether one is set and its last four characters, never the token. A new
  address drops the stored token, so a token is never sent to an address it
  wasn't entered for.
- **The address is checked before any connection.** `wss://` is allowed
  anywhere, and certificates are always verified, against the image's CA
  bundle. `ws://` is allowed only when every resolved address is private:
  loopback, RFC 1918, link-local, IPv6 unique local, and 100.64.0.0/10,
  which Tailscale uses. A user name or password in the address is refused.
- **`DotsService`** (`proto/pinna/v1/dots.proto`) reads and saves the
  settings, tests the link, and starts and ends a call. It sits behind the
  dashboard's session, like every other service.
- **Assistant › ChatGPT Dots** in the dashboard shows the link, the call and
  the last error. For a login problem the page tells the owner to run
  `dotdot login` on the bridge's computer.
- **The link test uses the running link.** dotdot keeps one active client, so
  a second connection would knock the running one off. The test sends a
  `ping` on the open link and reports the round trip.

### Exceptions

- **No Home Assistant entities.** AGENTS.md asks for an entity for every
  owner-facing setting. The address and the token can't be edited safely as
  Home Assistant text entities, and starting a call from Home Assistant would
  send the microphone without anyone at the satellite asking. ChatGPT Dots is
  managed from the dashboard only.
- **Not for upstream.** It depends on a non-public interface of a third-party
  service, through a third-party bridge. Pits keeps it as a separate module
  so that following upstream Pinna stays easy.

### Later: one wake word per assistant

The routing is one decision in the Brain (`dots_takes_wake`): is this wake word
for ChatGPT Dots? The same decision can grow into a table from wake word to
assistant: "Hey Dot" to ChatGPT Dots, "Hey Hermes" to a Hermes agent, "Okay
Nabu" to Home Assistant. The wake word engine already reports which word
fired, and the Brain already runs one conversation at a time, so two words
heard together still start one. This ADR doesn't build the table.

## Consequences

- An owner can talk to their own ChatGPT Dot with a wake word or Action. Home
  Assistant mode and standalone mode are unchanged while ChatGPT Dots is off,
  and unchanged for every wake word not routed to it.
- The interface between the bridge and ChatGPT isn't public and can change at
  any time. When it does, calls fail with a bridge error until dotdot is
  updated. The satellite's side, dotdot's protocol version 1, is versioned.
- Anyone near the satellite who says the wake word talks to the owner's
  ChatGPT account, with its memory and its conversations. Speaker recognition
  (ADR 0038) doesn't restrict this: it isn't a security check.
- The owner keeps a browser signed in to ChatGPT on a computer at home. The
  bridge's `.env` and `.chromium-profile/` hold the token and the session
  cookies, and need the file modes dotdot's security notes give.
- Calls use the satellite's echo canceller as calls between satellites do. Its
  quality with ChatGPT's voice hasn't been measured on a device yet.
