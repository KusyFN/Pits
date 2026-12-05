---
title: Light ring and buttons
description: What each colour and animation of the light ring means, and what the buttons and the microphone switch do.
---

The device has no screen. The light ring shows what it is doing, and the
buttons on top control it: four on the Echo Dot (2nd gen) and the Echo
(2nd gen), three and a switch on the Echo Dot (5th gen). This page describes
both. On the Echo Dot (5th gen), the 12 LEDs of the ring are under the edge of
its sphere and light the surface it stands on; the animations are the same.

## Light ring

### While the device starts

| What you see | Meaning |
| --- | --- |
| A blue arc that grows clockwise from the Action button | Pinna is starting. The arc grows with each step: the storage, the root filesystem, the system, USB, the Wi-Fi driver, `pinnad` |
| The whole ring fills, then fades out | Pinna started and passed its health check |
| Green, slowly getting brighter and dimmer, or steady | Pinna is in rescue mode: it couldn't start. See [Rescue mode](/docs/recovery/#rescue-mode) |
| White, flashing a few times, then a pause, repeating | A start-up step didn't finish in time. Count the flashes: 4 is USB, 5 the Wi-Fi driver, 6 `pinnad`; 1 to 3 belong to rescue mode, where the page names them. The flashes stay while the device is idle, until the next restart |

If a step flashes, the device keeps running — nothing restarts itself. The
number says what to look at first; [Troubleshooting](/docs/troubleshooting/)
has the next steps.

### Once Pinna runs

The ring shows one state at a time. When two states apply, the higher one in
this table wins:

