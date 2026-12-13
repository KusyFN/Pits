# Pits

English | [日本語](README.ja.md)

Pits is a fork of [Pinna](https://github.com/elsbrock/pinna) that adds voice
calls to ChatGPT Dots. On an Echo Dot (2nd gen), you say a wake word or press
Action, and you talk to the Dot of your own ChatGPT account. The call goes
through a [dotdot](https://github.com/buddyh/dotdot) bridge on a server in
your home.

Everything else is Pinna. Home Assistant, standalone mode (the speech
services, language model or AI agent you choose), timers and alarms, music
and the dashboard work as before.

## Status

Pits is in early development. Its automated tests pass and its image builds,
but it has not run on an Echo Dot (2nd gen), and no call has reached a real
ChatGPT Dot. [docs/pits-device-test.md](docs/pits-device-test.md) lists what
to check on a device.

Pits isn't a Pinna release. It is a personal fork, not affiliated with the
Pinna project. Don't bring Pits's behaviour into questions or bug reports for
Pinna.

## How it works

```
Echo Dot (2nd gen): Pits
  wake word, microphones, echo canceller, speaker, ring, buttons
        │  WebSocket (dotdot's protocol), 16 kHz mono audio
        ▼
Server in your home: dotdot's bridge
  a browser signed in to ChatGPT
        │
        ▼
ChatGPT Dots
```

- The satellite and the bridge exchange audio directly. Nothing transcribes
  or synthesizes speech on the way.
- The browser runs on the server, never on the Echo Dot.
- You sign in to ChatGPT yourself, on the server, with `dotdot login`.
- The satellite needs a token to connect to the bridge. It connects over
  unencrypted `ws://` only to private addresses, such as your LAN or
  Tailscale. Any other address needs `wss://`, and the satellite checks the
  certificate.

## When audio leaves the satellite

The satellite sends its microphones to the bridge only when all three are
true:

- A call started on the satellite: with the wake word, Action or the
  dashboard.
- The bridge reports the call as open.
- The microphones are on.

Nothing from before the wake word is sent. A mute, the end of a call or a
lost link stops the audio at once. Neither the satellite nor the bridge
records audio.

Anyone near the satellite who says the wake word talks to your ChatGPT
account, with its memory and past conversations. Pinna's speaker recognition
doesn't prevent this. Choose the wake word and the Action switch with that in
mind.

## Install

You install Pits in this order. Each step says on which computer its commands
run.

1. Set up the bridge on the server.
2. Get the image for the Echo Dot.
3. Back up the Echo Dot.
4. Write Pits to the Echo Dot.
5. Connect the Echo Dot to Wi-Fi.
6. Connect the Echo Dot to the bridge.
7. Set up the wake word and Action.
8. Make a call.

For a first install, keep the [device test checklist](docs/pits-device-test.md)
at hand and record the results as you go.

### What you need

- An Echo Dot (2nd gen) whose bootloader is unlocked with amonet and has
  Kaeru, a small addition to the bootloader that opens fastboot when the
  system asks for it. Pinna's
  [What you need](website/src/content/docs/requirements.md) says how to
  unlock it.
- A Linux server that stays on. The steps use Ubuntu. The first sign-in to
  ChatGPT opens a browser window, so the server needs a desktop session for
  that once. After that, it runs without one.
- A ChatGPT account with access to Dots.
- A computer to write the device from, with `fastboot`, `adb` and
  `sha256sum`.
- A micro-USB cable. On the Echo Dot (2nd gen), it powers the device and
  connects it to the computer.

### 1. Set up the bridge on the server

Run these commands on the server, as the user that will run the bridge. They
follow dotdot's README; check it for changes.

1. Install the PipeWire tools. dotdot also needs Google Chrome or Chromium;
   install one if neither is there.

   ```sh
   sudo apt install pipewire pipewire-pulse pulseaudio-utils
   ```

2. Install dotdot, either the prebuilt release:

   ```sh
   curl -fsSL https://github.com/buddyh/dotdot/releases/latest/download/install.sh | sh
   ```

   or with Rust's Cargo:

   ```sh
   cargo install dotdot-bridge
   ```

3. Create the configuration in a folder of its own, and make its files
   readable only by you:

   ```sh
   mkdir -p ~/.config/dotdot && cd ~/.config/dotdot
   dotdot init
   chmod 600 .env config.local.toml
   ```

   `dotdot init` writes `config.local.toml` and `.env`. `DOTDOT_TOKEN` in
   `.env` is the token the Echo Dot connects with. Note it for later, and
   keep it secret.

4. In the same folder, from the desktop session, sign in to ChatGPT:

   ```sh
   dotdot login
   ```

   A browser window opens. Sign in to ChatGPT, open your Dot, then close the
   window. Your session cookies are in `.chromium-profile/`; make it readable
   only by you:

   ```sh
   chmod 700 .chromium-profile
   ```

5. Check the setup:

   ```sh
   dotdot doctor --check-selectors
   ```

   It starts the browser without a window and checks that your sign-in works
   and that dotdot still finds the call buttons.

6. Run the bridge as a service that starts with the server:

   ```sh
   dotdot install-service
   sudo loginctl enable-linger "$USER"
   ```

   `dotdot install-service` installs and starts the systemd user unit
   `dotdot-bridge`. `enable-linger` keeps it running when you log out and
   starts it after the server restarts.

7. Check that the bridge runs:

   ```sh
   systemctl --user status dotdot-bridge
   ```

   To follow its log:

   ```sh
   journalctl --user -u dotdot-bridge -f
   ```

The bridge listens on port 8765 of every address of the server
(`host = "0.0.0.0"` in `config.local.toml`). On a network that guests use,
set `host` to the address that the Echo Dot reaches, and let only the Echo Dot
through the firewall. Replace `192.168.1.42` with the Echo Dot's address:

```sh
sudo ufw allow from 192.168.1.42 to any port 8765 proto tcp
```

Don't open port 8765 to the internet: the bridge speaks unencrypted `ws://`.

#### When the Echo Dot and the server are on different networks

The Echo Dot doesn't run Tailscale. It reaches the bridge in one of these
ways:

- On the same network, use the server's LAN address, for example
  `ws://192.168.1.20:8765/ws`.
- If a computer on the Echo Dot's network runs Tailscale as a subnet router,
  and your router sends traffic for the Tailscale range to it, use the
  server's Tailscale address, for example `ws://100.64.0.5:8765/ws`.
- With a reverse proxy that has a valid certificate in front of the bridge,
  use its `wss://` address. The Echo Dot checks the certificate and refuses
  one that isn't valid.

### 2. Get the image for the Echo Dot

Pits's images aren't public. Only people who can push to this repository can
download them, from a draft release.

Sign in to GitHub in a browser, open **Releases** in this repository, open the
draft such as `pits-v0.1.0`, and download all its files into one folder. With
the GitHub CLI, on the computer you write the device from:

```sh
gh release download pits-v0.1.0 --repo KusyFN/Pits --dir pits-v0.1.0
```

In that folder, check the files. Every line must say `OK`:

```sh
cd pits-v0.1.0
sha256sum -c SHA256SUMS
```

You can also build the image yourself: see [Build](#build).

### 3. Back up the Echo Dot

Back up the Echo Dot first if you want to go back to the firmware it runs now.
Writing Pits replaces that firmware and erases the data partition
(`userdata`).

- If it runs Amazon's firmware, back it up with the script in Pinna's
  repository. Only this backup brings Amazon's firmware back. With Amazon's
  firmware running and `adb` able to reach the device, run this on the
  computer you write the device from. It needs about 8 GB of free space:

  ```sh
  git clone https://github.com/elsbrock/pinna.git
  cd pinna
  scripts/backup-gen2.sh ~/echo-backups/echodot2-$(date +%F)
  ```

  Copy the backup folder to a second disk as well.
- If it runs Pinna, you go back by writing a Pinna release the same way.
  Going from Pits back to Pinna also writes the root filesystem and the boot
  image together and erases `userdata`.

### 4. Write Pits to the Echo Dot

Run these commands on the computer you write the device from, in the folder
of step 2.

1. Unplug the Echo Dot.
2. Hold **Volume Down** and connect the Echo Dot to the computer with the
   micro-USB cable.
3. When the light ring changes, release the button. The Echo Dot is now in
   fastboot.
4. Check that the computer sees it:

   ```sh
   fastboot devices
   ```

5. Check the device and the images. This writes nothing:

   ```sh
   ./flash-gen2.sh check
   ```

   The output shows the product name, `BISCUIT` for the Echo Dot (2nd gen),
   the partition sizes and the checksums of the two images.

6. Write the root filesystem. The script checks the files against
   `SHA256SUMS`, asks you to confirm, and writes `system_a`. This erases
   `userdata`.

   ```sh
   ./flash-gen2.sh root
   ```

7. Write the boot image. The script asks you to confirm, writes `boot_a` and
   `boot_b`, and restarts the Echo Dot.

   ```sh
   ./flash-gen2.sh boot
   ```

8. Wait about 20 seconds. When the computer shows a new USB device named
   **Pinna (Echo Dot 2nd gen)**, Pits is running. If it is named
   **Pinna rescue**, the device found nothing it can boot: open
   `http://10.42.0.1` in a browser to see why, and see [Go back](#go-back).

### 5. Connect the Echo Dot to Wi-Fi

You set up Wi-Fi on the Echo Dot's dashboard. With the USB cable still
connected, open `http://10.42.0.1/` in a browser on the computer.

1. Open **Network**. Under **Join a network**, select **Scan**.
2. Select your network, enter its password, and select **Join**. For a
   network that doesn't show its name, select **Join a hidden network** and
   type the name.
3. When the Echo Dot is on the network, the page shows **Keep** followed by
   the network's name, and the Echo Dot's new address. Select **Keep it**.
   Until you do, the device goes back after 5 minutes, or when it restarts.

Without a cable, you can join the Echo Dot's own Wi-Fi network, whose name
starts with **Pinna setup** (password `pinnasetup`), from a phone and set it
up there. That way hasn't been tested on a device yet. Pinna's
[Connect to Wi-Fi](website/src/content/docs/flash.md#connect-to-wi-fi) has the
steps.

The Echo Dot (2nd gen) can't join networks that allow only WPA3, enterprise
(802.1X) networks or WEP networks.

### 6. Connect the Echo Dot to the bridge

From here, open the Echo Dot's new address in a browser, for example
`http://pinna-2a914e.local/`.

1. Go to **Assistant > ChatGPT Dots**.
2. Under **Bridge**, enter the **Bridge address**, for example
   `ws://192.168.1.20:8765/ws`.
3. In **Token**, enter the value of `DOTDOT_TOKEN` from
   `~/.config/dotdot/.env` on the server, and select **Save**.
4. Under **Assistant**, turn on **ChatGPT Dots**. When the link is up, the
   page shows **Connected to chatgpt-dot-call**.
5. Under **Call**, select **Check**. "The bridge answered in … ms" means a
   round trip to the bridge works.

The dashboard shows only the last four characters of the saved token. A new
address removes the stored token: enter the token again for the new address.

### 7. Set up the wake word and Action

No "Hey Dot" wake word model exists in Pinna or in the published collections.
Train one on a computer with an NVIDIA GPU, as
[Train the "Hey Dot" wake word](docs/pits-hey-dot.md) shows. It runs
openWakeWord's training in a container and takes hours; it hasn't been
timed on a GPU yet. Then:

1. On the Echo Dot's dashboard, add `hey_dot.onnx` under
   **Voice & sound > Wake words**, with the phrase `Hey Dot`.
2. Choose **Hey Dot** under **Wake word** on **Voice & sound**, so that the
   satellite listens for it. In Home Assistant mode, while Home Assistant is
   connected, choose it on the device page in Home Assistant instead.
3. On **Assistant > ChatGPT Dots**, choose **Hey Dot** under **Wake word**.
   The list offers only the words the satellite listens for.

Without a GPU, Home Assistant's
[Create your own wake word](https://www.home-assistant.io/voice_control/create_wake_word/)
trains one in Google Colab, in your browser, with `hey dot` as the wake word.

The training uses synthetic English voices. Whether the model hears Japanese
speakers say "Hey Dot" well enough is untested: try it from where you usually
speak, and watch **Recent wakes** on the dashboard.

To start calls with Action, turn on **Action button** on
**Assistant > ChatGPT Dots**.

### 8. Make a call

Say "Hey Dot" or press Action. **Start call** on the dashboard works too.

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

## Use

| You do | It does |
| --- | --- |
| Say the wake word, such as "Hey Dot" | Starts a call |
| Press Action | Starts a call when idle, ends it during a call |
| Press the microphone button | Turns the microphones off. During a call, no audio is sent |
| Press the volume buttons | Changes the volume |
| Open **Assistant > ChatGPT Dots** on the dashboard | Turn it on, the bridge's address and token, the link check, starting and ending a call, the wake word, the idle time, the longest call, reconnecting |

A wake word that you don't route to ChatGPT Dots goes to Home Assistant or
standalone mode, as before.

## Troubleshooting

**Assistant > ChatGPT Dots** shows the last error under **Call**, with what to
do:

| Error | Do this |
| --- | --- |
| ChatGPT needs a sign-in | ChatGPT signed you out. On the server, in `~/.config/dotdot`, run `dotdot login`. If the browser reports that the profile is in use, stop the bridge first with `systemctl --user stop dotdot-bridge`, and start it again afterwards with `systemctl --user start dotdot-bridge` |
| The token is refused | Enter `DOTDOT_TOKEN` from the server's `.env` in **Token** again |
| The bridge can't be reached | Check that the service runs, the address and the port, and the firewall |
| The bridge reports an error | Read the bridge's log. If ChatGPT changed its web app, update dotdot and run `dotdot doctor --check-selectors` |
| The bridge isn't compatible | The bridge speaks another protocol version than 1, or another audio format than 16 kHz, mono, 16-bit, 20 ms frames. Update dotdot, or set `[pipewire]` in `config.local.toml` back to 16000 Hz, 1 channel, 20 ms frames |

A bridge serves one Echo Dot at a time: a second one that connects takes over
the link from the first.

## Go back

- If Pits misbehaves, turn **ChatGPT Dots** off on the dashboard. The Echo
  Dot then runs as Pinna does.
- If a new image doesn't come up, the Echo Dot falls back to the slot that
  booted before. See Pinna's
  [Recover a device](website/src/content/docs/recovery.md).
- To go back to Pinna, write a Pinna release as in
  [step 4](#4-write-pits-to-the-echo-dot): `root` and `boot` together, which
  erases `userdata`.
- To go back to Amazon's firmware, put the Echo Dot in fastboot and run this
  with the `partitions` folder of your backup from step 3. Replace the date
  with the day you made the backup:

  ```sh
  ./flash-gen2.sh restore ~/echo-backups/echodot2-2026-12-12/partitions
  ```

## Images and signing

- The source is public; the images for the Echo Dot are not. They contain
  Amazon's Wi-Fi and Bluetooth firmware and the microphone FPGA bitstream,
  which carry no license.
- A pushed `pits-v*` tag makes GitHub Actions build the image, sign it with
  the Pits key, and put it in a draft release. Only people who can push to
  this repository see a draft release. Don't publish it.
- A Pits image doesn't accept releases signed with Pinna's key
  (`keys/release.pub`), so Pinna's updates can't replace Pits. **System >
  Updates** on the dashboard starts on **Off**.
- To install a newer Pits, write it the same way as the first.

## Build

The image builds on x86_64 Linux, such as the server that runs the bridge.
Nix is recommended, not required. In the repository:

```sh
just keygen      # your own signing key (secrets/release.key and secrets/release.pub)
just all         # kernel, wake word models, root filesystem, boot image
just check       # Rust formatting, Clippy, tests
just web-check   # the dashboard and the website
```

An image built with your own key accepts only images signed with that key:
it and an image signed with the Pits key can't update each other. Never
commit `secrets/`. See [Build in docs/pits.md](docs/pits.md#build).

GitHub Actions' `pits-ci` runs Rust formatting, Clippy and the tests, and the
dashboard's check and build, on every push.

## Documentation

| Document | What it covers |
| --- | --- |
| [docs/pits.md](docs/pits.md) | What Pits adds, the build, images and signing, following upstream, test results, known issues |
| [docs/pits-device-test.md](docs/pits-device-test.md) | The checklist for a device |
| [docs/adr/0050-chatgpt-dots.md](docs/adr/0050-chatgpt-dots.md) | The design and its reasons |
| [website/src/content/docs/chatgpt-dots.md](website/src/content/docs/chatgpt-dots.md) | Setting up the bridge, and the dashboard |

For Pinna itself, see [getpinna.dev](https://getpinna.dev/).

## Following upstream

`upstream` is Pinna (elsbrock/pinna), `origin` is this fork. Upstream's
changes come in with `git rebase upstream/main`. Pits keeps its changes in
new files where it can, and touches upstream's files only with hooks of a few
lines. Upstream's workflows (`ci.yml`, `release.yml`, `deploy-site.yml`) are
turned off in this fork's GitHub settings, not edited. See
[Follow upstream in docs/pits.md](docs/pits.md#follow-upstream).

Pits sends no changes or pull requests to upstream.

## License

MIT, see `LICENSE`. Pinna's copyright notice stays as it is. Exceptions:
`kernel/patches/` and `tools/wmt/` are GPL-2.0, like the code they patch or
come from. Amazon's firmware and the microphone FPGA bitstream aren't in the
repository: `just firmware` fetches them, unmodified, and the MIT license
doesn't cover them.

Parts of Pinna are ported from [LibreEcho](https://github.com/aslater3/LibreEcho).
The ChatGPT Dots client ports parts of [dotdot](https://github.com/buddyh/dotdot)
(MIT); dotdot's bridge isn't included. The notices for ported code are in
`THIRD-PARTY-NOTICES.md`.

Pits, Pinna and dotdot are independent projects, not affiliated with OpenAI
or Amazon. Echo and Echo Dot are Amazon's trademarks. You are responsible for
following ChatGPT's terms of use. When ChatGPT changes its web app, calls can
stop working until dotdot is updated.
