---
title: pinnactl and the control API
description: Reference for the pinnactl command and the local ConnectRPC API that it uses.
---

`pinnactl` controls a Pinna device from its own command line. It uses the
control API, which `pinnad` serves on the device. Other programs on the device
can use the same API, and so does the [dashboard](/docs/dashboard/).

## pinnactl

Run `pinnactl` on the device, for example over SSH (see
[Log in to a device](/docs/development/#log-in-to-a-device)). By default, it connects to
the API at `http://127.0.0.1:7470`. To use another address, add
`--api <url>` before the command.

| Command | What it does | Output |
| --- | --- | --- |
| `pinnactl status` | Shows the device's state | One line per value, see [Status](#status) |
| `pinnactl status --json` | Shows the state as JSON | The [`Status`](/docs/api-reference/#status) message as JSON |
| `pinnactl volume <0-100>` | Sets the volume | `volume 40%` |
| `pinnactl mute on`, `pinnactl mute off` | Turns the microphones off or on in software | `software mute on` |
| `pinnactl listen` | Starts a request, like the Action button | `listening` |
| `pinnactl stop` | Stops a request, a reply, an announcement or a timer alarm | `stopped` |
| `pinnactl led-test` | Shows the listening, thinking, speaking and muted animations, one second each | `LED test started` |
| `pinnactl watch` | Prints a line each time the state changes, until you press Ctrl+C | See [Watch](#watch) |
| `pinnactl watch --json` | The same, as JSON | One [`Status`](/docs/api-reference/#status) message per line |
| `pinnactl update <manifest>` | Installs an update. See [Update Pinna](/docs/update/) | The steps of the update |
| `pinnactl update --check <manifest>` | Fetches a manifest and checks its signature, without installing anything. `pinnad` runs it for its update checks | One line of JSON: the manifest and why an install would be refused, or why the check failed |

`pinnactl update` doesn't use the API. It runs on the device as `root` and
writes the update directly. It takes these options:

| Option | Default | Description |
| --- | --- | --- |
| `--reboot` | Off | Restarts the device after the update is written |
| `--tries <number>` | `3` | How many times the device tries to start the new version before it goes back |
| `--channel <stable\|beta>` | None | Installs as from that update channel: only a version newer than the running one, and on `stable` no beta. Without it, an older version installs too, and `pinnactl` says so |
| `--expect-version <version>` | None | Installs only that version: the one a check showed |

Every install checks the manifest's signature (`manifest.json.sig`) first,
and refuses a release for another model, a release that needs a newer boot
image than the one that would start it, and an install while a `just push`
extension is in `/var/lib/extensions/pinna-dev`.

### Status

`pinnactl status` prints the device's state. For example:

```text
device:     pinna-2a914e (00:fc:8b:2a:91:4e)
version:    0.4.1-dev.202611152312.gaeafbda
uptime:     3h 12m 05s
last start: restarted (update)
phase:      idle
muted:      no
volume:     40%
home assistant: connected, voice subscribed
wake word:  "Alexa" (armed)
audio:      echodot-pipewire
leds:       is31
timers:
  Pasta: 4m 32s left of 10m 00s
```

- `version` is the version of `pinnad`, and `uptime` is the time since
  `pinnad` started.
- `last start` says how the start before this one ended, for example
  `restarted (update)`. It is left out when the device can't tell.
- `phase` is `idle`, `listening`, `thinking` or `speaking`.
- `muted` is `no`, `yes (hardware)`, `yes (software)` or
  `yes (hardware, software)`.
- `voice subscribed` means Home Assistant has an Assist pipeline for the
  device. In [standalone mode](/docs/standalone/), the device offers Home
  Assistant no voice assistant: the line says only whether Home Assistant is
  connected, and a `mode:` line before it says `standalone, services ready`
  or `standalone, services not ready`, followed by `last failure:` and the
  last failed request's sentence when there is one.
- The wake word line names the active words, or `none chosen`, and is `armed`
  when the device listens for them right now: the microphones are on, and
  either a timer alarm rings, or the device isn't listening to a request and
  can start one. In Home Assistant mode, that means Home Assistant is
  subscribed; in standalone mode, that speech-to-text, the brain and
  text-to-speech have passed their check.
- A paused timer shows `(paused)`.

### Watch

`pinnactl watch` prints one line per change:

```text
listening volume  40%  muted no  ha yes  voice yes  timers 0
thinking  volume  40%  muted no  ha yes  voice yes  timers 0
speaking  volume  40%  muted no  ha yes  voice yes  timers 0
idle      volume  40%  muted no  ha yes  voice yes  timers 0
```

## Control API

The API is a [ConnectRPC](https://connectrpc.com/) service,
`pinna.v1.DeviceService`, defined in
[`proto/pinna/v1/device.proto`](https://github.com/elsbrock/pinna/blob/main/proto/pinna/v1/device.proto).
You can call it with any Connect, gRPC or gRPC-Web client. A method that
doesn't stream also takes plain HTTP and JSON. A second service, `pinna.v1.AssistantService`, sets up standalone
mode; see [AssistantService](/docs/api-reference/#assistantservice).

> **The API can change.** Until Pinna 1.0, any release can rename, change or
> remove a method, a field or a value. The release notes say what changed.

`pinnad` serves the API in two places:

- On `127.0.0.1:7470`, which only programs on the device itself can reach.
  It has no authentication: anyone who can reach it can control the device.
  `pinnactl` and the boot health check use this address. It serves
  `DeviceService` only.
- On port 80, with the dashboard, for your network (`[web]` in the
  [developer settings](/docs/configure/#web)). It serves `DeviceService`,
  `AssistantService`, `PeopleService`, and `PeerService`, which the other
  satellites of a [satellite group](/docs/satellite-groups/) call. Without a
  [dashboard password](/docs/dashboard/#who-can-use-the-dashboard), it has no
  authentication. With one, every call needs a session, which `POST
  /auth/login` gives you (see [Sign in](#sign-in)), except `GetSecurity`,
  `SetDashboardPassword`, `StartConfirmation`, `WatchConfirmation` and
  `CancelConfirmation`.
  `/mcp` needs the agent token and `/metrics` the metrics token. The
  satellite group's `PeerService` isn't on this address: it listens on TCP
  port 6054 with its own key (see [Satellite groups](/docs/satellite-groups/)).
  The dashboard's address only answers requests for IP
  addresses, `localhost`, `.local` names, the device's own hostname (its node name, such as `pinna-2a914e`),
  the host of the dashboard address set on the **Network** page, and the names
  in `[web] allowed_hosts`. Other names get `421 Misdirected Request`.

### Methods

The [control API reference](/docs/api-reference/) lists every method of
`DeviceService`, `AssistantService`, `PeopleService` and `PeerService`, with
its request, its response and its errors, and every message and enum they
use. It is generated from the comments in the proto files.

### Sign in

With a dashboard password set, a browser or a script signs in over plain HTTP,
not Connect, because the answer sets a cookie. Both calls take only the
names that the dashboard answers to, and a request from a web page must come
from one of them:

| Call | What it does |
| --- | --- |
| `POST /auth/login` | Takes `{"password": "..."}` as `application/json`, at most 4 KiB. Answers `204` and sets a session cookie that lasts 30 days. Answers `401` for a wrong password, `409` when the satellite has no password, and `429` with `retry_after_s` while sign-ins wait |
| `POST /auth/logout` | Clears the session cookie of this browser. Answers `204`. Use `SignOutEverywhere` to end every session |

Send the cookie with later calls. Without a session, a call to `DeviceService`,
`AssistantService` or `PeopleService` returns `unauthenticated`.

### Example

To read the status with `curl` on the satellite:

```sh
curl -s -X POST -H 'Content-Type: application/json' -d '{}' \
  http://127.0.0.1:7470/pinna.v1.DeviceService/GetStatus
```

From your computer, call the satellite by its name or address on port 80.
With a dashboard password set, sign in first and keep the session cookie,
here in `cookies.txt`. Replace `pinna-2a914e.local` with your satellite's
name:

```sh
curl -s -c cookies.txt -H 'Content-Type: application/json' \
  -d '{"password": "your dashboard password"}' \
  http://pinna-2a914e.local/auth/login
curl -s -b cookies.txt -X POST -H 'Content-Type: application/json' \
  -d '{"percent": 30}' \
  http://pinna-2a914e.local/pinna.v1.DeviceService/SetVolume
```

Without a password, leave out the first command and `-b cookies.txt`. The
same goes for standalone mode's setup, which only this listener serves:

```sh
curl -s -b cookies.txt -X POST -H 'Content-Type: application/json' -d '{}' \
  http://pinna-2a914e.local/pinna.v1.AssistantService/GetAssistant
```

## MCP server

In standalone mode, `pinnad` also serves an MCP server at `/mcp`, on port 80
with the dashboard, so that an AI agent can use the device. Without a
dashboard password it has no authentication, like the dashboard; with one, it
needs the agent token in an `Authorization: Bearer` header. It answers only to
the same names.

- It speaks MCP 2025-06-18 and 2025-03-26, as JSON over HTTP `POST`: no event
  stream, and no batches. A request must be `application/json`, at most
  64 KiB. A request from a web page must come from a name the dashboard
  answers to.
- In Home Assistant mode, every call gets an error that says MCP works in
  standalone mode only.
- Its tools are the device's own, as `device_tools` lists them with `mcp` set:
  volume, the ring light, media and radio, the notification, muting the
  microphones, switching back to Home Assistant mode (`switch_assistant`),
  timers and the time, `updates` and `check_for_updates`, and `speak`,
  `cancel_request` and `status`. `install_update` is for the brain only and
  isn't offered over MCP. A tool switched off with `UpdateAssistant` isn't
  offered. No tool turns the microphones on or makes the device listen.
- It runs two tool calls at once, those from the other members of a
  [satellite group](/docs/satellite-groups/) included. Another call is told the
  device is busy.

## What's next

- [Control API reference](/docs/api-reference/)
- [Set up standalone mode](/docs/standalone/)
- [Home Assistant entities](/docs/entities/)
- [Troubleshooting](/docs/troubleshooting/)
