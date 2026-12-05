---
title: Use a satellite as a baby monitor
description: Turn on the baby monitor on the satellite in a child's room, and play that room on another satellite of the group.
---

A satellite in a child's room can be a baby monitor. Another satellite of its
[satellite group](/docs/satellite-groups/) plays what it hears. Someone in the
room turns it on, and you choose on the other satellite when to play the room.

> **Not a medical device.** Pinna's baby monitor isn't a certified or
> medical baby monitor, and it doesn't detect breathing or movement. Read
> [What it can't do](#what-it-cant-do) before you rely on it.

This page calls the satellite in the child's room the *room*, and the
satellite that plays it the *listener*.

## Before you begin

- Both satellites are in [standalone mode](/docs/standalone/), and both are
  members of the same [satellite group](/docs/satellite-groups/). A
  satellite in Home Assistant mode can be neither the room nor the listener.
- Name the room something easy to say, such as `Nursery`, on **System** on
  its dashboard; see [Name the device](/docs/settings/#name-the-device). You
  ask the listener for the room by that name.
- Put the two satellites out of earshot of each other. A listener that the
  room can hear plays the room back into it, which can howl.

## Turn the baby monitor on

At the room, hold the Action button for 2 seconds. A rising two-note tone says
that the baby monitor is on, and one dim blue light stays on at the front of
the ring.

Turn the microphones on first: while they are off, a hold flashes the ring
red and doesn't turn the baby monitor on.

In standalone mode in a satellite group, a hold turns the baby monitor on
unless you gave the hold another action. If you did, choose **Baby monitor**
for **Hold** under **Action button** on the room's **Voice & sound** page. See
[Choose what the Action button does](/docs/ring-and-buttons/#choose-what-the-action-button-does).

Only a person at the room can turn it on. There is no switch for it on the
dashboard, in Home Assistant or by voice.

While the baby monitor is on, the room takes no [calls](/docs/calls/) from
other satellites. A satellite that calls it hears that it is busy.

While a hold turns the baby monitor on, a short press of the Action button
still starts a request, but when you let go of the button, not when you
press it. A hold starts no request. See
[Buttons](/docs/ring-and-buttons/#buttons).

## Play the room

On the listener, ask, for example:

- "Play the nursery."
- "Play the nursery all the time."
- "Stop the baby monitor."

With two rooms on, name the one to play: without a name, the listener asks
which one.

Or use its dashboard:

1. Select **Assistant**, then **Baby monitor**.
2. Under **Play a room**, choose the **Room**. Only members whose baby monitor
   is on are listed.
3. Choose the **Mode**:
   - **On noise**, the default, plays the room only while it is loud: from
     a second before a sound until 5 seconds after it.
   - **Always** plays the room for as long as the listener plays it.
4. Select **Play**.

The listener says "Playing Nursery". The room shows the whole ring dim and
steady blue while its sound goes to the listener.

Both satellites stay Idle: the baby monitor doesn't change the phase, so an
automation that waits for Listening doesn't see it. Each satellite's
**Overview** shows a card instead: on the listener, the room it plays, with
**Stop**; on the room, that its baby monitor is on and who plays it, with
**Turn off**.

- **One room at a time.** Playing another room replaces the first, and the
  listener says so.
- **Not during a call.** A listener in a [call](/docs/calls/) doesn't play a
  room. The refusal reads "In a call. Hang up first, then play the room."
- **Up to 3 listeners** can play one room at the same time.
- **The volume** of the listener sets how loud the room plays. At volume 0
  the listener refuses to play a room. Replies and the listener's own
  requests play over the room, with the room quieter. Music on the listener
  gets quieter while the room plays.
- **The Action button and Cancel request don't stop it.** Stop it by voice,
  with **Stop** on the dashboard's **Overview** or **Baby monitor** page, or
  with **Stop playing baby monitor** in Home Assistant.
- **It keeps playing across a restart of the listener.** After the restart,
  it says "Playing Nursery again".

### Choose how loud a sound must be

In **On noise**, the room sends a sound that is louder than its quietest
moment of the last 10 seconds, by a margin that **Sensitivity** sets. A steady
sound, such as a white-noise machine, becomes the room's level within about
10 seconds and doesn't count. A cry keeps counting however long it lasts,
because the breaths in it keep the room's level down.

To change how loud a sound must be, open the dashboard of the room, select
**Assistant**, then **Baby monitor**, and choose **Sensitivity**: **Low**,
**Medium** (the default) or **High**. **High** sends quieter sounds.

## When the listener loses the room

The listener keeps checking the link to the room. The room tells it every
second that its microphones work.

- **The link breaks** when the room stops answering, restarts or leaves the
  group, or when its microphones stop delivering sound. The listener tries
  again after 1, 2 and 4 seconds, then every 5 seconds.
- **After 20 seconds without a working link**, the listener sounds an alarm
  tone, and its ring flashes red three times every 4 seconds. If its
  text-to-speech answers, it also says "Lost the connection to Nursery". When
  the room restarted, it says "Nursery's baby monitor turned off after a
  restart" instead: a restart turns the baby monitor off.
- **The alarm repeats every 2 minutes** while the link stays broken. When the
  link works again, the listener says "Connected to Nursery again".
- **The alarm tone needs nothing but the listener.** It sounds without Wi-Fi
  and without text-to-speech, and it plays at a minimum volume even when the
  listener's volume is low.

When someone at the room turns its microphones off, the listener says
"Nursery's microphones are off" once, and "Nursery's microphones are back on"
when they are. That isn't an alarm, and the baby monitor stays on.

## Turn the baby monitor off

Any of these turn it off:

- Hold the Action button on the room for 2 seconds again. A falling two-note
  tone says that it is off. This works with the microphones off too, and
  whatever action the hold has.
- On the room's dashboard, select **Turn off** on the **Overview** card, or
  select **Assistant**, then **Baby monitor**, then **Turn off**.
- On another member's dashboard, under **Other members** on the same page,
  select **Turn off** next to the room.
- In Home Assistant, press the room's **Turn off baby monitor** button.

The listener then says "Nursery's baby monitor was turned off" and stops
playing the room, without an alarm.

A restart, a power cut or a crash of the room turns its baby monitor off too.
Nothing turns it back on by itself: someone at the room holds the Action
button again. An update still installs while the baby monitor is on, or while
a satellite plays a room, but its restart waits until both have ended; see
[Update Pinna](/docs/update/).

## What the ring shows

| Where | What you see | Meaning |
| --- | --- | --- |
| Room | One dim blue light at the front | The baby monitor is on |
| Room | The whole ring dim and steady blue, without pulsing | The room's sound goes to a listener now |
| Listener | One dim blue light at the front | The listener plays a room |
| Listener | Red, three short flashes every 4 seconds | The link to the room is lost |

These patterns stay visible when **LED brightness** is 0, at a low
brightness. A request, an alarm and the red of the microphones off show over
them. See [Light ring](/docs/ring-and-buttons/#light-ring).

## What leaves the room

- The room's sound goes only to the satellites of the group that play it,
  over the members' [encrypted connection](/docs/satellite-groups/#how-the-members-talk).
  It doesn't go to Home Assistant, to the dashboard or to a browser.
- Neither satellite records or stores it, and the logs say only when the baby
  monitor was turned on and off, who played it and when the link broke.
- In **On noise**, nothing leaves the room while it is quiet, but the
  listener still gets the room's heartbeat every second.
- Anyone near a listener can ask it to play a room whose baby monitor is on.
  To keep a satellite from playing rooms by voice, open its dashboard, select
  **Assistant**, then **Tools**, and under **Pinna's tools**, select **Speech
  and messages**, then turn off **Baby monitor**. See
  [Choose what the brain may do](/docs/standalone/#choose-what-the-brain-may-do).
- A room with a dashboard password plays only to members that have one; see
  [Passwords between members](/docs/satellite-groups/#passwords-between-members).
- The room's sound travels uncompressed, at 16 kHz: each listener uses a
  little more than 256 kbit/s of your Wi-Fi while the room sends.

## What it can't do

- It doesn't detect breathing or movement, and in **On noise** it can miss a
  quiet sound. Use **Always** if you want to hear everything.
- If the listener itself loses power, nothing tells you. Keep it plugged in,
  and close enough to hear.
- A phone can't play a room, and neither can the dashboard. Only another
  satellite of the group can.
- A listener plays one room at a time.

## In Home Assistant

The room shows the **Baby monitor** binary sensor, the **Turn off baby
monitor** button and the **Baby monitor sensitivity** select. The listener
shows the **Baby monitor room** text sensor, the **Baby monitor link**
problem sensor and the **Stop playing baby monitor** button. Home Assistant
can't turn a baby monitor on. See [Entities](/docs/entities/).

## What's next

- [Satellite groups](/docs/satellite-groups/): add and remove members.
- [Light ring and buttons](/docs/ring-and-buttons/): everything else the ring
  shows.
