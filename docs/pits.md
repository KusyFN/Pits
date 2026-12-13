# Pits: Pinna with ChatGPT Dots

Pits is a fork of [Pinna](https://github.com/elsbrock/pinna) that adds voice
calls to ChatGPT Dots through a [dotdot](https://github.com/buddyh/dotdot)
bridge. Everything else is Pinna. This page is for whoever maintains the fork:
what it adds, how to build and install it, how it was tested, and how to
follow upstream.

- The design and its reasons: [ADR 0050](adr/0050-chatgpt-dots.md).
- Setting up the bridge and the satellite, and using it:
  [Talk to ChatGPT Dots](../website/src/content/docs/chatgpt-dots.md).

## What Pits adds

New files, which upstream never touches:

| Path | What it is |
| --- | --- |
| `crates/pinna-dots/` | dotdot's protocol, the address rules, the backoff and the call's rules, without I/O |
| `crates/pinnad/src/dots/` | The settings file (`dots.toml`), the link task, the `DotsService` RPCs and their tests with a mock bridge |
| `crates/pinnad/src/voice/dots.rs` | The Brain's side: which wake word or press starts or ends a call, the ring and the tones |
| `proto/pinna/v1/dots.proto` | `DotsService` |
| `dashboard/src/lib/dots.ts`, `dots.svelte.ts`, `dots.test.ts` | The page's logic, its store and its tests |
| `dashboard/src/pages/assistant/Dots.svelte` | **Assistant > ChatGPT Dots** |
| `dashboard/src/gen/pinna/v1/dots_pb.ts` | Generated from the proto |
| `docs/adr/0050-chatgpt-dots.md`, `docs/pits.md` | This documentation |
| `website/src/content/docs/chatgpt-dots.md` | The owner's page |

Upstream files with small hooks. These are where a merge can conflict:

| Path | Hook |
| --- | --- |
| `Cargo.lock`, `crates/pinnad/Cargo.toml` | `pinna-dots`, and `tokio-tungstenite` as a normal dependency |
| `crates/pinna-api/build.rs` | `dots.proto` in `FILES` |
| `crates/pinnad/src/main.rs` | `mod dots`, the tap in the capture loop, `Shared::dots`, the task, `with_dots` |
| `crates/pinnad/src/voice.rs` | `mod dots`, `Shared::dots`, `Input::Dots`, the wake word and button branches, the ring's base, the mute |
| `crates/pinnad/src/voice/call.rs` | A call between satellites can't ring in during a Dots call |
| `crates/pinnad/src/voice/tests.rs` | The Brain's Dots tests, at the end |
| `crates/pinnad/src/api.rs`, `crates/pinnad/src/web.rs` | `DotsApi` and its route |
| `dashboard/src/App.svelte`, `src/lib/router.svelte.ts`, `src/lib/view.ts` | The page's route |
| `dashboard/mock/backend.ts`, `mock/plugin.ts` | `DotsService` in `npm run dev:mock` |
| `website/src/lib/site.ts`, `website/src/content/docs/crates.md` | The page in the sidebar, the crate in the map |
| `website/src/content/docs/api-reference.md` | Generated from the proto |
| `THIRD-PARTY-NOTICES.md` | dotdot's license |
| `README.md`, `README.ja.md` | Rewritten for Pits with the install steps, in English and in Japanese. Change both together. On a rebase, keep Pits's README and read upstream's change for anything that applies to Pits |

## Follow upstream

The remotes are `upstream` (elsbrock/pinna) and `origin` (the fork). Work
happens on `feat/chatgpt-dots`. Nothing goes to upstream.

On your computer, in the repository:

```sh
git fetch upstream
git switch feat/chatgpt-dots
git rebase upstream/main
```

Then:

1. Resolve conflicts in the hooks above. Each hook is a few lines; keep
   upstream's change and put the hook back.
2. Regenerate the generated files, which conflict often but never need a hand
   merge:

   ```sh
   cd dashboard && npm ci && npm run generate
   ```

3. If upstream added ADR 0050 or later, renumber this fork's ADR to the next
   free number, across all branches:

   ```sh
   git log --all --name-only --format= -- docs/adr/ | sort -u
   ```

4. Run the checks below, then push with `git push --force-with-lease origin
   feat/chatgpt-dots`.

When dotdot releases a new protocol version, compare its `src/protocol.rs`
with `crates/pinna-dots/src/protocol.rs`. The tests in `protocol.rs` pin the
JSON to the bytes dotdot sends.

## Build

Pinna's images build on an x86_64 Linux computer, such as the bridge's Ubuntu
server. See [Build Pinna](../website/src/content/docs/build.md): `just
keygen` creates your signing key, and `just all` builds
`build/pinna-boot.img` and `build/pinna.root.img`.

The checks run anywhere `cargo`, `node` and `npm` run:

```sh
just check
just web-check
```

Without a Rust toolchain on the computer, run the Rust checks in Docker, from
the repository's root folder:

```sh
docker run --rm -v "$PWD":/src -v pits-cargo:/usr/local/cargo/registry -v pits-target:/src/target -w /src rust:1.95-bookworm bash -c 'cargo fmt --all --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace'
```

## Continuous integration

Pinna's own workflows don't run on this fork: `ci.yml` needs a nixbuild.net
token, `release.yml` signs with Pinna's key, and `deploy-site.yml` publishes
getpinna.dev. They are turned off in the fork's Actions settings, not edited,
so that rebases on upstream don't conflict. To check, on your computer:

```sh
gh workflow list --all --repo KusyFN/Pits
```

Pits has three workflows of its own:

- `.github/workflows/pits-ci.yml` runs on every push to `main`, `feat/**` and
  `fix/**`, and on pull requests: `cargo fmt --all --check`, `cargo clippy
  --workspace --all-targets -- -D warnings`, `cargo test --workspace`, and
  the dashboard's `npm run check` and `npm run build`.
- `.github/workflows/pits-image.yml` builds the image. See the next section.
- `.github/workflows/pits-vm.yml`, started by hand, runs the virtual machine
  tests on GitHub's runners: `just vm-test-x86` and `just vm-rescue-test-x86`
  under KVM, and `just vm-test`, `just vm-rescue-test` and
  `just vm-update-test` for armhf under QEMU's emulated CPU. It signs with a
  throwaway key and uploads nothing. To start it, on your computer:

  ```sh
  gh workflow run pits-vm.yml --repo KusyFN/Pits --ref main
  ```

## Image and signing

`pits-image.yml` builds the files for the Echo Dot (2nd gen) on a GitHub
runner, with the same Nix parts and scripts as Pinna's `release.yml`:

| File | What it is |
| --- | --- |
| `pinna-<version>.root.img` | The root filesystem, signed, with a dm-verity hash tree |
| `pinna-boot.img` | The boot image |
| `manifest.json`, `manifest.json.sig` | The signed update manifest |
| `flash-gen2.sh` | The script that writes the files over fastboot |
| `SHA256SUMS` | The SHA-256 checksum of every file above |

Pits signs with a key of its own, never with Pinna's `keys/release.pub`. The
workflow stops if the key it would compile in is Pinna's: a satellite that
trusts Pinna's key would install Pinna's updates and lose Pits.

The source of Pits is public; its images are not. The root contains
Amazon's Wi-Fi and Bluetooth firmware and the microphone FPGA bitstream
(`scripts/fetch-firmware.sh`), which carry no license. So the workflow never
uploads a workflow artifact, which anyone with a GitHub account could download
from a public repository. A release build goes to a draft release, which only
people who can push to KusyFN/Pits see.

Started by hand (**Actions > pits-image > Run workflow**), it is a dry run: it
signs with a throwaway key, checks the files and uploads nothing. It can't
read `PITS_RELEASE_KEY`, because the `pits-release` environment admits only
`pits-v*` tags. Without nixbuild.net the runner builds the cross compiler and
the kernel itself, so the first run takes hours.

To build a release that you install:

1. Create the key, on your computer, in the repository. It writes
   `secrets/release.key` and `secrets/release.pub`, which git ignores:

   ```sh
   just keygen
   ```

   Keep `secrets/release.key` safe, offline as well. A satellite installed
   with this key accepts only images signed with it. If you lose the key,
   the next install is a key change: `flash-gen2.sh root` and `boot`
   together, which erase `userdata`.
2. On GitHub, open **Settings > Environments**, create the environment
   `pits-release`, and limit it to the tags `pits-v*`. Add the secret
   `PITS_RELEASE_KEY` with the content of `secrets/release.key`, and the
   variable `PITS_RELEASE_PUB` with the content of `secrets/release.pub`.
3. Tag and push, on your computer:

   ```sh
   git tag pits-v0.1.0
   git push origin pits-v0.1.0
   ```

The workflow uploads the files to a draft release. Keep it a draft and
download the files from the release page while you're signed in to GitHub, or
on your computer:

```sh
gh release download pits-v0.1.0 --repo KusyFN/Pits --dir pits-v0.1.0
```

Don't publish the release: publishing makes the images, with Amazon's
firmware, public.

To check downloaded files, in the folder that holds them:

```sh
sha256sum -c SHA256SUMS
```

`flash-gen2.sh` runs the same check before it writes anything.

## Updates stay separate from Pinna's

- A Pits image is a development build in Pinna's terms (ADR 0022): it
  compiles in a key other than `keys/release.pub`, so **Updates** starts on
  **Off**.
- If you switch **Updates** to **Stable** or **Beta**, the satellite asks
  Pinna's release service, and every Pinna release fails the signature check:
  "The release's signature doesn't match the key this satellite trusts, so it
  isn't installed." Nothing is written.
- Pits has no release service. Install a new Pits release the way you
  installed the first: with `flash-gen2.sh`, or by URL under **Updates** if
  you host the files over HTTPS.
- Pits tags are `pits-v*`, Pinna's are `v*`: Pinna's `release.yml` never
  starts on a Pits tag, even if it is turned on again.
- `renovate.json` comes from upstream. Renovate runs only where its GitHub
  app is installed, which isn't the case for this fork.

## "Hey Dot"

No published openWakeWord model says "Hey Dot". The
[Home Assistant Wake Word Collection](https://github.com/fwartner/home-assistant-wakewords-collection)
has none (checked on 2026-12-11), and Pinna has none built in. dotdot has no
model either: its satellite spots the phrase with a general keyword model
(ADR 0050 says why Pits doesn't take that engine).

[Train the "Hey Dot" wake word](pits-hey-dot.md) trains one with
openWakeWord's training script, in a container on a computer with an NVIDIA
GPU, and adds it to the satellite. Without a GPU, Home Assistant's
[Create your own wake word](https://www.home-assistant.io/voice_control/create_wake_word/)
trains one in Google Colab, with `hey dot` as the wake word; skip its last
steps, which add the word to Home Assistant, and add the file on the
dashboard as the guide shows.

Both train on synthetic English voices. Whether the model hears Japanese
speakers say "Hey Dot" well enough is untested: try it from where you usually
speak, and watch **Recent wakes** (see
[Tune the wake word](../website/src/content/docs/wake-words.md#tune-the-wake-word)).

## Install on the Echo Dot (2nd gen)

Pits isn't a Pinna release, so the browser installer and `pinnactl update`
can't install it. You install your own build from fastboot, as
[Install from a terminal](../website/src/content/docs/flash.md#install-from-a-terminal)
describes.

Before you start:

- If the device still runs Amazon's firmware, make the backup that
  [What you need](../website/src/content/docs/requirements.md#backup-of-the-device)
  describes. Only the backup brings that firmware back.
- If the device runs Pinna, your build is a key change: write the root
  filesystem and the boot image together.
- `scripts/flash-gen2.sh root` erases `userdata`: the satellite's settings,
  including `dots.toml`, are gone, and you set it up again on the dashboard.

Then, on your computer, with the device in fastboot (hold Volume Down while
you plug it in), in the folder with the release files, or in the repository
after `just all`:

```sh
./flash-gen2.sh check
./flash-gen2.sh root
./flash-gen2.sh boot
```

In the release folder, `flash-gen2.sh` checks each file against
`SHA256SUMS` before it writes it. `check` reads the device and writes
nothing.

For a first install, follow [the device test checklist](pits-device-test.md):
it puts the backup and the recovery steps first, and records what to check
on the satellite.

### Recover

- **The satellite boots, but Pits misbehaves.** Turn **ChatGPT Dots** off on
  the dashboard. The satellite then runs as Pinna does.
- **A new Pits image doesn't come up.** The satellite has two slots and
  falls back to the one that booted before (ADR 0019). See
  [Recover a device](../website/src/content/docs/recovery.md).
- **Back to Pinna.** Install a Pinna release the same way, `root` and
  `boot` together: it is a key change and erases `userdata`.
- **Back to Amazon's firmware.** Restore your backup with
  `./flash-gen2.sh restore`.

## Tests

| Test | Where it runs | Result (2026-12-11 to 2026-12-12) |
| --- | --- | --- |
| `cargo fmt --all --check`, `cargo clippy --workspace --all-targets -- -D warnings` | Docker, `rust:1.95-bookworm` (aarch64) | Clean |
| `cargo test --workspace` | Docker, as above | All crates but one passed. `pinna-dots`: 11 unit tests and 26 session tests. `pinnad`: 1454 passed, 1 failed, 1 ignored. The failure is `sendspin::tests::a_session_from_the_handshake_to_audio_in_the_lane`, which fails the same way on upstream's `main` (d04dd15) in this container, without any Pits change: see "Known issues" |
| `pinnad`'s `dots` module: 29 tests | A mock dotdot bridge on loopback, and unit tests | Passed. Besides the earlier ones: a stop and a mute while the start queue is full, a bridge that goes silent during a call (the link drops after the liveness timeout, the call ends with `link_lost`, no audio follows, the satellite reconnects), a bridge with another audio format (no start, an `incompatible` error), and the send and close time limits against a socket that never takes data |
| Brain tests for ChatGPT Dots: 14 | Unit tests, no task | Passed: the dashboard's start refused like a wake word's (alarm, open call, request), no request from the dashboard during a call, the start claim keeping Home Assistant out, a press right after a start cancelling it, a timer alarm ending the call, the dashboard's end, and a dropped start releasing the claim |
| `pinna-dots` compatibility | Session tests | Passed: protocol version 2, 24 kHz, and another encoding, channel count or frame length are refused; the expected format or none starts the call |
| Compatibility with dotdot's own bridge | dotdot's `BridgeServer` at `e02bb08`, unmodified, with an echo backend instead of Chrome, in a throwaway harness | Passed: a wrong token gets 401, `hello` and `welcome`, a start, 10 frames there and back, a stop. Not repeated after the compatibility check, which accepts dotdot's `welcome` as the session tests show |
| Dashboard: `npm run check` (design tokens, generated code, unit tests, `svelte-check --fail-on-warnings`) | macOS | Passed |
| Dashboard in a browser | `npm run dev:mock` | Saving the token, turning ChatGPT Dots on, starting and ending a call, a refused public `ws://` address, unsaved text surviving a switch |
| `pits-ci.yml` | GitHub Actions, `ubuntu-24.04` | Passed (runs 48794099827 and, after the start expiry and the stall tests, 48834215078 on 64db9e5): fmt, clippy, every test of the workspace, the dashboard's check and build |
| `pits-image.yml`, a dry run | GitHub Actions, `ubuntu-24.04` (run 48813827565, 1 h 13 min) | Passed: every part built on the runner, the root and the boot image, `SHA256SUMS` checked (`OK` for every file), the root's signature and dm-verity hash checked by `pinna-image verify`. The signed manifest names only `echo-dot-2`. Signed with a throwaway key, nothing uploaded. The release files also hold `install-echo-dot-5.sh` and `pinna-boot-mt8519.itb`, which upstream's `just release` always copies; no Echo Dot (5th gen) uses them, because the manifest doesn't name that model |
| `pits-image.yml`, release `pits-v0.1.0` | GitHub Actions, `ubuntu-24.04` (run 48838215081, 1 h 8 min) | Passed: built from 70ba606, signed with the Pits key `269d6dad…81022`, the same as `PITS_RELEASE_PUB`. `SHA256SUMS` and `pinna-image verify` passed (root hash `c594d81e…6e5a05`), and the manifest names only `echo-dot-2`. The files are in a draft release, which GitHub answers with 404 to a request without sign-in. Not installed on a device |
| Start expiry | Mock bridge on loopback | Passed: a start older than 10 s is dropped with `StartDropped`, no trigger reaches the bridge, and a start asked for afterwards opens a call. Without the expiry check the test fails (5 of 5 runs) |
| Stop and mute on a stalled link | The task's pump against a stand-in bridge over an in-memory pipe of 4 KiB, which fills when the bridge stops reading; send limit 500 ms, close limit 200 ms | Passed, 20 runs each. A stop or a mute during a stall that clears reaches the bridge first, about 50 ms after it was asked for (the rest of the stall), and no frame captured after it is sent. During a stall that doesn't clear, the link drops about 0.6 s after the stop (the blocked send's limit, then the close's), and no frame from after the stop is sent. Without the fix that applies a stop or a mute before the next microphone frame, the first test failed in 4 of 5 runs |
| `just wakeword-parity` | Docker, a `rust:1.95-bookworm` image with `uv` (aarch64), after `just models` on 2026-12-12 | Passed: tract and onnxruntime agree on all 7 fixtures (worst score difference 2.77e-6) |
| `just e2e` | Docker, as above, with the models | Passed: 18 tests, none skipped, with the real wake word models on the WAV fixtures |
| `just esphome-conformance` | Docker, as above | Passed: 67 tests with aioesphomeapi 46.30.0 |
| "Hey Dot" training container (`scripts/hey-dot/`) | Docker on this Mac, built with torch 2.8.0 for the CPU instead of CUDA (linux/arm64), 6 GB of memory | The whole run passed at tiny sizes (300 clips, 500 steps, 1 AudioSet shard, the validation set as negatives): the downloads and their hashes, clip generation with piper-sample-generator v2.0.0, augmentation, training, the ONNX export, and `check_model.py` (input `[1, 16, 96]`, 205430 bytes). Pinna's own engine loaded the model and ran it over `no-wake-word.wav` (`wakebench`, no detection). Two fixes came out of it: the patch for train.py's `--convert_to_tflite` default, and the memory need: with the full validation set the training was killed at 6 GB, so the smoke run used its first 60,000 frames. Not run on a GPU or at full size; the model of this run wakes on nothing and isn't for use |
| `pits-vm.yml`: `just vm-test-x86`, `just vm-rescue-test-x86` | GitHub Actions, `ubuntu-24.04` with KVM (run 49013161164 on d0e1de5, 1 h 17 min) | Passed: the image boots from slot a on a dm-verity root, pinnad answers the ESPHome API, the virtual Echo Dot (ADR 0014) starts a run from the wake word and its microphone reaches Home Assistant, the dashboard answers on port 80, AirPlay and Sendspin turn on and off, no unit fails, and the health check marks slot a good. Rescue mode: a disk without a root and one without slots stay in rescue, without a reboot after 30 s |
| `pits-vm.yml`: `just vm-test`, `just vm-rescue-test`, `just vm-update-test` | GitHub Actions, `ubuntu-24.04`, armhf under QEMU's TCG (same run, 1 h 2 min) | Passed: the armhf image boots the same way (ESPHome API, dashboard, dm-verity root, `/var` formatted on first boot, slot a marked good, no failed units), rescue mode as for x86_64, and the update test over 4 boots: N+1 downloaded, verified and installed into slot b, a trial boot of slot b marked good, then a broken N+2 in slot a whose pinnad never starts, and the fall back to slot b |

Not run:

- On a device: everything. No Echo Dot (2nd gen) ran Pits. The wake word,
  Action, the ring, the hardware mute, the echo, the delay, Japanese
  conversations, several turns in a row, CPU and memory over hours, and the
  return after the bridge restarts are untested on hardware.
- Against ChatGPT: no call reached a real ChatGPT Dot.
- `just web-check` as a whole: its parts ran one by one, as above.
- Installing `pits-v0.1.0`: the signed image exists as a draft release, and
  no device has run it.
- The device test: [pits-device-test.md](pits-device-test.md) lists every
  step, with what passes. None has run.
- A "Hey Dot" model: none exists yet; see "Hey Dot" above.
- `just vm-hotspot-test`: it needs an image with an SSH key built in, which
  `pits-vm.yml` doesn't make. `just vm-test-arm64` covers the MT8516 kernel
  (ADR 0031), which the Echo Dot (2nd gen) doesn't use.

## Known issues and next steps

- The echo canceller has no suppressor yet (ADR 0037). Measure how much of
  ChatGPT's voice comes back on a device, and tune the call's gain.
- The bridge keeps one client. Two satellites on one bridge take the link
  from each other. One bridge per satellite works.
- A sign-in that expires is reported when a call starts, not before.
- `sendspin::tests::a_session_from_the_handshake_to_audio_in_the_lane` fails
  in the `rust:1.95-bookworm` container on an Apple silicon Mac, on Pits and
  on upstream's `main` alike: the timed source doesn't reach Playing within
  the test's wait. It passed in the same container earlier the same day.
  Pits doesn't change Sendspin. On GitHub's runners (`pits-ci.yml`, run
  48794099827) the whole workspace, this test included, passed.
- In the same container on 2026-12-12, one of upstream's automatic update
  tests failed in each full run of `pinnad`'s tests:
  `an_automatic_install_restarts_only_in_the_window` once, and
  `an_automatic_install_starts_in_the_window_and_restarts_once_quiet` once.
  Both depend on the clock and a 1.5 s wait; the first passed 5 of 5 runs
  on its own. Pits doesn't change updates, and both passed on GitHub's
  runners (run 48834215078).
- Next: one assistant per wake word (ADR 0050, "Later"), and a "Hey Dot"
  model trained for the satellite's microphones.
