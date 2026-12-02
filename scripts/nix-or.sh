#!/usr/bin/env bash
# Build a part with the flake and copy it to where its justfile recipe writes
# it, or, without Nix, run the recipe's own commands (ADR 0040, amended
# 2026-12-02). The Nix store keeps a result for as long as its inputs stay
# the same, so every checkout on the computer shares it.
#
#   scripts/nix-or.sh <part> [<from>=<to>]... -- <command>
#
# <part> is one of the flake's packages, or checks.<name>. Each <from>=<to>
# copies <from>, a file or a directory in the result, to <to> in the checkout,
# in place of what is there. <command> is the recipe's own, run by bash when
# nix isn't on PATH or PINNA_NIX=0. A failed Nix build fails; it doesn't run
# <command> instead.
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
usage() {
  echo "usage: nix-or.sh <part> [<from>=<to>]... -- <command>" >&2
  exit 2
}

[ $# -gt 0 ] || usage
part=$1
shift
places=()
while [ $# -gt 0 ] && [ "$1" != -- ]; do
  case $1 in
    # <to> is removed first: it must stay inside the checkout.
    /* | *=/* | *..*) usage ;;
    ?*=?*) places+=("$1") ;;
    *) usage ;;
  esac
  shift
done
[ "${1:-}" = -- ] || usage
shift
[ $# -gt 0 ] || usage

# The flake builds for x86_64-linux only.
if [ "${PINNA_NIX:-}" = 0 ] || ! command -v nix >/dev/null || [ "$(uname -sm)" != "Linux x86_64" ]; then
  exec bash -euo pipefail -c "$*"
fi

untracked=$(git -C "$root" ls-files --others --exclude-standard)
if [ -n "$untracked" ]; then
  echo "nix-or.sh: Nix builds only the files git tracks. git add these, or run with PINNA_NIX=0:" >&2
  head -n 5 <<<"$untracked" | sed 's/^/  /' >&2
fi

case $part in
  checks.*) attr=checks.x86_64-linux.${part#checks.} ;;
  *) attr=$part ;;
esac
# The link keeps the result from Nix's garbage collection while build/ exists.
mkdir -p "$root/build/nix"
out=$(nix --extra-experimental-features 'nix-command flakes' build --print-out-paths \
  --out-link "$root/build/nix/$part" "$root#$attr")

for place in "${places[@]}"; do
  from=${place%%=*}
  to=$root/${place#*=}
  rm -rf "$to"
  mkdir -p "$(dirname "$to")"
  cp -r "$out/$from" "$to"
  chmod -R u+w "$to"
  echo "${place#*=}: $out/$from"
done
