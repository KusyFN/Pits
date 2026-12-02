# ADR 0040: Nix builds every part but the root, on nixbuild.net in CI

Status: proposed (2026-12-01). Amends ADR 0015 (release builds): the release
workflow no longer builds the kernel, the binaries and the boot images on
its runner. Amended 2026-12-02: with Nix, `just` takes the kernels and the
dashboard from the flake.

## Context

- Nix is how most developers get the tools (`nix develop`), but `just`
  builds everything with those tools in the checkout. Nothing is a Nix
  derivation, so Nix can't cache a result or build it elsewhere.
- The release workflow builds on one GitHub runner for up to five hours. The
  armv7l cross GCC isn't on cache.nixos.org and takes over an hour; the
  kernel and the Rust workspace for four targets take most of the rest.
  Caches in GitHub's Actions cache (magic-nix-cache, the kernel cache,
  rust-cache) are scoped to a ref and evicted after a week unused.
- No CI runs the checks. `just check`, the kernel configuration and the
  dashboard checks run only when someone runs them.
- nixbuild.net builds Nix derivations on demand, for x86_64-linux and
  natively for aarch64-linux and armv7l-linux, and keeps every result as a
  binary cache for the account. A build whose result it has costs nothing.
  Its builds have no network unless they are fixed-output.
- The root filesystem is Debian, installed by mkosi from the live archive
  with apt. It is not reproducible today and needs the network, user
  namespaces and ARM binaries under QEMU for the maintainer scripts.

## Decision

- The flake builds every part of a release except the Debian root and the
  signing: the Rust binaries (armv7 musl, x86_64 musl, the LADSPA plugin for
  both), the WMT helpers, the dashboard, every kernel variant, the
  initramfs, the boot image, the Echo Dot (5th gen) FIT and the trees mkosi
  copies onto the root (`rootfs-extra`, `rootfs-extra-x86`).
- Downloads stay in the scripts that fetch them today
  (`scripts/fetch-firmware.sh`, `fetch-models.sh`, `fetch-busybox.sh`). Nix
  runs each in a fixed-output derivation, so the list of files and their
  hashes stays in one place. The derivation's name carries the script's hash,
  so a changed list can't reuse an old download.
- Nix fetches kernel.org's tarball of `LINUX_TAG` and Debian's packaging at
  `DEBIAN_BASE`, both named in `kernel/source.env`, each checked by its own
  hash in `nix/kernel.nix`. The tarball's hash takes the place of the
  `LINUX_BASE` check. Moving a pin means updating those hashes too; the
  build fails until they match. `kernel/build.sh` takes the unpacked trees
  instead of fetching its own, so Nix and `just kernel` run the same script.
- `just` stays the way to build without Nix. The scripts gain options for
  inputs that are already there; none of them needs Nix.
- The flake's checks are `just check` (fmt, clippy, tests), the kernel
  configuration, the dashboard checks, the release service's tests and the
  boot image round trip.
- CI builds the checks and the packages on nixbuild.net for every push to
  `main`, every pull request from this repository, and when started by hand.
  Pull requests from forks get no token and build nothing there.
- The release workflow builds the parts on nixbuild.net, then runs mkosi and
  seals the root on its runner, with the key in the `release` environment as
  before. The version and, for a dry run, the throwaway public key reach the
  Nix build through the environment (`--impure`); a pure build compiles in
  `keys/release.pub` and reports the workspace version.
- The tree mkosi copies onto the release's root comes from Nix, whose builds
  never see `secrets/`, so an owner's files can't reach a release image. On
  the runner, `PINNA_RELEASE=1` still refuses `secrets/machine-id`
  (`scripts/build-root.sh`).
- The token is a repository secret, `NIXBUILD_TOKEN`, with build and store
  access.

## Consequences

- A release signs binaries that nixbuild.net built. Whoever controls the
  account, or nixbuild.net itself, could change what the project key signs.
  Before, that trust was in GitHub's runners and cache.nixos.org. The key
  itself never leaves GitHub.
- A release takes the time to build what changed. Unchanged parts, above all
  the cross GCC and the kernel, come from the cache.
- Builds cost money past nixbuild.net's free hours per month: CPU time of
  what isn't cached.
- The root is still built on the runner and still not reproducible. Building
  it in Nix needs the Debian packages pinned (snapshot.debian.org) and
  fetched as a fixed-output derivation: a later decision.
- The website isn't built by Nix: its versioned docs come from the release
  tags and `git describe`, which a Nix build doesn't have.

### Amended 2026-12-02: with Nix, `just` takes the slow parts from the flake

Every checkout has its own `build/`, so each worktree built the kernels again,
and `just web` and `just web-check` ran `npm ci` every time. The Nix store
keeps a result for as long as its inputs stay the same, for every checkout on
the computer.

- When `nix` is on `PATH` on x86_64 Linux, the system the flake builds for,
  the kernel recipes but `just kernel-debug`, `just web`, `just web-check`
  and `just kernel-config` build the flake's part or check
  (`scripts/nix-or.sh`). The script copies what the boot images, the tests
  and mkosi read: a kernel's `arch/` and `build/debs/`, and
  `dashboard/dist/`. With `PINNA_NIX=0`, without Nix, or on another system,
  the recipes run their own commands.
- A failed Nix build fails the recipe. It doesn't fall back to the recipe's
  own commands, which would hide the failure.
- The Rust binaries, the LADSPA plugin and the initramfs stay with cargo.
  The flake's Rust source is the whole workspace, so any change builds every
  workspace crate in the part again, where cargo builds only what changed.
- The boot images stay with their recipes. They pack the kernel in `build/`,
  which may be one built with `just kernel-debug`.
- The fetch scripts and `just wmt` stay as they are: the scripts skip the
  files `blobs/` already has, and the WMT helpers build in seconds.
- A flake builds only the files git tracks. The script warns when there
  are untracked files, which the build leaves out, and names the first
  five.
