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
| `README.md` | A pointer to this page |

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

Then, on your computer, with the device in fastboot:

```sh
scripts/flash-gen2.sh check
scripts/flash-gen2.sh root
scripts/flash-gen2.sh boot
```

To undo it, restore your backup with `scripts/flash-gen2.sh restore`, or
install a Pinna release the same way. See
[Recover a device](../website/src/content/docs/recovery.md).

## Tests

| Test | Where it runs | Result (2026-12-11) |
| --- | --- | --- |
| `cargo fmt --all --check`, `cargo clippy --workspace --all-targets -- -D warnings` | Docker, `rust:1.95-bookworm` (aarch64) | Clean |
| `cargo test --workspace` | Docker, as above | Passed. `pinna-dots`: 15 unit tests and 22 session tests. `pinnad`: 1442 tests, among them 18 for the `dots` module and 7 Brain tests |
| `pinnad`'s `dots` tests | A mock dotdot bridge on loopback | Passed: a refused token (401 Unauthorized), the uplink opening only after a local start and closing on mute and stop, a second start, a bridge crash and the reconnect, the ping round trip, turning off during a call, a start while off, and the settings file's mode |
| Compatibility with dotdot's own bridge | dotdot's `BridgeServer` at `e02bb08`, unmodified, with an echo backend instead of Chrome, in a throwaway harness | Passed: a wrong token gets 401, `hello` and `welcome`, a start, 10 frames there and back, a stop |
| Dashboard: `node --test src/lib/dots.test.ts`, `svelte-check --fail-on-warnings` | macOS | Passed |
| Dashboard in a browser | `npm run dev:mock` | Saving the token, turning ChatGPT Dots on, starting and ending a call, a refused public `ws://` address, unsaved text surviving a switch |

Not run:

- On a device: everything. No Echo Dot (2nd gen) ran Pits. The wake word,
  Action, the ring, the hardware mute, the echo, the delay, Japanese
  conversations, several turns in a row, CPU and memory over hours, and the
  return after the bridge restarts are untested on hardware.
- Against ChatGPT: no call reached a real ChatGPT Dot.
- `just e2e` and `just wakeword-parity`: they need the wake word models
  (`just models`), which weren't fetched.
- `just esphome-conformance`: Pits adds no entity, but the suite wasn't run.
- `just web-check` as a whole: its parts ran one by one, as above.
- The virtual machine tests (`just vm-test-x86` and the others).

## Known issues and next steps

- The echo canceller has no suppressor yet (ADR 0037). Measure how much of
  ChatGPT's voice comes back on a device, and tune the call's gain.
- The bridge keeps one client. Two satellites on one bridge take the link
  from each other. One bridge per satellite works.
- A sign-in that expires is reported when a call starts, not before.
- Next: one assistant per wake word (ADR 0050, "Later"), and a "Hey Dot"
  model trained for the satellite's microphones.
