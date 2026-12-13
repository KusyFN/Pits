#!/bin/sh
# Download URL to DEST and check its sha256; leave nothing at DEST on a mismatch.
#   fetch.sh URL DEST SHA256
set -eu
url=$1 dest=$2 want=$3
if [ -f "$dest" ] && [ "$(sha256sum "$dest" | cut -d' ' -f1)" = "$want" ]; then
  exit 0
fi
curl -fL --retry 5 --retry-all-errors -o "$dest.part" "$url"
got=$(sha256sum "$dest.part" | cut -d' ' -f1)
if [ "$got" != "$want" ]; then
  rm -f "$dest.part"
  echo "sha256 mismatch for $url: expected $want, got $got" >&2
  exit 1
fi
mv "$dest.part" "$dest"
