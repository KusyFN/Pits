---
title: Set reminders and alarms
description: Ask the satellite to remind you of something at a time, or to wake you, in standalone mode. Reminders are kept on the satellite and wait for you when you miss them.
---

In [standalone mode](/docs/standalone/), the satellite can remind you of
something at a time, or ring an alarm:

- "Remind me at six to call the plumber."
- "Remind me every Monday at eight to put the bins out."
- "Wake me at seven on weekdays."
- "What reminders do I have?"
- "Cancel the plumber reminder."

A **reminder** says your words when it comes due. An **alarm** has no words
and rings like a timer's alarm. The satellite keeps both, so they ring after a
restart, an update or a power cut, and without the network.

Reminders work with a language model as the brain. An agent, such as Hermes
or OpenClaw, gets no reminder tools from the satellite. In Home Assistant
mode, reminders don't ring: the satellite keeps them. When you switch back,
it handles the ones that came due meanwhile as it does after a power cut
(see [When the satellite was off](#when-the-satellite-was-off)).

## Before you begin

- Set the satellite's time zone. On the dashboard, select **System** and
  choose the **Time zone**. Without it, the satellite refuses reminders,
  because "at six" would otherwise mean six o'clock UTC.
- Set up [standalone mode](/docs/standalone/), with a voice service: the
  satellite records a reminder's words in its own voice when you set it.

## Set a reminder

Ask as you would ask anyone, with the day, the time and the words: "Remind
me tomorrow at six to call the plumber." The brain sets it and says what it
set, such as "Reminder r1 for everyone, Saturday 5 December at 18:00: call
the plumber." If it misheard the day, the time or the words, say so: "No, at
seven." The brain cancels the reminder and sets a new one.

- **A reminder can repeat** every day, on weekdays (Monday to Friday), on
  weekends, or on days you name, such as every Monday and Thursday. Nothing
  else, such as every other week or the first of the month.
- **The words are only words you said** in that request. The brain can't add
  words that nobody said.
- **"Wake me at seven" sets an alarm.** Anything you ask to be told sets a
  reminder.
- **The time can come from your calendar.** "Remind me an hour before the
  dentist" works when the brain can read [your calendars](/docs/calendars/).
  The reminder stays at that time if the event moves later.
- **Whose reminder it is** follows the same rules as notes: a recognized
  person's reminder is theirs, unless they ask for it to be for everyone.
  When the satellite doesn't recognize the speaker, or the request is a typed
  question, the reminder is for everyone. A request lists and cancels only
  its person's reminders and everyone's. See
  [Recognize who speaks](/docs/people/).
- **A reminder keeps its time of day.** "Seven" stays seven when daylight
  saving time begins or ends. A time that the clock change skips, such as
  02:30 on the night the clocks go forward, rings an hour later.

If the brain says it couldn't set a reminder, it says why:

- **The time zone isn't set.** Choose it under **System**, then ask again.
- **The time has passed, or is more than 366 days ahead.** Say the day as
  well as the time.
- **The satellite holds 30 reminders.** Remove one, by voice or on the
  dashboard.
- **The voice service couldn't record the words.** The satellite couldn't
  reach its voice service. Ask again in a moment.

## When it comes due

A **reminder** plays the alarm sound once, then says its words. If nobody
stops it, the sound and the words play again 20 seconds later, three times in
all. An **alarm** rings for 5 minutes, as a timer's alarm does.

To stop it, say the wake word or press the Action button. The wake word
stops it without starting a request. A one-off reminder is then done; a
repeating one waits for its next time.

- **While music plays,** the music gets quieter while the reminder plays.
- **While you talk to the satellite,** it waits until the reply ends, then
  plays. The satellite doesn't listen for a follow-up after that reply.
- **While a timer's alarm rings, or a message or an announcement plays,** it
  waits until that ends. A timer that ends during a reminder rings first,
  and the reminder plays again after it.
- **During a call,** it plays over the call and the call goes on. The first
  press of the Action button stops it; the next press hangs up the call. See
  [Call another satellite](/docs/calls/).
- **With the microphones off,** it rings anyway. Press the Action button to
  stop it.
- **Alarms due at the same time ring as one.** Stopping it stops all of them.

## When you miss one

A reminder that nobody stopped is missed. The satellite can't reach you
away from home: it doesn't tell Home Assistant or your phone. The ring shows
the yellow notification light, and the satellite keeps the reminder for 24
hours. It says the reminder once, when someone is there:

- after you next talk to the satellite, for your own reminder or one for
  everyone;
- after anyone talks to the satellite, for a reminder for everyone;
- when you press the Action button, for every missed reminder. A second
  press clears a [Home Assistant notification](/docs/ring-and-buttons/#notifications),
  if one is waiting.

While the microphones are off, the satellite doesn't say missed reminders,
and the ring shows that the microphones are off instead of the yellow light.

A repeating reminder that was missed still rings at its next time. It keeps
only its latest missed time: a reminder missed on Monday and again on Tuesday
is said once.

A missed alarm isn't said later: a late wake-up is no use. The dashboard
lists it as missed for 24 hours.

## When the satellite was off

Nothing rings until the satellite's clock has synced with the network after
it starts. Then:

- a reminder that came due less than 5 minutes ago plays; an older one is
  missed;
- an alarm that came due less than an hour ago rings; an older one is
  missed;
- one that came due more than 24 hours ago is removed, or, if it repeats,
  waits for its next time.

An update waits to restart the satellite while a reminder plays or waits,
and when one comes due in the next 10 minutes.

## See and change reminders

The **Overview** shows the next reminder or alarm and how many reminders
were missed, when there are any. To see all of them, or to add, change or
remove one:

1. On the dashboard, select **Assistant**, then **Reminders**. Each reminder
   shows whose it is, when it comes due, its words or **Alarm**, and whether
   it waits or was missed. In Home Assistant mode, one that wasn't missed
   shows **Waits for standalone mode**.
2. To add one, select **Add**. Choose who it is **For**, the date, the time
   and the repeat, and write the words. Leave the words empty for an alarm. Select
   **Add**.
3. To change one, select **Change** next to it, make your changes, and
   select **Save**. The satellite records the words again in its voice.
4. To remove one, select **Remove…** next to it, then **Remove**. A reminder
   that is ringing stops.

Words you write on the dashboard don't have to be words someone said. Like a
reminder set by voice, they need the voice service: if the satellite can't
record them, it doesn't save the reminder and says so.

## What to know about reminders

- **A reminder isn't private.** It rings for the room, whoever's it is, and
  anyone who presses the Action button hears the missed ones.
- **The brain's service gets a reminder's words** when the brain sets or
  lists it, and the voice service gets them once, to record them. The
  recording plays from the satellite.
- **Text from another tool can't set reminders.** Once the brain has received
  another tool's result in a request, such as the weather or a web search, it
  can't set or cancel reminders in that request. Reading your calendar or the
  time doesn't count. If the brain says it couldn't set a reminder, ask again
  in a new request.
- **When the satellite takes one person for another,** that request sets,
  lists and cancels the other person's reminders. Recognition is a
  convenience, not a lock.
- **Limits:** 30 reminders and alarms on a satellite, missed ones included;
  words of up to 200 characters; up to 366 days ahead.
- **Reminders belong to one satellite.** They ring on the satellite you
  asked, and another satellite, even in the same
  [satellite group](/docs/satellite-groups/), doesn't know them.
- **Removing a person removes their reminders.** A
  [factory reset](/docs/settings/#reset-the-device) removes all of them.

The three reminder tools, `set_reminder`, `list_reminders` and
`cancel_reminder`, have switches under **Assistant**, **Tools**, in the
**Timers and reminders** topic. Turn them off to stop the brain from setting
reminders. Pinna's MCP server doesn't offer them.

## What's next

- Let the brain read [your calendars](/docs/calendars/).
- Learn what the [light ring and the buttons](/docs/ring-and-buttons/) show
  and do.
