---
title: Talk to ChatGPT Dots
description: Start a voice conversation with the ChatGPT Dot of your own ChatGPT account, with a wake word or the Action button, through a dotdot bridge on a computer in your home.
---

A satellite can hold a voice conversation with the ChatGPT Dot of your own
ChatGPT account. You say a wake word, such as "Hey Dot", or press Action, and
then you talk. ChatGPT answers through the satellite's speaker, and you can
interrupt it as you would in the ChatGPT app.

ChatGPT Dots has no public interface. The conversation runs in a browser that
is signed in to your account, on a Linux computer in your home, with
[dotdot](https://github.com/buddyh/dotdot)'s bridge. The satellite sends its
microphone to the bridge and plays what comes back. It doesn't run a browser,
speech-to-text or text-to-speech for this.

> **Not affiliated.** Pinna and dotdot are not affiliated with OpenAI. The
> bridge uses the ChatGPT web app as you would, with your own sign-in. You
> are responsible for following ChatGPT's terms of use. When ChatGPT changes
> its web app, calls can stop working until dotdot is updated.

ChatGPT Dots is a separate assistant. Home Assistant mode, standalone mode and
the agents work as before, and every wake word that you don't route to ChatGPT
Dots goes where it always went.

## Before you begin

- A Linux computer that stays on, on the same network as the satellite. The
  steps below use Ubuntu. dotdot needs PipeWire with its PulseAudio tools
  (`pipewire`, `pipewire-pulse`, `pactl`, `pacat`) and Google Chrome or
  Chromium.
- A desktop session on that computer for the one-time sign-in: `dotdot login`
  opens a visible browser window. After that, the bridge runs without one.
- A ChatGPT account with access to Dots.
- A satellite that runs Pits, the Pinna build with ChatGPT Dots. Releases of
  Pinna don't include it.

## Set up the bridge

Run these steps on the bridge's computer, as the user that will run the
bridge. They follow dotdot's own README; check it for changes.

1. Install the PipeWire tools and Chrome or Chromium, if they aren't there:

   ```sh
   sudo apt install pipewire pipewire-pulse pulseaudio-utils
   ```

2. Install dotdot, either the prebuilt release or with Cargo:

   ```sh
   curl -fsSL https://github.com/buddyh/dotdot/releases/latest/download/install.sh | sh
   ```

   ```sh
   cargo install dotdot-bridge
   ```

3. Create the configuration in a folder of its own, and protect its files:

   ```sh
   mkdir -p ~/.config/dotdot && cd ~/.config/dotdot
   dotdot init
   chmod 600 .env config.local.toml
   ```

   `dotdot init` writes `config.local.toml` and `.env`. `.env` holds
   `DOTDOT_TOKEN`, a random token that the satellite needs. Keep it secret.

4. Sign in to ChatGPT, in the same folder, from the desktop session:

   ```sh
   dotdot login
   ```

   A browser window opens on a profile in `.chromium-profile/`. Sign in, open
   your Dot, then close the window. Then protect the profile, which holds your
   session cookies:

   ```sh
   chmod 700 .chromium-profile
   ```

5. Check the setup:

   ```sh
   dotdot doctor --check-selectors
   ```

   `--check-selectors` starts the browser without a window and checks that
   your sign-in works and that dotdot still finds the call buttons.

6. Run the bridge as a service that starts with the computer:

   ```sh
   dotdot install-service
   sudo loginctl enable-linger "$USER"
   ```

   `dotdot install-service` installs and starts the systemd user unit
   `dotdot-bridge`. `enable-linger` keeps it running when you're logged out
   and starts it after a restart.

The bridge listens on port 8765 of every address (`host = "0.0.0.0"` in
`config.local.toml`). On a network that guests use, set `host` to the address
that the satellite reaches, and allow only the satellite through the firewall:

```sh
sudo ufw allow from 192.168.1.42 to any port 8765 proto tcp
```

Replace `192.168.1.42` with the satellite's address. Don't forward port 8765
from the internet: the bridge speaks plain `ws://`.

### When the satellite is on another network

The satellite doesn't run Tailscale. It reaches the bridge in one of these
ways:

- **The same network.** Use the bridge computer's LAN address:
  `ws://192.168.1.20:8765/ws`.
- **A route through your router.** If your router sends traffic for the
  Tailscale range to a computer on the satellite's network that runs
  Tailscale as a subnet router, use the bridge's Tailscale address:
  `ws://100.64.0.5:8765/ws`.
- **A TLS proxy.** Put a reverse proxy with a valid certificate in front of
  the bridge, and use its `wss://` address. The satellite checks the
  certificate and refuses one that isn't valid.

The satellite allows `ws://` only to private addresses: loopback, the RFC 1918
ranges, link-local, IPv6 unique local and 100.64.0.0/10, which Tailscale
uses. Anywhere else, it needs `wss://`, so that the token isn't sent
unencrypted.

## Connect the satellite

1. Open the dashboard and go to **Assistant > ChatGPT Dots**.
2. Under **Bridge**, enter the **Bridge address**, for example
   `ws://192.168.1.20:8765/ws`, and the **Token**: the value of
   `DOTDOT_TOKEN` in the bridge's `.env`. Select **Save**.
3. Under **Assistant**, turn on **ChatGPT Dots**. The page shows
   **Connected to chatgpt-dot-call** when the link is up.
4. Under **Call**, select **Check** to measure a round trip to the bridge.

The dashboard never shows the token again, only its last four characters. A
new address removes the stored token, so that it isn't sent to an address you
didn't enter it for.

## Start a call with a wake word

Pinna has no built-in "Hey Dot". Add it as a wake word of your own:

1. Get an openWakeWord model for "Hey Dot". No published model says it.
   Pits trains one on a computer with an NVIDIA GPU, in a container: see
   `docs/pits-hey-dot.md` in the Pits repository. Without a GPU,
   [Create your own wake word](https://www.home-assistant.io/voice_control/create_wake_word/)
   trains one in Google Colab, with `hey dot` as the wake word.
2. Add it on **Voice & sound > Wake words**. See
   [Add your own wake word](/docs/wake-words/#add-your-own-wake-word).
3. Choose it as a wake word, so that the satellite listens for it: under
   **Wake word** on **Voice & sound**, or in Home Assistant while Home
   Assistant chooses. See [Choose the wake words](/docs/wake-words/#choose-the-wake-words).
4. On **Assistant > ChatGPT Dots**, choose it under **Wake word**. The list
   offers only the words the satellite listens for.

From then on, that wake word starts a call instead of a request. Your other
wake words work as before. **Every wake word** sends all of them to ChatGPT
Dots.

## Start a call with the Action button

Turn on **Action button** on **Assistant > ChatGPT Dots**. A press then starts
a call when nothing else is going on. A confirmation, a ringing alarm or a
running request takes the press first, as before. During a call, a press of
Action ends it, whether this switch is on or off.

You can also start and end a call from the dashboard, with **Start call** and
**End call**.

## During a call

| You see or hear | It means |
| --- | --- |
| The ring shows Thinking | The bridge is opening the call |
| The call-connected tone, then the ring shows Listening | The call is open. Talk |
| The ring shows Speaking | ChatGPT is speaking. You can interrupt it |
| The call-ended tone, then the idle ring | The call ended |
| The error ring and the error tone | The call failed. The dashboard says why |
| The red ring | The microphones are off. Nothing is sent |

A call ends when you press Action, when you select **End call**, when nobody
speaks for the **Idle time**, when it reaches the **Longest call**, or when the
link drops. A wake word during a call does nothing.

## Privacy

- The satellite sends no audio before a call starts on it, by your wake word,
  your press or the dashboard. If the bridge reports a call that the satellite
  didn't start, the satellite sends nothing.
- Turning the microphones off, with the button or the dashboard, stops the
  audio at once. A call can't start while they're off.
- When a call ends or the link drops, the satellite stops sending before it
  does anything else.
- Neither the satellite nor the bridge records the audio.
- Anyone near the satellite who says the wake word talks to your ChatGPT
  account, with its memory and past conversations. Recognize who speaks
  ([People](/docs/people/)) doesn't limit this. Choose the wake word and the
  Action switch with that in mind.

## Check the bridge

On the bridge's computer:

```sh
systemctl --user status dotdot-bridge
journalctl --user -u dotdot-bridge -f
```

The dashboard's **Check** measures a round trip through the running link.

## Troubleshooting

**Assistant > ChatGPT Dots** shows the last error under **Call**, with what to
do:

| Error | Do this |
| --- | --- |
| ChatGPT needs a sign-in | ChatGPT signed you out. On the bridge's computer, in `~/.config/dotdot`, run `dotdot login`. If the browser reports that the profile is in use, stop the bridge first with `systemctl --user stop dotdot-bridge`, and start it again afterwards |
| The token is refused | Copy `DOTDOT_TOKEN` from the bridge's `.env` into **Token** again |
| The bridge can't be reached | Check that the service runs, the address and the port, and the firewall |
| The bridge reports an error | Read the bridge's log. If ChatGPT changed its web app, update dotdot and run `dotdot doctor --check-selectors` |
| The bridge isn't compatible | The bridge speaks another protocol version than 1, or another audio format than 16 kHz, mono, 16-bit, 20 ms frames. Update dotdot on the bridge's computer, or set its `[pipewire]` audio back to 16000 Hz, 1 channel, 20 ms frames |

The bridge keeps one satellite at a time: a second satellite that connects
takes over the link from the first.

## Known limitations

- The satellite's echo canceller has no suppressor yet, as in
  [calls between satellites](/docs/calls/#echo). ChatGPT can hear parts of
  its own voice. This hasn't been measured with ChatGPT Dots on a device.
- ChatGPT Dots isn't available in Home Assistant: it has no entities.
- One assistant per wake word is planned, such as "Hey Hermes" for a Hermes
  agent. Today, a wake word goes to ChatGPT Dots or to the satellite's mode.
