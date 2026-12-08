#!/usr/bin/env bash
# Fetch pinned Inter and Literata static TTFs plus licenses into this directory.
set -euo pipefail

INTER_VER="4.1"
INTER_URL="https://github.com/rsms/inter/releases/download/v${INTER_VER}/Inter-${INTER_VER}.zip"
INTER_SHA256="9883fdd4a49d4fb66bd8177ba6625ef9a64aa45899767dde3d36aa425756b11e"

LITERATA_VER="3.103"
LITERATA_URL="https://github.com/googlefonts/literata/releases/download/${LITERATA_VER}/${LITERATA_VER}.zip"
LITERATA_SHA256="f7fb973cafb26cf785cbebaeaf51c18f87c15a3bcf4d82a7d4857564db5b056d"

OUT="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
mkdir -p /tmp/claude-1000
WORK="$(mktemp -d /tmp/claude-1000/fonts.XXXXXX)"
trap 'rm -rf "$WORK"' EXIT

# fetch <url> <sha256> <name>: download and verify into $WORK/<name>.zip
fetch() {
  curl -fsSL --retry 3 -o "$WORK/$3.zip" "$1"
  local got
  got="$(sha256sum "$WORK/$3.zip" | cut -d' ' -f1)"
  if [ "$got" != "$2" ]; then
    echo "sha256 mismatch for $1: expected $2, got $got" >&2
    exit 1
  fi
}

# extract <name> <zip member> <output file>: copy one member out of the archive
# (data only; nothing from the archive is executed).
extract() {
  python3 -I - "$WORK/$1.zip" "$2" "$OUT/$3" <<'PY'
import sys, zipfile
z, member, dest = sys.argv[1:4]
with zipfile.ZipFile(z) as zf, open(dest, "wb") as f:
    f.write(zf.read(member))
PY
}

fetch "$INTER_URL" "$INTER_SHA256" inter
for w in Regular Medium SemiBold Bold; do
  extract inter "extras/ttf/Inter-$w.ttf" "Inter-$w.ttf"
done
extract inter "LICENSE.txt" "LICENSE-Inter.txt"

fetch "$LITERATA_URL" "$LITERATA_SHA256" literata
for w in Regular Italic SemiBold Bold; do
  extract literata "fonts/ttf/Literata-$w.ttf" "Literata-$w.ttf"
done
extract literata "OFL.txt" "LICENSE-Literata.txt"

echo "fonts written to $OUT"
