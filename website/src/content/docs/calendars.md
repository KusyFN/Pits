---
title: Use your calendars
description: Let the brain read your calendars and add events to them in standalone mode, with iCloud, Fastmail, Nextcloud, Google Calendar or Outlook.
---

In [standalone mode](/docs/standalone/), the brain can read the calendars you
turn on and add events to them:

- "What's on tomorrow?"
- "Do I have anything on Friday afternoon?"
- "Put the dentist on Friday at three in my calendar."
- "Take that out again."

The satellite reads the calendars when a request asks for them. It keeps no
copy of your events.

Calendars work with a language model as the brain. An agent, such as Hermes or
OpenClaw, brings its own tools and gets no calendars from the satellite. In
Home Assistant mode, the satellite doesn't use them.

## Add an account

The satellite reads two kinds of calendar accounts:

- **CalDAV**: a calendar server that you sign in to with a user name and
  password. The brain can read its calendars and add events to the ones the
  account can write to. iCloud, Fastmail and Nextcloud are CalDAV servers.
- **Subscription**: a calendar file at an address, in iCalendar format. The
  brain can read it but not add to it. Use this for Google Calendar, Outlook
  and published calendars such as public holidays.

To add one:

1. On the dashboard, select **Assistant**, then **Tools**.
2. Under **Calendars**, select **Add account**.
3. Choose the **Kind** and enter what your service needs:

   | Service | Kind | Address | User name | Password |
   | --- | --- | --- | --- | --- |
   | iCloud | CalDAV | `https://caldav.icloud.com` | Your Apple Account email address | An app-specific password from [account.apple.com](https://account.apple.com), under **Sign-In and Security** |
   | Fastmail | CalDAV | `https://caldav.fastmail.com` | Your Fastmail email address | An app password with access to calendars (CalDAV) |
   | Nextcloud | CalDAV | Your server's address, such as `https://cloud.example.com/remote.php/dav` | Your Nextcloud user name | An app password, from **Settings**, **Security** |
   | Google Calendar | Subscription | The calendar's **Secret address in iCal format**, from its **Settings and sharing**, under **Integrate calendar** | | |
   | Outlook | Subscription | The ICS link of a calendar you publish, under **Settings**, **Calendar**, **Shared calendars** | | |

   For another CalDAV server, enter the address its documentation names. The
   satellite finds the calendars from the server's address; you don't need
   the address of each calendar. It signs in with HTTP Basic authentication
   only: a server that asks for Digest, as Baïkal does by default, needs
   Basic turned on.

4. Select **Add**. The satellite signs in, finds the calendars and lists
   them. If it can't, it says why, such as a refused password.

Google Calendar doesn't take an app password over CalDAV, so the satellite
refuses a Google CalDAV address and asks for the secret address instead.

The satellite keeps the address and the password in its secrets and never
shows them again: an account shows only its host. Over an `http://` address,
the password, or a subscription's secret address, crosses your network
unencrypted.

## Choose the calendars

Each calendar the satellite finds starts off. Reminder lists aren't listed,
since they hold no events. Under the account, each calendar has:

- **A switch.** The brain reads only the calendars that are on.
- **A name**, which is how the brain knows the calendar. It starts as the
  server's name. Rename a calendar to what you call it when you speak, such as
  `Family`. Two calendars can't have the same name.
- **Person**: **Everyone**, or one of the people you added on the **People**
  page, whose voices the satellite [recognizes](/docs/people/). A calendar for
  everyone is read in every request. A person's calendar is read only in
  requests where the satellite recognizes that person, and is where their
  events go.
- **Read-only**, on a calendar the brain can't add to: a subscription, or a
  calendar shared with the account without write access.

When you add calendars on your server, select **Refresh** on the account. New
calendars start off; the ones you set up keep their switch, name and person.
**Change** replaces the address, the user name or the password. A new address
or user name needs its password again. **Remove** removes the account and its
calendars from the satellite, not from the server.

When you [remove a person](/docs/people/), their calendars become calendars
for everyone and turn off.

Each of the three calendar tools also has a switch under **Pinna's tools**, in
the **Calendar** topic: `calendar_events` reads, `add_event` adds and
`remove_added_event` takes an event out again. Turn off `add_event` to keep
the calendars read-only for the brain.

## Ask about your calendars

The brain reads one day or up to 31 days at a time, from the calendars the
request sees, and names each event's calendar. It lists at most 40 events; for
more, ask for fewer days. A repeating event shows on each day it happens.

Set the satellite's time zone under **System** first. Without it, the brain
reads the times in UTC, so "tomorrow" can start at the wrong hour.

An invitation that you haven't answered shows only its time, as
`Invitation, not answered`. Its title and place are written by whoever sent
it, so the brain doesn't get them until you answer it. Invitations you
declined and cancelled events don't show.

If a calendar can't be read, the brain says which one, and the account's row
on the dashboard shows why until a later request reads it.

## Add an event

Ask for an event as you would ask anyone: "Put the dentist on Friday at three
in my calendar." The brain adds it and says what it added, such as "Added to
Anna: Dentist, Friday 4 December 2026, 15:00 to 16:00." If it
misheard the day or the time, ask it to take the event out again.

- **An event lasts one hour** unless you say how long. Ask for a day without a
  time, such as "put Anna's birthday on the 12th", to add a whole-day event.
- **The title uses only words you said** in that request. The brain can't add
  words that nobody said.
- **Without a calendar's name, the event goes to your own calendar**: the
  calendar for the recognized person, when they have exactly one that takes
  events. When the person has none, or nobody is recognized, it goes to the
  only calendar for everyone that takes events. Otherwise the brain asks
  which one; name it, such as "put it in Family".
- **The satellite's time zone must be set** to add an event at a time. Set it
  under **System**. Without it, the brain reads times in UTC and adds only
  whole-day events.
- The event has no reminder and no guests, so it rings nowhere and sends no
  invitation.

The brain can remove an event it added on this satellite in the last 15
minutes: "Take that out again." If several were added, name the one to
remove. If someone changed the event since, the satellite keeps it. The brain
can't change, move or remove other events: use your calendar app for that.

## What to know about calendars

- **The brain's service gets the events it reads**: their times, titles and
  places, in the request that asks for them.
- **Event text is anyone's who can add to the calendar.** A subscription's
  events, and invitations you accepted, are written by others. Such text can
  contain instructions that try to make the brain call tools. The brain is
  told that event text is information, not instructions, but that is not a
  guarantee. After reading a calendar, the brain can still call the other
  tools that are on, including the tools of your MCP servers, as after a web
  search. Turn off the tools you don't want used.
- **Text from another tool can't add events.** Once the brain has received
  another tool's result in a request, such as the weather or a web search, it
  can't add or remove events in that request. Reading the calendar itself
  doesn't count, so "if I'm free on Friday, add swimming" works. If the brain
  says it couldn't add an event, ask again in a new request.
- **When the satellite takes one person for another,** that request reads the
  other person's calendars and adds to them. Recognition is a convenience,
  not a lock.
- **Limits:** 8 accounts and 24 calendars on a satellite. The satellite asks
  three calendars at a time and gives them 6 seconds together; the brain names
  a calendar that didn't answer in time. It reads at most 2 MB from a
  CalDAV server and 4 MB from a subscription. A subscription is downloaded in
  full for each request that reads it.
- **Calendars belong to one satellite.** Another satellite, even in the same
  [satellite group](/docs/satellite-groups/), doesn't know them.
