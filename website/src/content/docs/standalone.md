---
title: Set up standalone mode
description: Set up standalone mode, where the satellite answers requests itself with the speech services, language model or AI agent you choose.
---

In standalone mode the satellite answers voice requests itself. After the wake
word it sends what you say to services that you set up on the dashboard:
speech-to-text, a brain (a language model or an AI agent such as Hermes or
OpenClaw) and text-to-speech. It keeps timers itself, tells the weather and
plays radio. AI agents can also use it over MCP, the protocol they use to call
tools.

> **Standalone mode is new.** Its tests run against simulated services, and it
> has been tried on an Echo Dot (2nd gen) with OpenRouter and ElevenLabs, not
> yet with every service; see [Status and roadmap](/docs/status/). Until
> Pinna 1.0 it can change from one release to the next. Say what works for
> you and what doesn't in
> [Discussions](https://github.com/elsbrock/pinna/discussions).

## Before you begin

- Pinna runs on the device, and you can open its
  [dashboard](/docs/dashboard/). If **Assistant** has no **Services**, the
  device runs a Pinna from before standalone mode:
  [update it](/docs/update/) first.
- You have an account with a key for each hosted service you want to use, or
  your own servers on your network. Each service offers some of the three
  parts:

  | Service | Speech-to-text | Brain | Text-to-speech |
  | --- | --- | --- | --- |
  | OpenAI | Yes | Yes | Yes |
  | OpenRouter | | Yes | |
  | Anthropic | | Yes | |
  | Google Gemini | | Yes | |
  | Groq | Yes | Yes | |
  | Mistral | | Yes | |
  | ElevenLabs | Yes | | Yes |
  | Ollama, LM Studio | | Yes | |
  | Hermes, OpenClaw (agents) | | Yes | |
  | Other server | Yes | Yes | Yes |

  One OpenAI key can serve all three. **Other server** is any server that
  speaks OpenAI's API, such as a self-hosted speech server.
- Hosted services charge for what you use. The satellite uploads audio only
  after the wake word, and only when it heard speech. A TV or a conversation
  that sounds like the wake word still costs a request.

After the wake word, the audio goes to the services you chose, and nowhere
else. Two more services are fixed: Pinna looks up places and the weather at
[Open-Meteo](https://open-meteo.com/), which gets the name and coordinates of
your place and of any place you ask about, and searches for radio stations at
[radio-browser.info](https://www.radio-browser.info/), which gets what you
searched for. Leave **Place** empty and turn off the **Weather** and **Search
radio** tools to use neither. Neither needs an account. With **Search the web**
on, what the brain searches for goes to the brain's service: to Anthropic, or
to OpenRouter and [Exa](https://exa.ai/), the search service OpenRouter uses.
Exa needs no account of its own: OpenRouter charges its searches to your
OpenRouter credits.

Anyone who can use the dashboard can change your services and use them; see
[Who can use the dashboard](/docs/dashboard/#who-can-use-the-dashboard).

## Add the services

![The Services page: an OpenAI connection, and the speech-to-text and brain sections, each with its last check, connection and model.](/screenshots/assistant-services.webp)

1. Open the dashboard, select **Assistant**, and then select **Services**.
2. Under **Connections**, select **Add…** and choose the service.
   - For a hosted service, enter its **API key**. You make the key in your
     account with the service, for ElevenLabs under its API keys. One
     ElevenLabs connection serves both speech-to-text and text-to-speech. A
     key with limited permissions needs speech-to-text and text-to-speech, and
     reading voices and models for the lists below.
   - For Ollama, LM Studio or Hermes, enter the computer it runs on, such as
     `192.168.1.20`. Pinna adds the port and the path.
   - For OpenClaw, enter the computer and the port its gateway listens on,
     such as `192.168.1.20:8080`.
   - For **Other server**, enter its whole address, up to and including `/v1`.
3. Select **Add**.
4. Under **Speech-to-text**, **Brain** and **Text-to-speech**, choose a
   connection, enter the model, and select **Save and check**. Text-to-speech
   asks for a voice, and optionally the model that speaks it; empty uses the
   service's usual one. Each field offers what the service lists when you open
   it with the arrow at its end or the arrow keys, and typing narrows the list.
   You can also type a name it doesn't list. For example:

   | Part | OpenAI | ElevenLabs | OpenRouter |
   | --- | --- | --- | --- |
   | Speech-to-text | A transcription model, such as `whisper-1` or `gpt-4o-mini-transcribe` | A Scribe model, such as `scribe_v2`. ElevenLabs doesn't list them | (none) |
   | Brain | A chat model, such as `gpt-4.1-mini` | (none) | A model with its provider, such as `deepseek/deepseek-v4.1-flash` |
   | Text-to-speech | A voice, such as `alloy` or `nova`; the model is `tts-1` unless you choose another | A voice from your own voice library: the list shows the names and enters the ID. The model is `eleven_multilingual_v2` unless you choose another, such as `eleven_flash_v2_5` | (none) |

   The check makes the cheapest call that proves the service works: it lists
   the models, transcribes half a second of silence, or synthesises one word.
   It never sends a prompt. If it fails, the page says why, for example that
   the key is wrong, or what the service said about a model it doesn't have.
   The brain's model must be in the service's list.
5. Under **Text-to-speech**, select **Play sample** to hear the voice on the
   satellite.

Some reasoning models refuse requests with tools until you choose how long
they think. OpenAI's `gpt-6-luna`, for example, uses tools only with thinking
off. Under **Brain**, select **Advanced**, under **Thinking** choose
**None**, and select **Save**. **None** also answers fastest. **Thinking** is there for OpenAI and
the other services that speak OpenAI's API; **Service default** sends nothing.

A key goes to the satellite and never comes back: the page shows only that it
is set, with its last four characters. A key belongs to the address it was
entered for. If you change a connection's address, enter the key again.

### Your own servers

- **Ollama** listens only on its own computer until you set
  `OLLAMA_HOST=0.0.0.0` for it. Enter the model as `ollama list` shows it;
  `llama3.2` works for `llama3.2:latest`. Choose a model that supports tool
  calls: the satellite offers the brain its tools with every request, and a
  model without tool support refuses every request.
- **LM Studio** has to serve on the local network, not only on its own
  computer. The same rule about tool calls applies.
- **Hermes** and **OpenClaw**: see
  [Use an AI agent](/docs/ai-agents/#make-an-agent-the-brain).

## Set up the conversation

Select **Assistant**, then **Conversation**.

- **Language**: a tag such as `en`, `de` or `en-US`. Speech-to-text listens for
  the language, and the brain answers in it.
- **Place**: a town or city, for the weather and so the brain knows where it
  is. Select **Find**. You can still ask for the weather somewhere else, such
  as "the weather in Paris"; add the country when a name is ambiguous. If the place is in another time zone than the
  satellite, the page offers to use the place's.
- **What the brain is told**: the prompt, at most 4,000 characters. It starts
  as the satellite's voice rules: short, plain spoken answers. **Reset to the
  voice rules** brings them back. With each request the satellite adds the
  local time, the place, the language and its name, and in a satellite group
  the other satellites' names, with those in Home Assistant mode named as
  taking messages and control but not timers.
  The satellite adds extra instructions from
  [**Voice & sound > People**](/docs/people/) after your prompt: those of the
  person it recognized, or those of **Everyone else**. For a recognized
  person, the context also says "The speaker is" and their name. Typed
  questions get neither.
- **Follow-ups**: on at first. After each reply, the satellite listens for 4
  seconds more, without the wake word, so you can answer. If you say nothing,
  it stops listening.
- **Pause that ends a request**: 0.8 seconds at first, from 0.5 to 2 seconds.
  When you stop speaking for this long, the satellite stops listening and
  sends what it heard, in a request and in a follow-up. If it cuts you off
  while you think, make it longer. Every reply starts that much later. A
  click or a clatter during the pause doesn't restart it, and the satellite
  gets used to steady noise, such as a fan switched on, after a few seconds.
  Noise that rises and falls like speech, such as a TV or people talking, can
  keep it listening: it then stops after 15 seconds and sends what it
  recorded.
- **Continue the conversation when someone else speaks**: off at first. When
  the satellite [recognizes](/docs/people/#how-a-conversation-follows-the-speaker)
  a different person within a conversation's 5 minutes, it starts a new
  conversation for them. On, they carry on the same one.
- **Acknowledgment**: on at first. A short phrase, "One moment." in your
  language, that the satellite says when an agent hasn't answered after 3
  seconds, so you know it heard you.
- **Ask a question**: type a question and select **Ask**. The brain gets it as
  if you had said it, and the satellite answers aloud. Use it to try the setup
  from your computer.

The conversation stays in the satellite's memory only. A request within 5
minutes of the last one continues it. It is forgotten after 5 minutes without
a request, when you change the brain or the mode, or when the satellite
restarts.

What the brain should remember for longer, it keeps as a note, and only when
someone asks: "Remember that the spare key is in the blue pot." The notes are
stored on the satellite, and the brain's service gets them with every request.
See [Keep notes by voice](/docs/people/#keep-notes-by-voice).

## Switch to standalone mode

Before you switch, set the language and the place under **Conversation**
([above](#set-up-the-conversation)): the weather needs a place unless you name
one when you ask.

1. Select **Assistant**.
2. Under **Mode**, select **Standalone**. The button works once all three
   services have passed their check.
3. Select **Switch**.

The satellite ends any request it is working on, stops a ringing alarm,
cancels the timers that run and forgets the conversation. In standalone mode
the dashboard chooses the wake words, under **Voice & sound**.

To go back, select **Home Assistant** under **Mode**, then **Switch**. If Home
Assistant isn't connected, nothing answers requests until it connects.

If Home Assistant is connected, you can also switch there, with the
satellite's **Voice mode** select. It stays in both modes, and **Standalone** works only once the three services have passed
their check. If the satellite is answering a request when the select changes,
it switches once the request has ended, after the reply and any follow-up.

### Switch by voice

To switch back to Home Assistant, say the wake word and "switch to Home
Assistant". The satellite switches once its reply has played, and doesn't
listen for a follow-up. As with **Switch** on the dashboard, the timers are
deleted, and if Home Assistant isn't connected, nothing answers requests until
it connects. This uses the `switch_assistant` tool under
[**Tools**](#choose-what-the-brain-may-do), so it works while that tool is on.
With Hermes or OpenClaw as the brain, it works only if the agent uses
[Pinna's MCP address](/docs/ai-agents/#connect-an-agent-over-mcp).

To switch to standalone mode while Home Assistant answers, Home Assistant needs
something that sets the **Voice mode** select, because Assist has no command
that changes a select:

- **With an AI conversation agent that may control Home Assistant**: in Home
  Assistant, create a script under **Settings > Automations & scenes >
  Scripts**, and expose it under **Settings > Voice assistants > Expose**. In
  its **Description**, say when to use it. Replace the entity ID with your
  satellite's: copy it from the **Voice mode** select on the device page.

  ```yaml
  alias: Switch the Echo Dot to standalone mode
  description: >-
    Switches the Echo Dot to Pinna's standalone mode. Use it when the person
    asks to switch to standalone mode.
  sequence:
    - action: select.select_option
      target:
        entity_id: select.echo_dot_voice_mode
      data:
        option: Standalone
  ```

- **With Home Assistant's built-in agent**, or an AI conversation agent set to
  prefer handling commands locally: create an automation with a sentence
  trigger such as "switch to standalone mode", and the same
  `select.select_option` action.

If the three services haven't passed their check, the satellite refuses and
the select goes back to **Home Assistant**, even if the agent says it
switched. Switching deletes the timers that Home Assistant set on the satellite
too.

### If you also use Home Assistant

Home Assistant can stay connected in standalone mode. It keeps the media
player, announcements, volume, mute, the ring and the buttons, but it no longer
hears requests: it removes the satellite's voice assistant and wake word
choices until you switch back. When you switch back, Home Assistant answers
requests again as soon as it is connected.

## Choose what the brain may do

Select **Assistant**, then **Tools**.

- **Pinna's tools** lists what a brain can do on the satellite: timers, the
  time, the weather, the volume and the reply volume, the ring light, playing,
  pausing and stopping music and radio, clearing a notification, muting the
  microphones, switching back to Home Assistant mode (`switch_assistant`),
  saying which version runs, searching the web (`web_search`), checking for
  updates, keeping and removing
  [notes](/docs/people/#keep-notes-by-voice) (`save_note`, `forget_note`),
  reading [your calendars](/docs/calendars/) and adding events to them
  (`calendar_events`, `add_event`, `remove_added_event`),
  [setting reminders and alarms](/docs/reminders/) (`set_reminder`,
  `list_reminders`, `cancel_reminder`), and
  [passing messages](/docs/satellite-groups/#pass-messages-between-satellites) to other satellites
  (`send_message`), [calling another satellite](/docs/calls/) (`start_call`),
  and playing another satellite's room as a
  [baby monitor](/docs/baby-monitor/) (`baby_monitor`). In a satellite group,
  the brain can also
  [control another satellite](/docs/satellite-groups/#control-another-satellite). Only a person can
  turn the microphones back on, with the **Microphone off** button. The tools
  are grouped by topic, such as **Timers and reminders** and **Mode and updates**. Each
  group's row names the tools that are off, or says how many are on; select
  it to show their switches. Turn off a tool you don't want used. Two tools
  start off:
  - **Search the web**, under **Time, weather and status**, lets the brain
    search the web for news, opening hours and anything newer than its model.
    Only an Anthropic or OpenRouter brain can search; for other brains the
    switch stays off and says why. Anthropic searches with its own service.
    OpenRouter searches with Exa, for every model. Each search costs extra, on
    top of the tokens the results add, and is charged to the account your
    brain's key belongs to: $10 per 1,000 searches at Anthropic and $7 per
    1,000 at OpenRouter with Exa, in December 2026. See
    [Anthropic's prices](https://platform.claude.com/docs/en/agents-and-tools/tool-use/web-search-tool#usage-and-pricing)
    and
    [OpenRouter's](https://openrouter.ai/docs/guides/features/server-tools/web-search)
    for today's. The brain names its sources aloud. A web page can contain
    text that tries to make the brain call tools. Only tools that are on can
    run, so while search is on, turn off the ones you don't want used.
  - **Install update** lets the brain install an update, as
    [Ask the satellite to update](/docs/update/#ask-the-satellite-to-update)
    describes.
- **Calendars**: your iCloud, Fastmail, Nextcloud, Google or Outlook
  calendars, which the brain reads, and adds events to where the account can
  write. See [Use your calendars](/docs/calendars/).
- **Radio stations**: select **Add…** and enter a station's name and stream
  address. Then ask for it by name, such as "play Radio Eins". The brain can
  also search the radio directory for stations.
- **Your MCP servers**: tools from MCP servers on your network, next to
  Pinna's. See [Add an MCP server](#add-an-mcp-server).

### Add an MCP server

The brain can call the tools of MCP servers on your network. The satellite
connects to them over MCP's Streamable HTTP.

1. Under **Your MCP servers**, select **Add…**.
2. Enter a **Name**, such as `home`, and the server's whole **Address**, such
   as `http://192.168.1.20:8080/mcp`. If the server takes its key in the
   address, include it there.
3. If the server needs a sign-in, choose the kind its documentation names
   under **Sign-in**. Each server takes one sign-in.
   - **Token**: enter it in **Token**. The satellite sends it as
     `Authorization: Bearer <token>`.
   - **User name and password**: enter the **User name** and **Password**.
     The satellite sends them as HTTP Basic authentication.
   - **Header**: for a key in a header of the server's own, enter the
     **Header name**, such as `X-API-Key`, and the **Header value**.

   Over an `http://` address, the sign-in crosses your network unencrypted.
4. Select **Add**. The satellite asks the server for its tools, and the row
   shows how many of them are on, such as `0 of 77 tools on`, or why the
   server can't be reached or refused the sign-in.
5. Select **Tools…** on the server's row. Each tool has a switch and the
   server's description of it. Search by a word of a tool's name or
   description, and show **All**, **On** or **Off** tools. **Turn all on** and
   **Turn all off** switch every tool the list shows. After a search, they
   read **Turn these 3 on** and **Turn these 3 off**, and switch only the tools
   the search found. Turning on more than 32 at once asks first. Select
   **Done** to close the list.

The satellite never shows a stored sign-in again. It shows the user name or
the header's name, and for a token or header value of 16 characters or more,
its last four characters, so you can tell which one is stored.

A server that lists more than 32 tools when you add it or change its sign-in,
such as ha-mcp, starts with all of them off. Most of ha-mcp's tools manage Home
Assistant itself, such as removing automations, so turn on only the few a voice
request needs, such as its search, state and service tools. If the server
doesn't answer when you add it, or lists new tools later, those tools start on.

The brain takes at most 64 tools in a request: Pinna's tools that are on
first, then each server's in the order the page lists them. Tools past 64 are
left out of every request, so a server below a big one can lose all of its
tools. While more than 64 are on, the page says how many are left out, each
server's row says how many of its tools are, and **System › Logs** names the
first one. Switch off tools, or the whole server with
the switch on its row.

#### Change a sign-in

When the server stops accepting the stored sign-in, such as after you rotate
its token, the row says that the server refused the sign-in, and the brain gets
none of its tools until you enter the new one.

1. On the server's row, select **Change**.
2. Next to **Stored sign-in**, select **Replace** and enter the new one. To
   remove the sign-in, choose **None** under **Sign-in** instead.
3. Select **Save**. The satellite asks the server for its tools again.

If you also replace the **Address**, the stored sign-in goes with the old
address. Select **Replace** next to **Stored sign-in** and enter it again, or
choose **None**, before you select **Save**.

Pinna can't sign in through a browser (OAuth) yet. A server that needs it is
added, and its row says so. If the service also hands out an access token, add
it as a **Token**.

## Use timers

Ask for a timer as you would ask anyone, such as "set a tea timer for four
minutes". The ring shows an amber arc while it runs, and the alarm rings when it
ends. Say the wake word or press the Action button to stop it. With an agent as
the brain, the agent sets the timer through Pinna's MCP server.

Up to 10 timers run at once, each for up to 24 hours. They survive a restart of
the satellite.

For a time of day rather than a length of time, such as "remind me at six to
call the plumber" or "wake me at seven", see
[Set reminders and alarms](/docs/reminders/).

## When a request fails

The satellite plays the error sound and the ring flashes red. **Assistant**
shows the last failure, with what failed, the service and the time, until a
request is answered again. **System** › **Logs** has a line for each failure,
with what the service said, a line for each tool the brain called, and one
line for each request with how long each part took and how it ended; select
**All** there to see the last two. The log never contains what was said, and
it masks keys.
See [Standalone mode doesn't answer](/docs/troubleshooting/#standalone-mode-doesnt-answer)
for what the messages mean.

## What's next

- Make an AI agent the brain, or let agents use the satellite over MCP:
  [Use an AI agent](/docs/ai-agents/).
- Give each person in the household their own instructions:
  [Recognize who speaks](/docs/people/).
- With more than one satellite, put them in a
  [satellite group](/docs/satellite-groups/).
- Learn what the [light ring and the buttons](/docs/ring-and-buttons/) show
  and do.
- Watch usage and delays with the [Prometheus metrics](/docs/metrics/).
- For developers: set up the satellite from scripts with the control API's
  [AssistantService](/docs/api-reference/#assistantservice).
