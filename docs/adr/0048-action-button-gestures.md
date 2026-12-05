# ADR 0048: Owners choose what the Action button does

Status: proposed (2026-12-05). Builds on ADR 0007 (settings from the
dashboard) and ADR 0029 (a press of Action confirms a change). Touches ADR
0017 (the mode switch, typed questions) and ADR 0046 (the baby monitor's
hold, on its branch).

## Context

- **The Action button acts on what the ring shows.** At press-down it
  confirms a change (ADR 0029), ends a voice enrollment, stops a ringing timer
  alarm, ends a calibration, cancels a running request, or stops a spoken
  announcement or message. While the microphones are off it flashes red. With
  a notification showing it clears it. Otherwise, with nothing showing, it
  starts a request.
- **A double press and a hold do nothing on the satellite.** Two presses
  within 400 ms send `double_press` to Home Assistant, and a hold of 2 s sends
  `long_press`. The first press of a double still starts a request, and the
  second cancels it.
- **What the owner asked for.** Each gesture (a press with nothing showing,
  a double press and a hold) does what the owner chooses. The choices are
  nothing, a request, play or pause, mute, a switch of mode, and a fixed
  question in standalone mode.
- **The pieces exist.**
  - The software mute: the dashboard's **Microphones** switch and Home
    Assistant's *Microphone mute*.
  - Pause and play of the media player: Home Assistant's commands, which act
    on the Sendspin group while it owns the media (ADR 0027).
  - The mode switch, which stops an alarm, deletes every timer and forgets
    the conversation (ADR 0017).
  - A typed question, which runs as a request without the microphone and
    speaks its reply (standalone mode only).
  - Speaking a text with the assistant's voice, in either mode.
- **ADR 0046 (the baby monitor, on its branch)** gives the hold its first
  job, and makes a press that would start a request wait for the release, so
  that a hold starts none. It says that a later setting may choose what the
  hold does. This is that setting.
- **A product review** (2026-12-05) of the first plan found:
  - a wait for a second press made every press slower;
  - a press while muted could never unmute;
  - a hold could switch the mode and delete every timer by accident;
  - several actions gave no feedback.

  This version answers each.

## Decision

### The gestures

- **Three settings: Press, Double press and Hold.** Each holds one action.
  The defaults keep today's behaviour: Press starts a request, and Double
  press and Hold do nothing. The exception is ADR 0046's: on a satellite in
  standalone mode in a group, Hold turns the baby monitor on and off until
  the owner chooses.
- **A press acts on what the ring shows first, as before.** A confirmation,
  an enrollment, an alarm, a calibration, a request, or an announcement or
  message, in that order, takes the press at press-down. Then a notification
  clears, unless the microphones are off: the red ring hides it, and a press
  doesn't clear what it hides. Only a press that found none of them is a
  gesture. Its own second
  press and its hold belong to it.
- **The microphones being off is no longer a job of the press.** A muted
  press is a gesture, so that a Mute action can unmute. The other actions say
  for themselves what they do while muted (below).
- **When a gesture acts:**
  - Neither Double press nor Hold has an action: the press acts at
    press-down, as today.
  - Hold has an action: the press acts at the release. A hold of 2 s runs
    the hold's action at 2 s, while the button is still down, and the press's
    action never runs.
  - Double press has an action: after the release, the press waits until
    400 ms after it began for a second press. A second press runs the double
    press's action. The single press's action runs only once the 400 ms are
    up.
  - Both have one: the hold acts at 2 s; a release before then waits for a
    second press as above.
  - The dashboard says so next to each setting: with a Double press action,
    a single press acts 0.4 s later; with a Hold action, it acts at the
    release.
- **A gesture that waits is dropped if the satellite gets busy.** If a wake
  word, an alarm, a confirmation, an announcement, a calibration or a
  notification (one the ring shows, so not while muted) starts before the
  gesture acts, the gesture does nothing.
  The press that comes next acts on what the ring then shows.
- **Home Assistant gets the same events as before:** `press` at every
  press-down, `double_press` on the second of two presses within 400 ms, and
  `long_press` at 2 s. The settings don't change them. A confirmation still
  sends none (ADR 0029).

### The actions

- **Nothing.** The satellite does nothing. Home Assistant gets the event, so
  an automation can act on it. While the baby monitor is on, a hold turns it
  off whatever the hold's action, Nothing included (ADR 0046).
