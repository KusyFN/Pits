---
title: Satellite groups
description: Put satellites in a group, so that they pass messages to each other and act on each other.
---

Satellites in one group pass messages to each other, such as "tell the
kitchen that dinner is ready", and act on each other, such as "turn the
kitchen down". You talk to a satellite in standalone mode. The satellites it
reaches can be in standalone mode or in Home Assistant mode.

## Set up a satellite group

Before you begin:

- The satellites are on the same subnet. The search doesn't find a satellite
  on another subnet or VLAN, even if your router passes mDNS between them.
- The satellite you talk to is in standalone mode, with a language model as
  its brain. An agent such as Hermes or OpenClaw gets no device tools, so it
  can't send messages or act on another satellite.
- Each satellite that should take messages has text-to-speech that has
  passed its check, under **Assistant > Services**, in either mode. A
  satellite in Home Assistant mode speaks messages with that service, not
  with Home Assistant's voice.

1. Name each satellite something easy to say, such as `Kitchen`, on
   **System** on its dashboard; see
   [Name the device](/docs/settings/#name-the-device). The brain calls each
   member by its name, so two members can't share a name, and none can be
   called "all".
2. On the dashboard of each satellite, select **Assistant > Satellite
   group**, and turn on **Satellite group**. A satellite takes part
   only once its own switch is on.
3. Wait about a minute. The other satellites see the switch after their next
   search, which runs once a minute. Until then, they show this one as
   **Satellite group is off there**.
4. On one of them, under **Other satellites**, select **Add** next to another
   satellite. This starts a group of the two. Adding takes up to 15 seconds,
   and **Members** then lists both.
5. To add another satellite, select **Add** next to it on the dashboard of any
   member.

**Other satellites** lists the satellites outside the group that the search
found, and what each one offers:

- **Add**: its **Satellite group** switch is on and it is in no group.
- **In another group**: it belongs to another group. To move it to this one,
  turn its switch off and on again on its dashboard, which takes it out of
  that group.
- **Satellite group is off there**: on its dashboard, turn on **Satellite
  group**. If you just turned it on, wait about a minute.
- **Update Pinna there**: its Pinna is older than this version, and it can't
  take part until it is [updated](/docs/update/).

A satellite that runs an older Pinna is never sent a message or a tool call,
and can't be added.

A group you set up before this version keeps working once every member is
updated: you don't need to add them again. The members move to the
encrypted connection by themselves, about a minute after the last one is
updated. Until then, a member that is updated and one that isn't can't reach
each other.

The list says when a name is refused: rename that satellite first, on
**System** on its dashboard. A satellite that still has the name Pinna gave
it, such as `Echo Dot 2a914e`, can be added, but the name is hard to say:
[name it](/docs/settings/#name-the-device) first. **Open its dashboard**
opens that satellite's dashboard in a new tab.

If you rename a member, the other members use the new name after their next
search, within about a minute. Names are checked only when a satellite is
added: if a rename gives two members the same name, the brain can't use that
name until you rename one of them.

**Members** lists the satellites of the group by name, with this satellite
marked, and for each other one its mode and when it was last seen. To take a
member out, select **Remove** and confirm. Every member is told, the one
removed too, and a group left with one member ends. The satellite removed can
be added again after the next search, within about a minute.

To take a satellite out from its own dashboard, turn off its **Satellite
group** switch: it tells the other members, and drops the messages it holds.
To join again, turn the switch back on, wait about a minute, then select
**Add** next to this satellite on a member's dashboard. If the group had two
members, it ended when this one left: **Add** on the other satellite's
dashboard starts a new group of the two.

A member that was reset, or that left without the other members hearing it,
stays under **Members** as **Left the group**, or as **In another group** once
it has joined another one. You can remove it. **Add again** shows next to it
while its **Satellite group** switch is on and it is in no group. A member in
another group can't be added again until its switch has been turned off and
on again on its dashboard.

## Add a satellite that has a dashboard password

With a [dashboard password](/docs/dashboard/) set, the **Satellite group**
switch alone doesn't let another satellite add this one. Without a password,
the switch is all it takes. With one, a satellite takes an **Add** only in the
10 minutes after you allow it:

1. On the dashboard of the satellite that you want to add, sign in. Select
   **Assistant > Satellite group**. With the switch on and the
   satellite in no group, select **Allow adding to a group**. The page shows
   how much of the 10 minutes is left.
2. Within that time, on the dashboard of a member, or of the satellite that starts the group when
   neither is in a group yet, select **Add** next to it,
   as in [Set up a satellite group](#set-up-a-satellite-group). If the time
   passes first, **Add** says that the satellite has a password. Select
   **Allow adding to a group** again.

A password on the satellite that adds changes nothing for the one added.

## Passwords between members

Members tell each other whether they have a dashboard password. **Members**
shows **No password** next to a member that has none.

A satellite with a password refuses messages and tool calls from a member
without one. Otherwise someone on your network could reach a protected
satellite through an unprotected member. The brain of the member that sent
them says why, with the name of the satellite that refused, such as "Kitchen
has a dashboard password and this satellite doesn't. Set one on this
satellite first." Set a password on the satellite that sends. A member that
runs an older Pinna can't say that it has a password, so it counts as a
member without one.

## How the members talk

Members call each other over an encrypted connection on TCP port 6054, so
a message, a tool call and its result, and the member list don't cross your
network readable. Each satellite has its own key. A member calls the others
only with the key its entry in the member list holds, and a call with
another key is refused.

When a satellite is added, the one that adds it takes the new satellite's
key from the first connection it makes to it. Someone who can intercept that
first connection can take the key. Adding a satellite on your own network
doesn't need anything else from you.

Wake word claims (see [One answer to the wake word](#one-answer-to-the-wake-word))
travel on UDP port 6054, encrypted with the group's key. A claim says which
wake word a satellite heard, how loud and how sure it was, and whether it
was busy.

The group's key doesn't change. A member that you removed still holds it.
Once the other members hear of the removal, the removed satellite can't call
them, but it can still send claims, and so keep another satellite from
answering a wake word. To shut it out completely, turn off **Satellite
group** on every member so that the group ends, and set it up again.

## Pass messages between satellites

You can ask a satellite in standalone mode to pass a message to another, such as "tell the kitchen that dinner is ready". The
satellite in the kitchen says "Message from Hall: dinner is ready." in its
own voice. The opening is in the receiving satellite's **Language**, under
**Conversation**. With no **Language** set, or one that Pinna has no wording
for, it is in English.

## Call another satellite

A satellite in standalone mode can call another member, such as "call the
kitchen". The people at both satellites talk until one of them hangs up. The
callee answers with the Action button, or with the wake word when the call is
to it alone. See [Call another satellite](/docs/calls/).

To stop a satellite from taking calls, select **Assistant > Satellite group**
on its dashboard, and under **From the group**, turn off **Calls**. **From the
group** shows while **Satellite group** is on.

## Use a satellite as a baby monitor

A satellite in a child's room can be a baby monitor that another member
plays. Someone at the room turns it on with the Action button. See
[Use a satellite as a baby monitor](/docs/baby-monitor/).

## One answer to the wake word

When several satellites of a group hear the same wake word, only one answers
it: the one that heard it loudest. A satellite that is busy (Thinking or
Speaking, or saying a message) counts as a little louder, so you can
interrupt it from a bit further away. Each satellite that hears the word
tells the others how loud it was, and waits a fifth of a second for theirs.
A satellite that hears a louder one, during that wait or up to a second
before, lights its ring for the wait, then turns the ring off, makes no
sound and starts no request. The answering satellite shows its ring and
answers as it does without a group. The Overview of the satellite that
stood down names the one that answered.

A satellite whose alarm rings, or whose sensitivity is being tuned, still
stops its alarm or counts the word, whichever satellite answers. A muted
satellite takes no part.

You can't choose which satellite answers. Turn this off on a satellite with
**Answer once in the group**, on its **Satellite group** page. While it's
off, that satellite sends no claims and ignores the others', so it answers
every word it hears, as it did before, and the others no longer wait for
it.

A claim that doesn't reach another satellite in time is lost, and then both
satellites answer. The satellites don't wait for a claim that never comes.
Satellites only hear each other's claims on the same network.

### How messages play

- The brain gets the `send_message` tool once it has heard from another
  satellite of the group. It sends a message to one satellite by its name, or
  to all of them, and tells you what each one did: it played the message, it
  holds it, it refused it and why, or it couldn't be reached.
- A satellite says a message at once when it is idle or plays only music,
  which gets quieter under it. While it answers a request or listens for a
  follow-up, plays something else, rings an alarm or runs a calibration, is
  ringing, calling or in a [call](/docs/calls/), or while its microphones are
  off, it holds the message. Held messages play by
  themselves, oldest first, once it is idle and its microphones are on.
- A satellite holds at most 5 messages, each for 12 hours at most. It forgets
  them when it restarts and when its **Satellite group** switch is turned
  off. A satellite removed from its
  group, or whose group ended, keeps them and plays them. The dashboard's
  **Overview** shows how many it holds, such as "2 messages held". While the
  microphones are off, it adds that they play once the microphones are on.
- The wake word stops a message, which plays again later. The Action button
  stops it for good.
- A satellite in Home Assistant mode takes messages too, and holds them
  while it answers a request for Home Assistant. It sends none: Home
  Assistant answers what you ask it.
- To stop a satellite from taking messages, select **Assistant > Satellite
  group** on its dashboard, and under **From the group**, turn off **Group messages**.
  **From the group** shows while **Satellite group** is on. Home Assistant
  has a switch of the same name. Messages the satellite already holds still
  play.

  Pinna has no schedule for this. To turn messages off at night, create an
  automation in Home Assistant under **Settings > Automations & scenes >
  Automations**, and enter it with **Edit in YAML**. Replace the entity ID
  with your satellite's **Group messages** switch, which keeps the name the
  satellite had when you added it to Home Assistant.

  ```yaml
  alias: No group messages in the bedroom at night
  triggers:
    - trigger: time
      at: "22:00:00"
  actions:
    - action: switch.turn_off
      target:
        entity_id: switch.bedroom_group_messages
  ```

  A second automation with `switch.turn_on` turns them back on in the
  morning.

## Control another satellite

In a satellite group, you can ask one satellite to act on another by its name,
such as "turn the kitchen down" or "set a 10 minute timer in the office". The
satellites must be in one group; see
[Set up a satellite group](#set-up-a-satellite-group).

- Once it has heard from another satellite of the group, the brain can
  name it for these tools: the volume and the reply volume, the ring light,
  playing a stream, pausing, resuming and stopping music and radio, playing
  and listing radio stations, and setting, listing and cancelling timers. It
  can also stop another satellite's request, its ringing alarm, or a message
  or `speak` that it is saying (`cancel_request`). A message stopped this way
  doesn't play again. Without a name, a tool acts on the satellite you are
  talking to.
- A timer set on another satellite rings there, and that satellite lists and
  cancels it. A satellite in Home Assistant mode refuses timers from the
  group: Home Assistant sets its timers.
- Radio stations are the other satellite's own: it plays a station from its
  own list.
- The other satellite runs the tool as if an MCP client had called it: its
  own tool switches apply, and it is busy while it runs two tool calls
  already. A tool switched off on the satellite you are talking to isn't
  offered for any satellite.
- The brain says when another satellite can't do it: the search doesn't find
  it, it doesn't answer within 9.5 seconds (what it was asked may still
  happen), or it refused, such as a timer on a satellite in Home Assistant
  mode.
- To stop the others from acting on a satellite, select **Assistant >
  Satellite group** on its dashboard, and under **From the group**, turn off **Control from the
  group**. **From the group** shows while **Satellite group** is on.
- Your MCP clients can't act on another satellite: Pinna's MCP server offers
  this satellite's tools only.

## Share the notes for everyone

The notes for everyone can be the same on every satellite of a group. Sharing
is off by default. Turn it on for each satellite that should share them:

1. Open the satellite's dashboard and select **Assistant > Satellite group**.
   **Satellite group** must be on, with the satellite in a group.
2. Under **From the group**, turn on **Share notes in the group**.

Under **Members**, each satellite that shares says **Shares notes**. While this
satellite shares, one that doesn't says **Doesn't share notes**: turn the
switch on there too. A satellite says it once it has answered this one, within
a minute.

Turning it on combines the notes for everyone of the satellites that have it
on. The same text saved on two satellites is kept once.

- A note that one satellite saves reaches the others at once while they are on
  and on the network. A satellite that was off gets it within a minute after it
  comes back.
- A person's notes stay on the satellite they were saved on.
- A note keeps the text that the satellite it was saved on gave it. Changing it
  on another satellite, by voice or on the dashboard, replaces it: the old note
  is removed from every satellite, and your text becomes a new note saved on
  the satellite you used.
- Removing a note removes it from every satellite. A removed note doesn't come
  back.
- The list can hold more than 25 notes, when two satellites filled it while
  they were apart or when sharing combines them. The brain reads the 25 newest.
  You can't add a note until enough are removed.
- When the brain saves a note for everyone, it can tell you that the note is
  shared with the satellite group.

Turn **Share notes in the group** off, leave the group, or be removed from it,
and the satellite keeps only the notes saved on it. The notes from the other
satellites are removed from it, and come back if it shares again. The other
satellites keep the notes saved on it until someone removes them. If the others
leave and the group ends, the last satellite keeps every note.

To see and change the notes, see
[Keep notes by voice](/docs/people/#keep-notes-by-voice).

## What's next

- [Call another satellite](/docs/calls/): talk with another member.
- [Use a satellite as a baby monitor](/docs/baby-monitor/): play the room of
  another member.
- [Choose what the brain may do](/docs/standalone/#choose-what-the-brain-may-do):
  turn off `send_message` and the other tools that you don't want used.