| What you see | Meaning |
| --- | --- |
| A white light that circles slowly, one turn every 3 seconds | The dashboard asks you to confirm a change at the device. Press the Action button to confirm; see [Confirm a change at the device](#confirm-a-change-at-the-device). It shows above every other state, the red of the muted microphones included, for up to 60 seconds |
| A blue light that circles slowly, one turn every 3 seconds | The dashboard asks to [record what the satellite hears](/docs/troubleshooting/#record-what-the-satellite-hears). Press the Action button to start the recording, or to enroll a voice, only if you asked for it. It shows like the white light, for up to 60 seconds |
| Solid red | The microphones are off |
| Amber, pulsing twice a second | A timer has finished, or a [reminder or alarm](/docs/reminders/) rings. Say the wake word or press the Action button to stop it |
| Blue, with a brighter part pointing at you | The device is listening to you. When it can't tell where you are, for example before you speak or in a noisy room, the whole ring slowly gets brighter and dimmer instead. You can turn the pointing off with the **Listening direction** switch, on the dashboard under **Voice & sound > Ring** or in Home Assistant |
| A violet light that runs around the ring | Your request is being answered: by Home Assistant, or in standalone mode by your services |
| Cyan, brighter as the voice gets louder | The device is speaking a reply or an announcement |
| A green arc | Wake word calibration runs. The arc shows the sensitivity, and the volume buttons tune it. It shows in place of a running timer's arc, a notification, the light and the music. See [Calibrate at the device](/docs/wake-words/#calibrate-at-the-device) |
| Two blue lights that turn slowly around the ring | The Bluetooth pairing window is open: a phone nearby can pair now. It shows in place of a running timer's arc, a notification, the light and the music. See [Pair a phone](/docs/bluetooth/#pair-a-phone) |
| Red, three short flashes every 4 seconds | The satellite plays a room as a baby monitor and has lost the link to it. See [When the listener loses the room](/docs/baby-monitor/#when-the-listener-loses-the-room). It shows in place of a running timer's arc, a notification, the light and the music |
| Blue, the whole ring dim and steady, without pulsing | The [baby monitor](/docs/baby-monitor/) is on, and the room's sound goes to another satellite now. It shows in place of a running timer's arc, a notification, the light and the music |
| Pink, two pulses, then a rest | Another satellite of the group is calling this one. Press Action to answer, or say the wake word when the call is to this satellite alone. It shows in place of a running timer's arc, a notification and the music. See [Call another satellite](/docs/calls/) |
| Pink, one segment turning slowly | This satellite is calling, and the other side is ringing. Press Action to hang up |
| Blue, the whole ring dim and steady, without pulsing | A [call](/docs/calls/) is connected, and this satellite's microphone is open to the other side. Press Action to hang up |
| An amber arc | A timer is running. The arc shows how much time is left |
| Yellow, the whole ring slowly getting brighter and dimmer | A notification is waiting. See [Notifications](#notifications) |
| Coloured lights that move with the music, the same on the left and the right: bass at the front, treble at the back | The media player is playing |
| A white arc at the front, slowly getting brighter and dimmer | The device has no saved Wi-Fi network and runs its setup hotspot. Join **Pinna setup** from your phone; see [Over the setup hotspot](/docs/flash/#over-the-setup-hotspot) |
| One dim blue light at the front | The [baby monitor](/docs/baby-monitor/) is on, or the satellite plays another satellite's room. It shows over a running timer's arc, a notification, the light and the music |
| Off | The device is idle |

Short signals appear on top of these states:

| What you see | Meaning |
| --- | --- |
| Red, flashing three times | Something went wrong: Home Assistant isn't connected, refused the request or didn't answer it; in standalone mode, a service failed or the device heard no speech; the microphones are off when you press the Action button to start a request; the action you [chose for the Action button](#choose-what-the-action-button-does) can't run; or a calibration +/− press changed nothing. See [The ring flashes red three times](/docs/troubleshooting/#the-ring-flashes-red-three-times) |
| Green, one flash | The wake word was heard while calibration runs. No request starts |
| A light blue arc, for 1.5 seconds | The volume changed. The arc shows the new level |

### Use the ring as a light

The ring is also a light: **Light**, under **Voice & sound > Ring** on the
[dashboard](/docs/dashboard/), and **LED ring** in Home Assistant. You can set
its colour, its brightness and one of three effects. On the dashboard,
**Colour**, **Light brightness** and **Effect** appear once **Light** is on:

- **Solid**: steady light.
- **Pulse**: slowly getting brighter and dimmer.
- **Flash**: on and off, every half second.

The light shows only while the device is idle. When the device listens, works
on a request or speaks, the ring shows that state, and the light comes back
afterwards. While a timer runs or a notification is waiting, the ring shows
that instead of the light. The light takes the place of the music lights. It
goes off when the device restarts.

**Brightness** on the dashboard, **LED brightness** in Home Assistant, sets
the brightness of the whole ring, including the states above. The light's own
brightness works within it.

### Notifications

The ring can tell you that something happened. While a notification is
waiting and the device is idle, the whole ring slowly gets brighter and dimmer
in yellow.

Home Assistant's **Notification** switch controls them, in either mode. Turn
it on from an automation, for example when the washing machine finishes. In
standalone mode, a [missed reminder](/docs/reminders/#when-you-miss-one) also
shows the notification, without Home Assistant. Press the Action button to
hear the missed reminders; a second press clears Home Assistant's
notification, if one is waiting. The rest of this section is about Home
Assistant's notification. The notification
stays until one of these clears it:

- You press the Action button while the ring shows the notification. This
  press doesn't start a request: the ring flashes once and goes out. If you
  set up the read-out in step 4 below, the device reads the message. Press
  again after it finishes to talk. The Action button's `press` event still
  fires.
- You select **Clear** on the [dashboard](/docs/dashboard/).
- Home Assistant turns the switch off.

When you clear it with the Action button or on the dashboard, the
**Notification** event fires with the type `cleared`, so an automation can
tell you what the notification was. When Home Assistant turns the switch off,
the event doesn't fire.

The notification doesn't show while the microphones are off, while a timer
alarm rings, while the device listens, works on a request or speaks, or while
a timer runs. It comes back afterwards. While the ring shows something else,
the Action button does what it normally does. A waiting notification survives
a restart of the device.

#### Hear what the notification was

The switch only says that something happened. To keep the message, store it
in a Home Assistant helper.

The examples use the entity IDs of a device named **Echo Dot**, such as
`switch.echo_dot_notification`. To find your device's entity IDs, go to
**Settings > Devices & services > ESPHome** and select the device. To add an
automation, go to **Settings > Automations & scenes > Create automation >
Create new automation**, open the menu, select **Edit in YAML**, and paste it.

1. Go to **Settings > Devices & services > Helpers > Create helper > Text**.
   Name it `Pinna notification`. Under **More options**, set **Maximum
   length** to 255.

2. Add these two actions to the `actions:` of the automation that tells you
   the washing machine is done. They add the message to the helper, or start
   a new message if no notification is waiting, and turn the switch on:

   ```yaml
   - action: input_text.set_value
     target:
       entity_id: input_text.pinna_notification
     data:
       value: >-
         {% set old = states('input_text.pinna_notification')
            if is_state('switch.echo_dot_notification', 'on')
               and has_value('input_text.pinna_notification') else '' %}
         {% set max = state_attr('input_text.pinna_notification', 'max') | int(100) %}
         {{ ((old ~ ' The washing machine is done.') | trim)[-max:] }}
   - action: switch.turn_on
     target:
       entity_id: switch.echo_dot_notification
   ```

3. Add an automation that answers "Alexa, what are my notifications?" and
   clears them:

   ```yaml
   alias: Read Pinna notifications
   triggers:
     - trigger: conversation
       command:
         - "what are my notifications"
         - "read my notifications"
   actions:
     - variables:
         message: >-
           {{ states('input_text.pinna_notification')
              if is_state('switch.echo_dot_notification', 'on')
                 and has_value('input_text.pinna_notification') else '' }}
     - set_conversation_response: "{{ message or 'You have no notifications.' }}"
     - action: switch.turn_off
       target:
         entity_id: switch.echo_dot_notification
     - action: input_text.set_value
       target:
         entity_id: input_text.pinna_notification
       data:
         value: ""
   ```

   Home Assistant matches these sentences itself. If your voice assistant
   uses an AI conversation agent, turn on **Prefer handling commands
   locally** for it.

4. Add an automation that reads the message when you clear the notification
   with the Action button or on the dashboard:

   ```yaml
   alias: Read a Pinna notification when it's cleared
   triggers:
     - trigger: state
       entity_id: event.echo_dot_notification
       not_from: unavailable
       not_to: unavailable
   conditions:
     - condition: template
       value_template: >-
         {{ trigger.to_state.attributes.event_type == 'cleared'
            and has_value('input_text.pinna_notification')
            and states('input_text.pinna_notification') != '' }}
   actions:
     - action: assist_satellite.announce
       target:
         entity_id: assist_satellite.echo_dot_assist_satellite
       data:
         message: "{{ states('input_text.pinna_notification') }}"
     - action: input_text.set_value
       target:
         entity_id: input_text.pinna_notification
       data:
         value: ""
   ```

If Home Assistant isn't connected when you clear a notification on the device,
Home Assistant sees the switch turn off but gets no `cleared` event, and
nothing is read out. The next notification starts a new message.

With more than one device, change the automations so that clearing the
notification on one device clears it on all of them:

- In steps 2 and 3, list every device's switch under `entity_id`.
- Replace step 4 with this version. It listens to every device's event, reads
  the message on the device that was cleared, and turns every switch off. The
  example has two devices, named **Echo Dot** and **Kitchen Dot**:

  ```yaml
  alias: Read a Pinna notification when it's cleared
  triggers:
    - trigger: state
      entity_id:
        - event.echo_dot_notification
        - event.kitchen_dot_notification
      not_from: unavailable
      not_to: unavailable
  conditions:
    - condition: template
      value_template: >-
        {{ trigger.to_state.attributes.event_type == 'cleared'
           and has_value('input_text.pinna_notification')
           and states('input_text.pinna_notification') != '' }}
  actions:
    - action: assist_satellite.announce
      target:
        entity_id: >-
          {{ device_entities(device_id(trigger.entity_id))
             | select('match', 'assist_satellite') | first }}
      data:
        message: "{{ states('input_text.pinna_notification') }}"
    - action: switch.turn_off
      target:
        entity_id:
          - switch.echo_dot_notification
          - switch.kitchen_dot_notification
    - action: input_text.set_value
      target:
        entity_id: input_text.pinna_notification
      data:
        value: ""
  ```

## Buttons

On the Echo Dot (2nd gen) and the Echo (2nd gen), seen from above with the
front of the device towards you, the buttons are:

- **Action** (a dot), at the back
- **Volume down** (−), on the right
- **Microphone off** (a crossed-out microphone), at the front
- **Volume up** (+), on the left

The Echo Dot (5th gen) has an Action button, a Volume up button and a Volume
down button, which work as the table below says, and a microphone switch in
place of the **Microphone off** button. Pinna reads the switch's position; see
[Microphone off](#microphone-off).

| Button | Press | Hold |
| --- | --- | --- |
| Action | While the device listens or answers, cancels the request. While it speaks an announcement, stops it. While a timer, a reminder or an alarm rings, stops it. While a [call](/docs/calls/) rings, answers it; while the device calls or is in a call, hangs up. While calibration runs, ends it. While a voice is enrolled, ends the enrollment. While the ring shows a notification, says the missed reminders, if there are any, and otherwise clears the notification. While the ring circles white or blue, confirms a [change at the device](#confirm-a-change-at-the-device) or a recording and does nothing else. Otherwise, starts a request without the wake word, or does what you [chose for a press](#choose-what-the-action-button-does) | What you [chose for a hold](#choose-what-the-action-button-does). Until you choose, it turns the [baby monitor](/docs/baby-monitor/) on or off in standalone mode in a satellite group, and does nothing elsewhere. While the baby monitor is on, a hold turns it off whatever you chose, in either mode. Sends a `long_press` event to Home Assistant after 2 seconds |
| Volume up | Raises the volume by 5. While calibration runs, raises the wake word sensitivity to catch the strongest near miss heard in the last 15 seconds instead | Keeps raising the volume |
| Volume down | Lowers the volume by 5. While calibration runs, lowers the wake word sensitivity to ignore the last wake instead | Keeps lowering the volume |
| Microphone off | Turns the microphones off or on. The Echo Dot (5th gen) has a switch instead of a press | Nothing |

If you use Home Assistant, every press also sends it an event, so you can use
the buttons in automations. While calibration runs, the volume buttons tune the
sensitivity instead and don't send theirs. See
[Home Assistant entities](/docs/entities/#events).

### Choose what the Action button does

A press of the **Action** button first acts on what the ring shows, as the
table above says. When the ring shows nothing for it to stop, clear or
confirm, the press starts a request. A double press does nothing on the
satellite. A hold turns the [baby monitor](/docs/baby-monitor/) on and off
in standalone mode in a satellite group, and does nothing elsewhere. You can
give each of the three gestures another action.

1. Open the dashboard and go to **Voice & sound**.
2. Under **Action button**, choose an action for **Press**, **Double press**
   or **Hold**.
3. For **Ask a question**, type the question in the **Question** field that
   appears under the row, and select **Save**.

Home Assistant has the same choices in the **Action press**, **Action double
press** and **Action hold** selects. Questions for **Ask a question** are
typed on the dashboard only.

| Action | What it does |
| --- | --- |
| Nothing | Nothing on the satellite. Home Assistant still gets the event, so an automation can act on it |
| Start a request | Starts a request without the wake word. While the microphones are off, the ring flashes red. This is what a press does until you change it |
| Play or pause | Pauses the music that plays, or plays the music that is paused, as **Pause** and **Play** on the Home Assistant media player do, in either mode. Music from a URL and [Sendspin](/docs/sendspin/) pause and play again. [AirPlay](/docs/airplay/) and [Bluetooth](/docs/bluetooth/) music stops on the satellite, but the phone keeps playing: start it again on the phone. With nothing playing or paused, the ring flashes red |
| Mute microphones | Turns the microphones off, or on again, like the **Microphones** switch on the dashboard. It can't turn them on while the **Microphone off** button or the microphone switch has them off: the ring flashes red |
| Switch mode | **Hold** only. Switches between Home Assistant mode and [standalone mode](/docs/standalone/), then says the new mode. While a timer is set, it doesn't switch, because the switch would delete the timer: the ring flashes red. It also flashes red when standalone mode isn't set up |
| Ask a question | In [standalone mode](/docs/standalone/), asks the question you typed and speaks the reply, without listening first. The brain answers it as it answers a spoken request, with the same tools. The dashboard offers it only in standalone mode. In Home Assistant mode, it does nothing |
| Baby monitor | **Hold** only. Turns the [baby monitor](/docs/baby-monitor/) on, or off while it is on. It turns on only in standalone mode, in a satellite group, with the microphones on: otherwise the ring flashes red. This is what a hold does in standalone mode in a satellite group until you change it. The dashboard offers it only in standalone mode |

Other gestures change when a single press acts:

- With an action for **Double press**, a single press waits 0.4 seconds for
  a second press before it acts.
- With an action for **Hold**, a single press acts when you let go of the
  button. A hold runs its action after 2 seconds, while you still hold the
  button.

When a press stops, clears, confirms or answers something, or hangs up a call,
its second press and its hold run no action. If the wake word, a timer alarm, an announcement or
anything else that a press acts on starts while a press waits, the press does
nothing.

Home Assistant gets the `press`, `double_press` and `long_press` events
whatever the actions are. See [Home Assistant entities](/docs/entities/#events).

### Confirm a change at the device

Some changes to the [dashboard password](/docs/dashboard/#who-can-use-the-dashboard)
need someone at the device: setting the first password, and setting or
removing it without the current one. The dashboard then says "Press the Action
button (the one with the dot) on the satellite", and for up to 60 seconds the
ring shows a white light that
circles slowly, one turn every 3 seconds. It shows above the red of the muted
microphones, and the press works while they are off.

While the white light circles, the **Action** button only confirms. It doesn't
start a request, stop a timer alarm, clear a notification or send an event to
Home Assistant. Press it only if you started the change yourself: anyone on
your network can make the ring circle, and a press from you is what lets
their change through. If nobody presses it, the light goes out after 60
seconds and nothing changes. The ring also stops at once when the confirmation
is canceled: with **Cancel** in the dashboard that asked, or with **Stop it**
on **Overview** in any signed-in browser. A new confirmation can start a minute
after the last one was pressed or ran out, and 10 seconds after one was
canceled. No confirmation starts while the satellite rings for a [call](/docs/calls/) or is in one.

### Microphone off

When the microphones are off, the ring is solid red and Pinna ignores all
audio from the microphones: it doesn't listen for the wake word, and a request
that is running stops.

The Echo Dot (2nd gen) and the Echo (2nd gen) have a hardware switch behind
the **Microphone off** button. The Echo Dot (5th gen) has a microphone switch
too. It turns the microphones off, and Pinna follows
it. You can also turn the microphones off with the **Microphones**
switch on the [dashboard](/docs/dashboard/), under **Voice & sound** or on
**Overview**, or with the **Microphone mute** switch in Home Assistant. The
microphones are off when either the button or the software setting says so.

In [standalone mode](/docs/standalone/), when you ask by voice to mute the
microphones, or an agent mutes them through Pinna's MCP address, Pinna turns
them off the way the **Microphone off** button does. One press of the button
turns them back on; the dashboard and Home Assistant can't. In Home Assistant
mode, a mute through Home Assistant uses its **Microphone mute** switch, as the
dashboard does.

If you turned the microphones off on the dashboard or in Home Assistant, press
**Microphone off** until the ring is no longer red. That takes one or two
presses, and the press that turns them on also clears that mute.

On the Echo Dot (5th gen), the microphone control is a switch, not a button
you press, and Pinna reads the position of the switch. Put the switch in the
position that turns the microphones on to turn them on again, wherever the
mute started. A mute made only on the dashboard or in Home Assistant can also
be turned off there. The ring is red while the microphones are off.

## What's next

- Change the volume and the wake words on the [dashboard](/docs/dashboard/),
  under **Voice & sound**, and the ring brightness under **Voice & sound > Ring**.
- See all entities in [Home Assistant entities](/docs/entities/).