- **Start a request**, as a press does today. While muted, the ring flashes
  red, as before.
- **Play or pause.** If media plays, it pauses. If media is paused, it plays.
  It acts as the media player's Pause and Play do in Home Assistant. If
  nothing plays or is paused, the ring flashes red.
- **Mute microphones.** It toggles the software mute, as the dashboard's
  **Microphones** switch does. The ring shows the mute, red, as it does today.
  While the hardware switch has the microphones off, the gesture changes
  nothing, since it can't turn them on: the ring flashes red and the log
  says the switch is off.
- **Switch mode**, between Home Assistant and standalone, for Hold only.
  - It refuses, with a red flash and a log line saying why, while a timer is
    set, or when standalone mode isn't set up. A hold by accident then
    deletes nothing. (A press while an alarm rings stops the alarm, so its
    hold switches nothing.)
  - After the switch, the satellite says the new mode with the assistant's
    voice: "Standalone mode." or "Home Assistant mode." If it can't speak,
    the log says why, and the switch stands.
  - The switch is saved and reported to Home Assistant like the dashboard's.
    If saving fails, the log says so, and the switch holds until pinnad
    restarts.
- **Prompt**, in standalone mode only. Home Assistant and the dashboard
  call it *Ask a question*.
  - It runs the gesture's question as a typed question: no microphone, the
    ring starts at Thinking, and the reply is spoken.
  - While muted, it is refused like a typed question: the ring flashes red.
  - In Home Assistant mode it does nothing, and the log says why. The
    dashboard offers it only in standalone mode, or while it is the current
    choice, so that the select can show it.

### Where owners set it

- **The proto.** It adds an enum `ButtonAction` and a message
  `ActionGesture` (an action and a prompt). `Settings` and
  `UpdateSettingsRequest` get the fields `action_press`,
  `action_double_press` and `action_hold`.
  - An update sets that gesture's action. A prompt in it replaces the
    gesture's question; an empty one keeps it, so that choosing Prompt again
    brings the question back.
  - `BUTTON_ACTION_UNSPECIFIED` fails with `invalid_argument`.
  - `BUTTON_ACTION_SWITCH_MODE` fails with `invalid_argument` on Press and
    Double press.
  - A prompt follows the typed question's rules. `BUTTON_ACTION_PROMPT`
    fails when the gesture has no question, given or kept.
- **The dashboard.** Voice & sound gets an Action button section, with a
  select for each gesture, a text field when Prompt is chosen, and the note
  about timing.
- **Home Assistant** gets three selects: *Action press*, *Action double
  press* and *Action hold*.
  - Each offers Nothing, Start a request, Play or pause, Mute microphones and
    Prompt. *Action hold* also offers Switch mode.
  - Choosing Prompt in Home Assistant works only if the dashboard already
    saved a question for that gesture; otherwise the select goes back.
  - The prompt texts themselves are set only on the dashboard.
- **`settings.toml`** stores each gesture as an optional key. A missing key
  means the default, so a file written by an older image keeps today's
  button, but for the baby monitor's hold in a group (ADR 0046).

## Consequences

- Owners who don't touch the settings get today's button, but for the
  baby monitor's hold on a satellite in standalone mode in a group.
- A Double press action costs every single press 0.4 s. A Hold action makes
  a press act at the release. The dashboard says both. The defaults cost
  nothing, but where Hold defaults to the baby monitor, a press acts at the
  release.
- A press's action depends on a setting that the device doesn't show.
  The docs describe the defaults, and Settings shows the current choice.
- goals.md wants everything in Home Assistant. The gesture actions are
  there. The prompt texts are not, because a prompt is a standalone feature
  and Home Assistant users have Nothing plus an automation.
- ADR 0046's baby monitor is a Hold action: "Baby monitor", the default for
  Hold on a satellite in standalone mode in a group, with its own rule that
  a hold while the monitor is on turns it off. The proto adds
  `BUTTON_ACTION_BABY_MONITOR`, allowed on Hold only.
- **Rejected: a request at press-down even with a Double press action.** A
  single press would keep its speed, but a double press would start a
  request and cancel it before its own action: a chime and a Listening ring
  for nothing. The owner chose the wait.
- **Rejected: Switch mode on any gesture.** A tap must not delete timers.
- **Rejected: actions for the volume buttons and Microphone off.** Their
  jobs are fixed, and Microphone off is a hardware switch on the Echo Dot
  (2nd gen) and the Echo (2nd gen).
