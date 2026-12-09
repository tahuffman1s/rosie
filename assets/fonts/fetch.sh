#!/usr/bin/env bash
# Fetch pinned Inter, Literata, Bitter, Noto Serif, Atkinson Hyperlegible and JetBrains Mono NL static TTFs plus licenses into this directory.
set -euo pipefail

INTER_VER="4.1"
INTER_URL="https://github.com/rsms/inter/releases/download/v${INTER_VER}/Inter-${INTER_VER}.zip"
INTER_SHA256="9883fdd4a49d4fb66bd8177ba6625ef9a64aa45899767dde3d36aa425756b11e"

LITERATA_VER="3.103"
LITERATA_URL="https://github.com/googlefonts/literata/releases/download/${LITERATA_VER}/${LITERATA_VER}.zip"
LITERATA_SHA256="f7fb973cafb26cf785cbebaeaf51c18f87c15a3bcf4d82a7d4857564db5b056d"

JBMONO_VER="2.304"
JBMONO_URL="https://github.com/JetBrains/JetBrainsMono/releases/download/v${JBMONO_VER}/JetBrainsMono-${JBMONO_VER}.zip"
JBMONO_SHA256="6f6376c6ed2960ea8a963cd7387ec9d76e3f629125bc33d1fdcd7eb7012f7bbf"

# Single files from pinned upstream commits (raw.githubusercontent.com).
GF="https://raw.githubusercontent.com/google/fonts"
# Bitter 2.x static (the last static release in google/fonts; no BoldItalic exists there).
BITTER_REV="80cd549b6e03c20eb5992251beea1cd6c7f8ed1f"
ATK_REV="1179807583d55291a13604e30b6affd988d08bb4"
NOTO="https://raw.githubusercontent.com/notofonts/noto-fonts/ffebf8c1ee449e544955a7e813c54f9b73848eac"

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

# Monospace for terminals and code: the NL cut has no programming ligatures.
fetch "$JBMONO_URL" "$JBMONO_SHA256" jbmono
for w in Regular Bold; do
  extract jbmono "fonts/ttf/JetBrainsMonoNL-$w.ttf" "JetBrainsMonoNL-$w.ttf"
done
extract jbmono "OFL.txt" "LICENSE-JetBrainsMono.txt"

# fetch_file <url> <sha256> <output file>
fetch_file() {
  curl -fsSL --retry 3 -o "$WORK/f" "$1"
  local got
  got="$(sha256sum "$WORK/f" | cut -d' ' -f1)"
  if [ "$got" != "$2" ]; then
    echo "sha256 mismatch for $1: expected $2, got $got" >&2
    exit 1
  fi
  cp "$WORK/f" "$OUT/$3"
}

B="$GF/$BITTER_REV/ofl/bitter"
fetch_file "$B/Bitter-Regular.ttf" 1e12bf5775872f2769263436e41c4552ff10fe39fb887ce47b30ab681a3bea08 Bitter-Regular.ttf
fetch_file "$B/Bitter-Bold.ttf" 917e378ba9d105bcc360431c196735310dad63676a44e7067055d11b43a31d14 Bitter-Bold.ttf
fetch_file "$B/Bitter-Italic.ttf" e40756137ac02f3d5fa8a9f0be0d8632d1a0fbe82858c74b9e76d6fd50d472fd Bitter-Italic.ttf
fetch_file "$B/OFL.txt" 5fe7f3c9410c29534ddd9dfaf64d3994ed4236096d0d543ae69eacc3b25632b1 LICENSE-Bitter.txt

A="$GF/$ATK_REV/ofl/atkinsonhyperlegible"
fetch_file "$A/AtkinsonHyperlegible-Regular.ttf" 7fb917c89019896d0b52ee84b7cbb3304c18cb90b19a62f5e32712bd23e97669 AtkinsonHyperlegible-Regular.ttf
fetch_file "$A/AtkinsonHyperlegible-Bold.ttf" 5a3b0c8cc8ca545155150b4512a1fa248298df121c50d6557e651e61fbdab92f AtkinsonHyperlegible-Bold.ttf
fetch_file "$A/AtkinsonHyperlegible-Italic.ttf" 021beda4d3c6edfc78872e436d74009f9a1bcb294331908fe5747c61d3dcc514 AtkinsonHyperlegible-Italic.ttf
fetch_file "$A/AtkinsonHyperlegible-BoldItalic.ttf" 7a46f1b0ef2f64b61065c1a6b5a11fcb9b019b44062d88ba121a083cc39e86bf AtkinsonHyperlegible-BoldItalic.ttf
fetch_file "$A/OFL.txt" f32d22b3908fcad2c86a74000614ec22e6a7f66ea7e867e616026a27aebdc143 LICENSE-Atkinson.txt

N="$NOTO/hinted/ttf/NotoSerif"
fetch_file "$N/NotoSerif-Regular.ttf" c8f669ceb2c9c60ccf55198b305e08a997ffca79a38cc7eeb551e643cbe66505 NotoSerif-Regular.ttf
fetch_file "$N/NotoSerif-Bold.ttf" 3b2086a869bcded2aeb4416fc281ceec9d6ce3c06756cda19f8f763636204e7d NotoSerif-Bold.ttf
fetch_file "$N/NotoSerif-Italic.ttf" 0ea81d6b54fc8aa5dff0fd6ebe7cfa431e9e6cf747a8d4aa33581fa0aaccffea NotoSerif-Italic.ttf
fetch_file "$N/NotoSerif-BoldItalic.ttf" 4fb8737145b4a503d548af4b517afdfc532e44a96ac15378257e825741334eec NotoSerif-BoldItalic.ttf
fetch_file "$NOTO/LICENSE" 0dab92d0544f7b233403f14b84a663bdbfa746982eda629e7f4f9ffe1b036feb LICENSE-NotoSerif.txt

echo "fonts written to $OUT"
