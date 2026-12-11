# Device test checklist: Pits on the Echo Dot (2nd gen)

This list is for the first test of Pits on an Echo Dot (2nd gen) with a real
ChatGPT Dot. Nothing on it has run yet. Record each result in the **Result**
column, with the date, the Pits version and what you measured, and copy the
results into the "Tests" section of [pits.md](pits.md). A step that you skip
stays empty: don't mark it passed.

Run the sections in order. Section 1 makes sure that you can undo the
install before anything writes to the device.

You need:

- The Echo Dot (2nd gen), a USB cable, and a computer with `fastboot` and
  `adb`.
- The Pits release files from the draft release
  (`gh release download pits-v<version> --repo KusyFN/Pits`), signed with the
  Pits key. Don't use the files of a dry run: they're signed with a throwaway
  key.
- The Ubuntu server with dotdot's bridge running and signed in to ChatGPT, as
  [ChatGPT Dots](../website/src/content/docs/chatgpt-dots.md) describes.
- A phone or a second computer to time things and to run the dashboard.

## 1. Recovery comes first

| # | Step | Pass when | Result |
| --- | --- | --- | --- |
| 1.1 | If the device runs Amazon's firmware, make the backup in [What you need](../website/src/content/docs/requirements.md#backup-of-the-device) | The backup files exist on your computer and on a second disk | |
| 1.2 | If the device runs Pinna, save `boot_a` and `boot_b` before you write anything (AGENTS.md, "Testing") | Both files exist and aren't empty | |
| 1.3 | Check the release files, on your computer, in their folder: `sha256sum -c SHA256SUMS` | Every line says `OK` | |
| 1.4 | With the device in fastboot (hold Volume Down while you plug it in): `./flash-gen2.sh check` | It reads the device and writes nothing | |
| 1.5 | Read [Recover](pits.md#recover) and [Recover a device](../website/src/content/docs/recovery.md) | You know how to go back to Pinna and to Amazon's firmware | |

## 2. Install and first boot

`flash-gen2.sh root` erases `userdata`: the satellite's settings are gone.

| # | Step | Pass when | Result |
| --- | --- | --- | --- |
| 2.1 | `./flash-gen2.sh root`, then `./flash-gen2.sh boot` | Both finish without an error | |
| 2.2 | Unplug and plug in the device | The ring shows boot progress, then the setup hotspot appears | |
| 2.3 | Join the satellite to Wi-Fi from the setup page | The dashboard opens at the satellite's address | |
| 2.4 | On the dashboard, open **Updates** | It shows **Off**: a Pits image is a development build | |
| 2.5 | Under **Assistant > ChatGPT Dots**, check the status before you turn it on | ChatGPT Dots is off; the rest of the dashboard works | |

## 3. The bridge

| # | Step | Pass when | Result |
| --- | --- | --- | --- |
| 3.1 | Enter the bridge's `ws://` address (LAN or Tailscale) and its token, turn ChatGPT Dots on, select **Save** | The status shows connected, with the time of the last connection | |
| 3.2 | Under **Check the link**, select **Check** | It says "The bridge answered in … ms". Note the milliseconds | |
| 3.3 | Reload the page and open the settings again | The token shows only its last four characters | |
| 3.4 | Enter a wrong token | The status says the token was rejected; no call can start | |
| 3.5 | Enter a public `ws://` address | The dashboard refuses it before it connects | |

## 4. Starting and ending a call

Train and add the "Hey Dot" model first, as [pits.md](pits.md#hey-dot)
describes, and choose it for ChatGPT Dots. Until it exists, test 4.1 with
another wake word that you choose for ChatGPT Dots.

| # | Step | Pass when | Result |
| --- | --- | --- | --- |
| 4.1 | Say "Hey Dot" | The ring shows Thinking, then the call-connected tone, then Listening | |
| 4.2 | Press Action while idle | A call starts as in 4.1 | |
| 4.3 | Press Action during a call | The call-ended tone, then the idle ring. The bridge's log shows the stop | |
| 4.4 | Select **Start call** and then **End call** on the dashboard | The same as 4.1 and 4.3 | |
| 4.5 | Say "Hey Dot" during a call | Nothing happens; the call goes on | |
| 4.6 | Start a call while a timer alarm rings | Refused: the dashboard says to stop the alarm first | |
| 4.7 | Start a call while the satellite answers a Home Assistant request | Refused until the request is done | |
| 4.8 | Start a timer alarm during a call (set a short timer first) | The alarm ends the call | |
| 4.9 | Wait without speaking for the idle timeout (90 s by default) | The call ends by itself | |
| 4.10 | Set the longest call to 1 minute and talk through it | The call ends at 1 minute | |

## 5. Talking to the Dot

| # | Step | Pass when | Result |
| --- | --- | --- | --- |
| 5.1 | Speak Japanese: ask a question and listen to the answer | The Dot understands and answers in Japanese | |
| 5.2 | Hold a conversation of at least five turns | Every turn is heard and answered | |
| 5.3 | Measure the delay: from the end of your sentence to the first sound of the answer, ten times | Record the median and the longest | |
| 5.4 | Interrupt the Dot while it speaks | It stops and listens | |
| 5.5 | Listen for echo: does the Dot react to its own voice? | It doesn't answer itself | |
| 5.6 | Listen for dropouts in both directions over 5 minutes | Record each dropout and when it happened | |
| 5.7 | Turn the volume up and down with the buttons during a call | The Dot's voice follows the buttons | |

## 6. The ring

Compare with [During a call](../website/src/content/docs/chatgpt-dots.md#during-a-call).

| # | State | Pass when | Result |
| --- | --- | --- | --- |
| 6.1 | Idle | The idle ring | |
| 6.2 | Wake word heard | The ring reacts at once | |
| 6.3 | Connecting to the Dot | Thinking | |
| 6.4 | You speak | Listening | |
| 6.5 | The Dot speaks | Speaking | |
| 6.6 | The call ended | The call-ended tone, then idle | |
| 6.7 | Connection error | The error ring and the error tone | |
| 6.8 | Microphones off | The red ring | |

## 7. Mute and lost connections

On the server, `tcpdump` shows whether audio still leaves the satellite. Run
it where the bridge runs, with the bridge's port (8765 by default):

```sh
sudo tcpdump -i any -n port 8765
```

| # | Step | Pass when | Result |
| --- | --- | --- | --- |
| 7.1 | Press the microphone button during a call | The red ring at once; `tcpdump` shows only small control packets, no steady audio stream | |
| 7.2 | Press it again | Audio flows again; the Dot hears you | |
| 7.3 | Mute before a call, then press Action | No call starts; the dashboard says the microphones are off | |
| 7.4 | During a call, block the satellite at the server's firewall for 10 s, then allow it again | The call ends (`link_lost`, the error tone), no audio arrives after the block lifts, and the satellite reconnects by itself | |
| 7.5 | During a call, press Action while the satellite is blocked (as in 7.4) | The call ends on the satellite within 1 s; no audio follows | |
| 7.6 | Restart the bridge's service during a call | The call ends with the error tone, the satellite reconnects, and the next call works | |
| 7.7 | Reboot the server | After it comes back, the satellite reconnects and a call works, without touching the satellite | |
| 7.8 | Let the ChatGPT sign-in expire, or sign out on the server, then start a call | The dashboard says to sign in again on the server | |

## 8. Hours of use

The satellite's CPU and memory are at `http://<satellite>/metrics`
([Prometheus metrics](../website/src/content/docs/metrics.md)).

| # | Step | Pass when | Result |
| --- | --- | --- | --- |
| 8.1 | Note CPU and memory while idle | Record both | |
| 8.2 | Note CPU and memory during a call | Record both; the audio doesn't stutter | |
| 8.3 | Leave the satellite on for 24 hours with a call every hour | Memory doesn't keep growing; every call starts | |
| 8.4 | Check the temperature after a 30-minute call | Record it | |

## 9. What Pinna did before

Turn ChatGPT Dots off for 9.1 to 9.3, then on again for the rest.

| # | Step | Pass when | Result |
| --- | --- | --- | --- |
| 9.1 | Home Assistant: a request with "Okay Nabu" | It answers as before | |
| 9.2 | Standalone mode with your LLM | It answers as before | |
| 9.3 | Timers and reminders | They ring as before | |
| 9.4 | With ChatGPT Dots on, a request with the Home Assistant wake word | It goes to Home Assistant, not to the Dot | |
| 9.5 | Music (Music Assistant, AirPlay or Bluetooth), then a call while it plays | Music plays as before. Record what the call does to it, and whether it plays again after the call | |
| 9.6 | A call between two satellites, if you have two | It works; a ChatGPT Dots call can't start during it | |
| 9.7 | Turn ChatGPT Dots off during a call | The call ends and the link closes | |
