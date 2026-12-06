#!/usr/bin/env bash
# Builds the icon-font subsets in assets/fonts/ from a pinned Fluent UI System Icons commit.
# Needs: bash, curl, sha256sum, git (hash-object only), python3, and fonttools' pyftsubset in $PYFTSUBSET.
#   python3 -m venv "$V" && "$V/bin/pip" install --only-binary=:all: 'fonttools==4.69.1'
#   PYFTSUBSET="$V/bin/pyftsubset" scripts/build-icon-font.sh
# The outputs are committed, so a normal `cargo build` needs none of this.
# Nothing in assets/fonts/ is touched until every download and the subsets have been verified.
set -euo pipefail

: "${PYFTSUBSET:?set PYFTSUBSET to the pyftsubset from a fonttools 4.69.1 venv}"
REPO=microsoft/fluentui-system-icons
TAG=1.1.347
COMMIT=6c2c9075cf8952ef48369b2475233b6e9761efed # commit the tag 1.1.347 points to
OUT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)/assets/fonts"

# file | sha256 | git blob SHA-1 | bytes   (path inside the repo at $COMMIT)
PINS='fonts/FluentSystemIcons-Regular.ttf|dcbc53cef37733e7b872c9909aec4d09dab7583879ccebc6c8574236280f1efb|cb490ba34cd8a94e2b629c4c22c87bfe937bce86|2911348
fonts/FluentSystemIcons-Regular.json|0b2a831d13a0601e68298ee806971299e18837bb78815170f3464ed476be6ec6|2f33e99464cf552b07ee882ac332c0e0c9731d96|500360
fonts/FluentSystemIcons-Filled.ttf|4bca8bf545d00b7a12c226748d78fd483a77fa314c45dbaed1fedd56cb275eaf|c9a87568e35bf99e2a25cdaed2e8bd670f6a319b|2576340
fonts/FluentSystemIcons-Filled.json|8dd85fdb51650da93404583c12e0823cae4633bb252b8b2c7d6ea839840af101|482ee3d864978f75c48cc73acb0c59bd5fcdcba1|498463
LICENSE|69bc45dc42b9acb96a69823adbc6ae538374e3c0bde169b855b32c48eaaef52f|bc9c36b28f467f7006c4e5f1be4ca0a1a0b895f3|1078'

# use-name | candidates, first existing wins. R: = Regular font, F: = Filled font. Names are Fluent names without ic_fluent_ / _regular|_filled.
GLYPHS='new|R:add_20
photo|R:camera_20
video|R:video_20
rect|R:rectangle_landscape_20,R:square_24,R:screenshot_20
window|R:window_20
full|R:full_screen_maximize_20
free|R:lasso_20
chevron|R:chevron_down_12
delay0|R:timer_off_20
delay3|R:timer_3_20
delay5|R:timer_5_20,R:timer_20
delay10|R:timer_10_20
text-actions|R:scan_text_20
more|R:more_horizontal_20
pen|R:pen_20
pen-filled|F:pen_20
highlighter|R:highlight_20
highlighter-filled|F:highlight_20
eraser|R:eraser_20
shapes|R:shapes_20
crop|R:crop_20
apply|R:checkmark_20
cancel|R:dismiss_20
undo|R:arrow_undo_20
redo|R:arrow_redo_20
save|R:save_20
copy|R:copy_20
ellipse|R:circle_20
line|R:line_horizontal_1_20,R:line_20
arrow|R:arrow_up_right_20,R:arrow_up_right_24
about|R:info_20
m61-record|F:record_20,F:circle_20
m61-stop|F:stop_20,R:stop_20
m61-mic|R:mic_20
m61-mic-off|R:mic_off_20
m61-speaker|R:speaker_2_20,R:speaker_2_24,R:speaker_20
m61-speaker-off|R:speaker_off_20,R:speaker_mute_20
m61-chevron-down|R:chevron_down_12
m61-dismiss|R:dismiss_20
settings|R:settings_20'

TMP="$(mktemp -d)"
trap 'rm -rf "$TMP"' EXIT
mkdir "$TMP/dl" "$TMP/out"

# 1. download + verify (size, sha256, git blob SHA-1)
while IFS='|' read -r file sha blob size; do
  dest="$TMP/dl/$(basename "$file")"
  curl -q --proto =https --tlsv1.2 -fsS --max-filesize "$size" \
    -o "$dest" "https://raw.githubusercontent.com/$REPO/$COMMIT/$file"
  [ "$(stat -c%s "$dest")" = "$size" ] || { echo "size mismatch: $file" >&2; exit 1; }
  [ "$(sha256sum <"$dest" | cut -d' ' -f1)" = "$sha" ] || { echo "sha256 mismatch: $file" >&2; exit 1; }
  [ "$(git hash-object "$dest")" = "$blob" ] || { echo "git blob SHA-1 mismatch: $file" >&2; exit 1; }
done <<<"$PINS"
echo "downloads verified ($REPO $TAG $COMMIT)"

# 2. names -> codepoints (stdlib only, isolated). Prints "use U+XXXX regular|filled fluent_name"; exits 1 if a row has no match.
RESOLVE='
import json, sys
d = {"R": json.load(open(sys.argv[1])), "F": json.load(open(sys.argv[2]))}
kind = {"R": "regular", "F": "filled"}
bad = 0
for row in sys.stdin.read().splitlines():
    use, cands = row.split("|")
    for i, c in enumerate(cands.split(",")):
        f, n = c.split(":")
        cp = d[f].get("ic_fluent_%s_%s" % (n, kind[f]))
        if cp is not None:
            print("%s U+%04X %s %s" % (use, cp, kind[f], n))
            if i:
                print("fallback used: %s -> %s" % (use, n), file=sys.stderr)
            break
    else:
        print("no match: " + row, file=sys.stderr)
        bad = 1
sys.exit(bad)
'
python3 -I -c "$RESOLVE" "$TMP/dl/FluentSystemIcons-Regular.json" "$TMP/dl/FluentSystemIcons-Filled.json" \
  <<<"$GLYPHS" >"$TMP/out/fluent-icons.txt"

# 3. subset each font to its codepoints
for kind in regular filled; do
  ttf="$TMP/dl/FluentSystemIcons-${kind^}.ttf"
  uni="$(awk -v k="$kind" '$3==k {sub("U\\+","",$2); print $2}' "$TMP/out/fluent-icons.txt" | sort -u | paste -sd,)"
  "$PYFTSUBSET" "$ttf" --unicodes="$uni" --layout-features='' --no-hinting --desubroutinize \
    --drop-tables+=GSUB,GPOS --name-IDs='*' --notdef-outline --no-recalc-timestamp \
    --output-file="$TMP/out/fluent-$kind.subset.ttf"
  # every wanted codepoint must really be in the result
  got="$("$(dirname "$PYFTSUBSET")/python3" -I -c '
import sys
from fontTools.ttLib import TTFont
print("\n".join("%04X" % c for c in TTFont(sys.argv[1]).getBestCmap()))' "$TMP/out/fluent-$kind.subset.ttf" | sort -u | paste -sd,)"
  [ "$got" = "$uni" ] ||
    { echo "$kind subset cmap differs from the manifest" >&2; echo " want $uni" >&2; echo " got  $got" >&2; exit 1; }
done
cp "$TMP/dl/LICENSE" "$TMP/out/LICENSE-fluentui-system-icons.txt"

# 4. only now write into the repo
mkdir -p "$OUT"
cp "$TMP"/out/* "$OUT"/
ls -l "$OUT"
sha256sum "$OUT"/*
