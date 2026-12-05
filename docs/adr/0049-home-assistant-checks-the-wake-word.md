# ADR 0049: Home Assistant can check the wake word a second time

Status: proposed (2026-12-05), accepted (2026-12-05), built (2026-12-05),
tested with unit tests, the conformance suite and the e2e suite. Builds on
ADR 0013 (wake words), ADR 0026 (the group's wake word window) and ADR 0036
(the debugging timeline). Home Assistant mode only; standalone mode
(ADR 0017) is unchanged.

## Context

- **Home Assistant 2026.12 checks wake words again on the server.** It is a
  Labs preview, "Next-generation voice" (Settings > System > Labs). Home
  Assistant then runs the Voice Support app (`OHF-Voice/app-voice-support`,
  Apache-2.0) and the "Voice support" integration. The app ports parts of
  OHF's Voice Incubator: a Parakeet CTC model and a Kaldi decoder that score
  the wake word again, and an endpointer.
- **What the satellite does** (ESPHome PR #21885 and aioesphomeapi #1980,
  both 2026-11-04; Home Assistant core #189485, #191921; read from the code at
  the 2026.12.0 tag):
  - It advertises `FEATURE_WAKE_WORD_AUDIO = 1 << 7` in its voice assistant
    feature flags.
  - Home Assistant subscribes with `VOICE_ASSISTANT_SUBSCRIBE_WAKE_WORD_AUDIO
    = 8` only when the Labs switch is on, the app is connected, and the app
    serves every active wake word. Home Assistant matches the word's phrase,
    normalized ("Hey Jarvis" is `hey_jarvis`), not its id. The app serves
    Okay Nabu, Hey Jarvis and Hey Mycroft.
  - When subscribed, the satellite keeps the audio before each detection.
    ESPHome keeps 1.5 s by default (`wake_word_audio: buffer_duration`). The
    request then carries `wake_word_id` (6), `wake_word_audio_bytes` (7),
    `wake_word_probability` (8) and `wake_word_probability_cutoff` (9).
    `wake_word_audio_bytes2` (10) is for a second stream. The kept audio is
    sent first, ahead of the live audio, as ordinary `VoiceAssistantAudio`.
  - Home Assistant waits at most 2 s for the app (`WAKE_WORD_VERDICT_SECONDS`).
    It sends `VOICE_ASSISTANT_WAKE_WORD_END` (10) when the word stands, and
    the new `VOICE_ASSISTANT_WAKE_WORD_REJECTED` (13) followed by `RUN_END`
    when it doesn't. Without an answer in time it accepts the word. Before
    speech-to-text it drops the first `wake_word_audio_bytes` of the stream,
    so the transcript starts with the command.
  - The Voice PE beta firmware (26.11.0) also skips its wake sound while the
    check is on, ducks media only after acceptance, and lowers its own
    thresholds.
- **Without the flag nothing changes.** A satellite that doesn't advertise
  the feature is never subscribed with flag 8, and its requests run as before.
- **The app also ends requests, for every satellite.** With the Labs switch
  on, Home Assistant sends each request's audio to the app for end of speech,
  with or without the wake word check. Measured on the virtual setup
  (2026-12-05, Home Assistant 2026.12.0, Voice Support 0.2.2, pinnad on a
  WAV of "Alexa, what time is it?"): Home Assistant's own detector ended the
  command after 2.7 s of audio, the app after 3.0 s. Both requests were
  answered.
- **Pinna today:**
  - It keeps 200 ms before a detection (`mic.rs`, `PREROLL_FRAMES`), held
    through the group's window (ADR 0026), so the request starts at the wake
    word.
  - Its wake word phrases are "Okay Nabu", "Hey Jarvis" and "Hey Mycroft", so
    they match the app's list without renaming. Alexa, Hey Rhasspy and custom
    words don't: with one of them active, Home Assistant doesn't ask.
  - Its copy of `api.proto` (`crates/pinna-esphome/proto`, ESPHome
    `fb65096e`) predates the new fields.
  - False wakes are an open problem. On 2026-11-30 most of them on the
    Echo Dot (2nd gen) came from one custom model; both Echos have run Okay
    Nabu alone since, at sensitivity 68. Missed wakes at a distance are not
    measured yet.

## Decision

- **Advertise the feature in Home Assistant mode.** pinnad sets bit 7 in its
  voice assistant feature flags whenever it sets the others. Home Assistant
  decides whether to use it.
- **Keep 1.5 s before each detection while subscribed with flag 8.** The
  pre-roll grows from 200 ms to 1.5 s, at 32 KB per second of audio. It is
  sent from 1.5 s before the detection, then the live audio follows.
  `wake_word_audio_bytes` is the length of that first part, so Home Assistant
  cuts exactly the wake word off. `wake_word_audio_bytes2` stays 0: Pinna
  sends one stream. Without flag 8 the pre-roll stays 200 ms.
- **Only a fresh detection is checked.** Between detections the pre-roll
  keeps 1.5 s plus 1 s of headroom, for the time from the detection to the
  stream's start. A request that starts more than 1 s after its detection
  is sent without the wake word audio, so Home Assistant doesn't check it,
  and its wake sound plays at once. The group's window (200 ms) fits well
  inside that second.
- **The group's window comes first.** Arbitration (ADR 0026) decides which
  member answers. Only that member opens the request and sends the kept
  audio. The window's hold already keeps every frame from the wake word on.
- **On a rejection:**
  - pinnad stops sending audio and ends the request without a reply;
  - the ring goes from Listening back to Idle;
  - the timeline (ADR 0036) shows the rejection, with the word and its score;
  - a counter, `pinna_wakes_rejected_total{word}`, counts rejections, next
    to `pinna_wakes_total`;
  - `last_wake_word` keeps the word that was detected, as now.
- **The wake sound waits for acceptance.** When the owner has turned the wake
  sound on, it plays when Home Assistant accepts the word, so a false wake
  stays silent. The Listening ring still shows at once. Everything else that
  happens on a wake today stays.
- **No timer of pinnad's own.** Home Assistant accepts the word itself after
  2 s. pinnad reacts to a rejection whenever it comes, and to `RUN_END` and
  errors as now.
- **The thresholds stay as they are.** The Voice PE beta lowers its
  thresholds while the check is on. Pinna doesn't yet: nothing has measured
  what a lower threshold gains at a distance, or how many more false wakes
  it sends to the check. That is a later decision, made from recordings
  (ADR 0030).
- **Update the vendored schema.** `api.proto` comes from an ESPHome commit
  that has #21885. The README records the commit and the hashes, as now.
- **No new setting.** Home Assistant's Labs switch decides. The dashboard
  shows rejections in the timeline and the debugging view only.

## Consequences

- Owners who turn on next-generation voice get fewer false wakes for Okay
  Nabu, Hey Jarvis and Hey Mycroft. A rejected wake word costs one request
  start and up to 2 s of streaming.
- An owner with Alexa, Hey Rhasspy or a custom word active gets no check.
  The website says which words are checked.
- Requests may start a little later: Home Assistant waits up to 2 s for the
  verdict before speech-to-text. The audio keeps flowing meanwhile, so
  nothing said is lost.
- pinnad holds up to 2.5 s of audio per satellite while subscribed: about
  80 KB.
- The e2e suite and the conformance suite need an aioesphomeapi with the new
  fields (46.30.0, as Home Assistant 2026.12.0 pins). The e2e suite checks
  acceptance, rejection and the bytes count; its Home Assistant accepts any
  word, so the existing fixture does.
- If Home Assistant changes the protocol while it is a preview, pinnad
  follows. The feature bit and flag 8 keep old satellites and old Home
  Assistant releases on the old flow.
