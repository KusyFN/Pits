---
title: Recognize who speaks
description: Teach the satellite the voices in your household, so that Home Assistant shows who spoke and, in standalone mode, each person gets their own instructions and notes.
---

The satellite can tell the people in your household apart by their voices. You
add each person on the dashboard, and each one speaks to the satellite once,
for 30 seconds. After that, the satellite compares each request with those
voices.

What recognition does depends on the mode:

- **In standalone mode,** a recognized person's requests get the extra
  instructions that you wrote for them, and the brain is told their name. For
  example, you can tell the brain how to address a child.
- **In both modes,** the **Last speaker** entity in Home Assistant shows who
  spoke. See [Home Assistant entities](/docs/entities/#sensors).

Recognition is off until someone enrolls. With nobody enrolled, the satellite
doesn't load the speaker model. In standalone mode, every spoken request gets
the extra instructions of **Everyone else**.

## What to know first

- **Recognition is a convenience, not a lock.** A recording or a similar voice
  can pass as someone else, and the satellite can mix up voices in one family.
  Don't use it to protect anything.
- **Put restrictions on Everyone else.** **Everyone else** applies whenever
  the satellite isn't sure who spoke: someone it doesn't know, speech that is
  too short, far away or over music, a request just after the satellite
  started, before the speaker model has loaded, or, in standalone mode, a
  request whose text arrives before recognition finishes. A person's extra
  instructions replace those of **Everyone else**; they don't add to them. So
  write what the brain may not do for **Everyone else**, and leave it out for
  the people who may. A restriction written only for one person doesn't apply
  when the satellite doesn't recognize them. Instructions ask the brain; they
  enforce nothing, and every person can use the same tools.
- **Voiceprints stay on the satellite.** Voiceprints never leave it: not to
  Home Assistant, not to your speech services, not to your browser. The
  recording of an enrollment stays in memory and is dropped once the
  voiceprint is made. Each person enrolls on each satellite. In standalone
  mode, your brain's service gets the name, the extra instructions and the
  notes as part of the prompt.
- **The log and the timeline name who spoke.** Check both before you share
  them.
- **Home Assistant keeps a history of who spoke.** It records every change of
  the **Last speaker** entity, with the time and the satellite.

## Before you begin

- The satellite is running and you can open its dashboard.
- To use extra instructions, set up [standalone mode](/docs/standalone/).
  Recognition and **Last speaker** work in Home Assistant mode too.
- Whoever enrolls can stand at the satellite, within 1 m, in a quiet room. A
  TV or radio is off, and nobody else talks.

## Add a person and enroll their voice

![The People page: three people, two of them enrolled with a note that they may be mixed up, and Add a person.](/screenshots/people.webp)

1. On the dashboard, open **Voice & sound > People**.
2. Next to **Add a person**, select **Add**. You can add up to 10 people.
3. Enter the **Name**, at most 40 characters. It must differ from the other
   names, ignoring case, and from Everyone else. Home Assistant shows this
   name as **Last speaker**.
4. Optional: in **Extra instructions**, write what the brain should know
   about this person. See [Write extra instructions](#write-extra-instructions).
5. Select **Add**. The page says that the person was added.
6. Select **Enroll voice**, then **Start**.
7. The ring circles in blue for up to 60 seconds. The person presses **Action**
   on the satellite while it does. This press confirms that someone is at the
   satellite, so enrolling needs no dashboard password. If you set a password,
   you sign in to the dashboard as for any other setting. If nobody presses
   **Action** in time, the page says "Nobody pressed Action in time." Select
   **Try again**. After a confirmation, pressed or not, the satellite waits 60
   seconds before it asks for the next, so the page may count down first.
8. The person speaks for 30 seconds. The page shows the level and how much
   speech the satellite has heard. The person either reads the text on the
   page or talks about anything. Children who can't read can just talk.
9. After the 30 seconds, the satellite takes a few more seconds to make the
   voiceprint. The page then says that it saved the voice. Select **Close**.

Stay on the page until it says that the voice is saved. Leaving it, **Cancel**,
muting the microphones, pressing **Action** or an announcement or a ringing
timer alarm ends the enrollment, and nothing is saved. The satellite refuses to
start one while the microphones are muted, wake word calibration, a recording
or another enrollment runs, or the satellite isn't quiet: a request, a reply,
music, an announcement or a timer alarm. Stop them before you select
**Start**.

### If the enrollment fails

The satellite checks the recording before it saves anything. A failed check
says why and what to do. Select **Try again** when you have fixed it.

| Message starts with | What it means | What to do |
| --- | --- | --- |
| `Too short` | Under 10 seconds of the 30 were speech | Speak for the whole time, without long pauses |
| `Too quiet` | The speech was too soft | Stand closer, within 1 m |
| `Clipped` | The speech was loud enough to distort | Speak more softly, or stand farther from the satellite |
| `Inconsistent` | Part of the recording doesn't sound like the rest | Record again with only one person speaking, and a TV or radio off |
| `The speaker model is busy` or `still loading` | The satellite is working on another voice, or has just started | Wait a moment, then try again |

A failed attempt keeps the person's earlier voice, if there is one.

### Enroll again

Select **Change** next to the person, then **Enroll again**. The old voiceprint
is replaced only when the new recording passes all the checks.

The page suggests enrolling again in these cases:

- **Enrolled with older settings.** An update changed how the satellite
  processes the microphones. The old voiceprint still works.
- **Enroll again: the speaker model changed.** The old voiceprint is ignored,
  and the person counts as not enrolled until they enroll again. While nobody
  has a usable voiceprint, the page says "Nobody has a voiceprint the
  satellite can use, so it doesn't recognize voices yet. Enroll each person."
  Select **Change** next to each person, then **Enroll again**.
- **May be mixed up with** another person. The two voices are close. Enroll
  both again, closer to the satellite. If the warning stays, expect the
  satellite to confuse them, and put the limits on **Everyone else**.

## Write extra instructions

Each person has **Extra instructions**, at most 1,000 characters. So does
**Everyone else**, which you find on the same page. They are for what the brain
needs to know about the speaker. Say how to address them and which pronouns to
use there: Pinna records no gender, age or other detail about a person.

Extra instructions apply in standalone mode only. In Home Assistant mode, the
page only records who spoke.

To change them, open the page, select **Change** next to the person, edit the
text and select **Save**. For **Everyone else**, edit the text under
**Everyone else** and select **Save**. **Everyone else** can't be enrolled,
removed or renamed.

In standalone mode, the prompt is, in order:

1. your prompt, or the voice rules;
2. the extra instructions of the person, or of **Everyone else**;
3. the [notes](#keep-notes-by-voice): the person's, then the notes for
   everyone;
4. the context, such as the time and the place. For a recognized person, it
   includes "The speaker is" and their name. For **Everyone else**, it names
   nobody.

Typed questions, from **Ask a question** on the **Conversation** page, use your
settings and no person's extra instructions. They don't change **Last speaker**.

## How a conversation follows the speaker

In standalone mode, a follow-up, the reply you give within 4 seconds of an
answer, stays with the person who started the conversation, even when it is
too short to recognize. "Yes" or "The kitchen" keeps that person's
instructions.

When the satellite recognizes someone else within the 5 minutes of a
conversation, it starts a new one, and the new speaker doesn't get the earlier
turns. To let them carry on the same conversation, turn on **Continue the
conversation when someone else speaks**, under **Assistant > Conversation**.
Either way, the instructions follow the current speaker.

## Keep notes by voice

In [standalone mode](/docs/standalone/), the brain keeps a note when
someone asks it to remember something, and answers from its notes later:

- "Remember that the spare key is in the blue pot." Days later: "Where is the
  spare key?"
- "No, the spare key is in the green pot." The brain changes the note.
- "Forget the note about the spare key."

The brain says what it saved or removed, and in whose notes. If it misheard
you, correct the note or ask the brain to forget it.

There are two kinds of notes:

- **Notes for everyone** are about the home. Every request gets them, whoever
  speaks, guests included, and anyone at the satellite can add, change or
  remove them. When the satellite doesn't recognize the speaker, or the
  request is a typed question, a note goes to the notes for everyone.
- **A person's notes** are about one enrolled person. Only requests that run
  as that person get them. A recognized person's note goes to their own notes,
  unless they ask for it to be for everyone: "Remember for everyone that the
  plumber comes on Tuesday."

You don't need to enroll anyone to use the notes for everyone.

With **Share notes in the group** on, the notes for everyone are also shared
with the other satellites of a [satellite group](/docs/satellite-groups/) that
have it on. See [Share the notes for everyone](/docs/satellite-groups/#share-the-notes-for-everyone).

### What to know about notes

- **The satellite keeps a note only when someone asks.** It doesn't take
  anything from a conversation on its own.
- **The brain's service gets the notes with every request.** Don't keep
  passwords or other secrets in them.
- **When the satellite takes one person for another,** that request gets the
  other person's notes and can change them. Recognition is a convenience, not
  a lock.
- **A note uses only words the person said in that request,** as the
  satellite heard them. The brain can't add words that nobody said.
- **Text from a tool can't change notes.** Once the brain has received
  another tool's result in a request, such as the weather or a web search,
  it can't save or remove notes in that request. If the brain says it couldn't save a note,
  ask again in a new request, with nothing else in it.
- **Each list holds 25 notes**, each at most 200 characters. When a list is
  full, the brain offers to replace or forget a note. Shared notes for
  everyone can go over 25. The brain then reads the 25 newest, and the
  dashboard says how many notes to remove before you can add one.
- **Notes work with a model as the brain.** An agent, such as Hermes or
  OpenClaw, keeps its own memory and gets no notes. In Home Assistant mode,
  the satellite doesn't use notes.
- **A person's notes stay on their satellite.** Another satellite, even in the
  same [satellite group](/docs/satellite-groups/), doesn't know them.
- **A shared note keeps the text of the satellite it was saved on.** Changing
  it on another satellite replaces it: the old note is removed from every
  satellite, and your text becomes a new note saved on the satellite you
  used. Removing a shared note removes it from every satellite.

### See and change the notes

Each note shows its date, whether it came by voice or from the dashboard, and,
for a shared note, the satellite it was saved on: its name, or its MAC address
once it has left the group. While the satellite shares
its notes in a group, **Notes for everyone** says **Shared with the satellite
group.**
The satellite doesn't need to be in standalone mode to change notes.

1. Open **Voice & sound > People**.
2. For the notes for everyone, go to **Notes for everyone** at the end of the
   page. For a person's notes, select **Change** next to the person and go
   to **Notes**. The list of people shows how many notes each person has.
3. To add a note, select **Add**, write the note, and select **Add**. To change
   one, select **Change** next to it, edit it, and select **Save**. To remove
   one, select **Remove…** next to it, then **Remove**. Saving a note that
   another satellite saved replaces it on every satellite with a new note
   saved on this one. The form says so before you save.
4. If the notes for everyone are over 25, the page says how many to remove
   before you can add a note.

To stop the brain from keeping new notes, select **Assistant**, then
**Tools**. Under **Pinna's tools**, select **Notes**, then turn off **Save
note**. To stop it from removing notes, turn off **Forget note** there. Notes
that are already kept stay in the prompt until you remove them.

## Use Last speaker in Home Assistant

**Last speaker** is a text sensor. It is empty when a spoken request starts,
and then shows the person's name, or `Everyone else` when the satellite isn't
sure. In standalone mode, it shows the profile that the request used. Typed
questions don't change it.

The satellite usually sets it before Home Assistant has the text of the
request, so an automation can read it. An automation that runs while it is
still empty should treat the speaker as unknown. On a follow-up, **Last
speaker** can show `Everyone else` first, and the name of the person the
conversation belongs to once the request has its text.

For example, this automation answers only when the person named Anna asks. The
entity ID is `sensor.` and the device's name, as for the other
[entities](/docs/entities/), followed by `_last_speaker`:

```yaml
alias: Greet Anna
triggers:
  - trigger: conversation
    command: "good morning"
conditions:
  - condition: state
    entity_id: sensor.kitchen_dot_last_speaker
    state: "Anna"
actions:
  - set_conversation_response: "Good morning, Anna."
```

If you rename a person, **Last speaker** shows the new name from then on.
Change the automations that compare the old name.

## Rename or remove a person

1. Open **Voice & sound > People**, and select **Change** next to the person.
2. To rename, edit the **Name** and select **Save**.
3. To remove, select **Remove…**, then **Remove**. This deletes the person's
   name, extra instructions, notes, reminders and voiceprint from the
   satellite. A
   request that is running finishes with the profile it started with.

When the last person is removed, the satellite unloads the speaker model.

## If the satellite doesn't recognize you

- Speak a little longer. Recognition needs at least half a second of speech,
  and works better with a full sentence than with a single word.
- Stand closer, and turn off music or a TV.
- Select **Enroll again** for your name, within 1 m of the satellite, in the
  room where you use it.
- Check that the page says **Voice recognition is on**. After a start, the
  satellite needs several seconds to load the speaker model. Until then,
  requests run as **Everyone else**.
- With debugging on, the [timeline](/docs/troubleshooting/#follow-a-request-on-the-timeline)
  shows each recognition run as a stage, with the person it heard, the score,
  the margin to the next best person and the seconds of speech it used, and
  which profile the request used. A run's outcome is a name, `uncertain`,
  `too short`, `no model` or `failed`. The profile line says why: `recognized`,
  `carried over on a follow-up`, `person removed` (the person was removed
  meanwhile), or, for **Everyone else**, `uncertain`, `too short`, `no model`,
  `recognition failed` or `too late` (recognition hadn't finished when the
  text arrived).

See also [The satellite doesn't recognize me](/docs/troubleshooting/#the-satellite-doesnt-recognize-me).

## What the satellite stores

On the satellite, in its own storage:

- the people's names and extra instructions, with those of **Everyone else**;
- one voiceprint for each person: a list of numbers that describes the voice.
  No audio is stored;
- the notes for everyone, and each person's notes. For shared notes, it also
  keeps the satellite each note was saved on, and which notes were removed,
  so that a removed note doesn't come back. The satellite writes the notes
  only when they change: a note is saved, changed or removed, here or, for a
  shared note, on another satellite.

A factory reset deletes all of it. Removing a person deletes their voiceprint,
their notes and their [reminders](/docs/reminders/).
The satellite can't promise that flash storage overwrites the bytes.

## What's next

- Write the prompt every request starts with: [Set up standalone mode](/docs/standalone/#set-up-the-conversation).
- Use **Last speaker** in automations: [Home Assistant entities](/docs/entities/).
- Watch how often recognition is sure: [Prometheus metrics](/docs/metrics/#recognizing-who-speaks).
- For developers: manage people from scripts with the control API's
  [PeopleService](/docs/api-reference/#peopleservice).
