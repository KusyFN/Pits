---
title: Call another satellite
description: Ask a satellite to call another satellite of its group, so that the people at both talk until one of them hangs up.
---

A satellite in a [satellite group](/docs/satellite-groups/) can call another
member. You ask for the call by voice. The other satellite rings, and someone
there answers it with the Action button or the wake word. Then both satellites
send their microphones to each other, and both sides talk until one of them
hangs up.

Nothing answers a call by itself. A ring waits until someone at the satellite
answers it. The dashboard and Home Assistant can't answer, and they can't
start a call.

> **Echo.** The satellite's echo canceller has no suppressor yet, so the
> other side can hear its own voice coming back. See [Echo](#echo) before you
> rely on a call.

This page calls the satellite that starts a call the *caller*, and the
satellite that rings the *callee*.

## Before you begin

- Both satellites are in [standalone mode](/docs/standalone/), and both are
  members of the same [satellite group](/docs/satellite-groups/). A satellite
  in Home Assistant mode can neither call nor be called.
- The caller has a language model as its brain, and the other member shows on
  the caller's **Satellite group** page. An agent, such as Hermes or OpenClaw, can't start a call.
- The **Calls** switch is on at the callee, as it is by default. On the
  callee's own dashboard, select **Assistant**, then **Satellite group**. Under
  **From the group**, the switch is called **Calls**. In Home Assistant, it is
  the **Calls** switch of the satellite. It does nothing while the satellite is
  in Home Assistant mode, or while **Satellite group** is off.
- Name each satellite something easy to say, such as `Kitchen`. The brain
  calls each member by its name; see
  [Set up a satellite group](/docs/satellite-groups/#set-up-a-satellite-group).
- Keep the two satellites out of earshot of each other. Each microphone picks
  up the other satellite's voice, and with no suppressor yet, the echo is more
  noticeable when they are close.

## Call a satellite

On the caller, ask, for example:

- "Call the kitchen."
- "Call everyone."

The brain calls one satellite by its name, or every other satellite of the
group. It starts a call only when you ask for one. It tells you what each
satellite did: "Kitchen is ringing.", or why a satellite didn't ring, such as
"Kitchen is busy."

Once the brain has finished speaking, the caller plays a soft tone that
repeats until the callee answers. The caller's microphone opens when the call
connects and the brain's reply has ended. If the callee doesn't answer within
30 seconds, the caller says "Kitchen didn't answer." When you call everyone and
nobody answers, it says "Nobody answered."

**Call everyone** rings every other satellite of the group. The first one to
answer gets the call. The others stop ringing, and the caller hangs up on them.
This is a ring to a group, not a conference: a call is always between two
satellites.

## Answer or decline a call

The callee rings with two pulses, then a rest, as a phone rings. It says who
is calling and how to answer:

- For a call to that satellite alone: "Call from Kitchen. Press Action or say
  Alexa to answer." The wake word is the one that is active on that satellite.
- For a call to everyone: "Call from Kitchen. Press Action to answer." The
  wake word doesn't answer a ring to everyone, because the same word, said
  near a satellite that rings for someone else, would answer that ring too.

To answer, do one of these:

1. Press **Action**, the button with the dot. This works for every call.
2. Say the wake word, for a call to that satellite alone.

Both satellites play a short connect tone, and the ring changes to the call.
If you answer with the wake word, speak within 5 seconds. Otherwise the call
ends. See [How a call ends](#how-a-call-ends).

To decline a call, do one of these:

- Turn the microphones off with the **Microphone off** button. The satellite
  declines the call, and the caller's ringback stops.
- On the dashboard, select **Decline** on the **Overview** card. See
  [Dashboard and Home Assistant](#dashboard-and-home-assistant).
- Let it ring. After 30 seconds, the ring stops, and the caller says, for
  example, "Kitchen didn't answer."

A declined call is silent on the caller's side: its ringback stops, and
nothing is said.

## What the ring shows

| What you see | Meaning |
| --- | --- |
| Pink, two pulses, then a rest, repeating | Another satellite is calling this one. Press Action to answer |
| Pink, one segment turning slowly | This satellite is calling, and the other side is ringing. Press Action to hang up |
| Blue, the whole ring dim and steady, without pulsing | The call is connected, and this satellite's microphone is open to the other side. Press Action to hang up |

The pink is the call's own colour. It isn't the Listening colour, since the
microphone isn't open while a call rings. The blue of a connected call is the
same as the baby monitor's sending light.

The call's ring is the Listening colour, dimmed and steady. It replaces what
the ring shows while the satellite is Idle, such as a running timer's arc, a
notification, the light or the music. A request, an alarm, a reply or a volume
change shows over it, and the call's ring comes back afterwards.

A call doesn't change the satellite's phase. It stays Idle, so an automation
that waits for Listening doesn't see it.

## During a call

- Both sides talk at once. The other side's voice plays on this satellite,
  at its reply volume, and this satellite's microphone is sent to the other
  side.
- **Action** hangs up. The wake word does nothing during a call: the satellite
  logs the detection and starts no request.
- Turning the microphones off, on either side, hangs up the call.
- Music plays quieter under the call.
- A chime, a timer alarm and a reminder or alarm that comes due play over the
  call. The first press of **Action** stops the alarm or the reminder, and
  the next press hangs up the call.
- A group message waits until the call ends. The call's own sentences, such as
  "Kitchen dropped the call.", still play.
- A room doesn't play as a [baby monitor](/docs/baby-monitor/) during a call.
  The refusal reads "In a call. Hang up first, then play the room."
- An update that would restart the satellite waits until the call ends. See
  [Update Pinna](/docs/update/).
- A change that needs a press of **Action** at the device, such as a
  dashboard password, can't start during a call. The dashboard says "This
  satellite is in a call. Hang up first."

## How a call ends

A call ends when one of these happens. When a connected call ends, both
satellites play three falling notes.

- Someone presses **Action** on either side, or selects **Hang up** on the
  dashboard.
- Either side mutes its microphones, or turns off its **Calls** switch.
- A satellite leaves standalone mode or its group, or the other member is
  removed from the group.
- One side has no speech for 30 seconds.
- The call lasts 10 minutes.
- The callee answered with the wake word, and it doesn't speak within 5
  seconds.
- No audio arrives from the other side for 5 seconds. The satellite that
  noticed says "Kitchen dropped the call." Only that satellite says it.
- The satellite restarts.

When a ring runs out, the caller says "Kitchen didn't answer." When the
callee's ring runs out without an answer, the callee logs a missed call.
Nothing is shown on its ring for a missed call.

## When the brain can't call

The brain is told why, and it tells you. These are the reasons a satellite in
the group can give for not ringing:

| The brain says | What it means | What to do |
| --- | --- | --- |
| "Kitchen has Calls turned off." | The callee's **Calls** switch is off | Turn **Calls** on, on the callee |
| "Kitchen is muted." | The callee's microphones are off | Turn the microphones on at the callee, with its **Microphone off** button |
| "Kitchen is busy." | The callee is calling someone, ringing, in a call, running a request, ringing an alarm, a timer or a reminder, being calibrated, recording, enrolling a voice or waiting for a confirmation. It also refuses a call while its baby monitor is on or plays a room, or while it is already busy with other tool calls from the group | Wait, or turn off the baby monitor |
| "Kitchen is in Home Assistant mode, so it can't take calls.", or "Kitchen is in Home Assistant mode." | The callee is in Home Assistant mode | Switch the callee to standalone mode |
| "Kitchen has a dashboard password, and this satellite has none." | The callee has a dashboard password, and the caller doesn't | Set a dashboard password on the caller, as [Passwords between members](/docs/satellite-groups/#passwords-between-members) describes |
| "Kitchen can't be reached." | The group doesn't find the callee on the network, the callee's **Satellite group** is off, or the callee has no brain | Check that both satellites are on the network, that **Satellite group** is on at the callee, and that its brain is set up |

When the callee refuses, the first reason that applies is the one the caller
hears, in this order: a dashboard password the caller lacks, Home Assistant
mode, Calls off, muted, busy. A **Satellite group** that is off, or a callee
without a brain, reads as "can't be reached".

The caller can refuse too, before it rings anyone. It checks Home Assistant
mode, its satellite group, muted and busy, in that order. It says:

- "This satellite is in Home Assistant mode, so it can't call."
- "This satellite can't call: its satellite group is off, or nobody is there to
  call."
- "This satellite is muted."
- "This satellite is busy." It is busy while it rings an alarm, a timer or a
  reminder, is calibrated, records, enrolls a voice, waits for a confirmation,
  or has its baby monitor on or plays a room. A request that starts the call doesn't make it
  busy.

When two satellites call each other at the same moment, each refuses the
other's ring as busy. Either person can try again.

## Privacy

- **What is sent.** During a connected call, each satellite sends its
  microphone to the other as uncompressed 16 kHz mono sound. It goes only to
  the satellite in the call, over the group's encrypted connection. See
  [How the members talk](/docs/satellite-groups/#how-the-members-talk).
- **Who hears it.** Nothing else hears a call. Home Assistant, the dashboard,
  the brain and any online service don't get the sound. A satellite takes
  calls only from members of its group, over connections checked by their
  keys.
- **Nothing records it.** Neither satellite records or stores the call. The
  logs say how a call ended, how long it lasted and how many pieces of sound
  were dropped. They don't say what was said.
- **When the microphone is open.** A caller's microphone opens when the call
  connects. A callee's microphone opens only when someone at the callee answers
  it. The ring shows the blue light while a microphone is open to the other
  side. A short signal, such as the volume arc, can cover it for a moment.
- **Nobody answers by itself.** The dashboard, Home Assistant and the control
  API can't answer a call, so a ring always waits for someone at the
  satellite.

## Troubleshooting

- **The caller says the satellite is busy, or doesn't ring.** Check the
  reasons in [When the brain can't call](#when-the-brain-cant-call). A
  baby monitor that is on, or a timer or an alarm that rings, makes a satellite
  busy.
- **The callee doesn't ring.** Check that **Calls** is on there, that the
  callee is in standalone mode, and that its **Satellite group** switch is on.
  The dashboard of the callee shows the call's ring on its **Overview**.
- **The call ends after I answer with the wake word.** A call answered with the
  wake word ends when nobody speaks at the callee within 5 seconds. Speak right
  after you answer.
- **The call is quiet.** The call plays at the reply volume. Set the
  [reply volume](/docs/audio/#volume) higher on the satellite you are at.
- **I hear my own voice back.** The echo canceller removes most of the echo,
  not all of it. See [Echo](#echo).
- **The call dropped on its own.** Check the Wi-Fi of both satellites. The call
  ends when no audio arrives for 5 seconds, and the satellite that noticed says
  "dropped the call."

## Echo

The satellite's echo canceller removes most of the sound of its own speaker
from its microphone, but not all of it. It has no suppressor yet. What the
canceller leaves stays in the sound, and the other side hears it as an echo of
its own voice. This can happen at any time during a call, whenever the other
side's voice plays.

**Planned:** a suppressor that lowers the sound from a satellite's microphone
while the other side's voice plays. It isn't built yet. Whether two people can
talk at once without an echo, or whether a call has to take turns, is measured
on the devices before a release.

## Dashboard and Home Assistant

- On the dashboard of a satellite that rings, calls or is in a call, the
  **Overview** shows a card: "Call from Kitchen" while it rings, "Calling
  Kitchen" while it calls, "Calling every member" when it calls everyone and
  nobody has answered, and "In a call with Kitchen" once the call connects.
  The card shows how long it has rung, or how long the call has been
  connected. **Decline** works while it rings, and **Hang up** at other
  times. The card has no **Answer** button: answering opens the satellite's
  microphone, so someone at the satellite must do it.
- When a call ends, the card stays for 10 seconds and says why, for example
  "Nobody answered within 30 seconds." or, when the member refused the call,
  the same sentence the satellite says, such as "Kitchen is busy."
- While the dashboard can't reach the satellite, the card stays with its
  button off, and says that the call may have ended.
- The **Calls** switch is on the **Satellite group** page of each satellite's
  own dashboard, under **From the group**, and in Home Assistant. Turning it
  off ends a call that is under way.
- Home Assistant gets no button to start or answer a call. See
  [Home Assistant entities](/docs/entities/).

## What's next

- [Satellite groups](/docs/satellite-groups/): add and remove members.
- [Use a satellite as a baby monitor](/docs/baby-monitor/): play the room of
  another member.
- [Light ring and buttons](/docs/ring-and-buttons/): everything else the ring
  shows.
- [Status](/docs/status/#known-gaps): what isn't ready yet.
