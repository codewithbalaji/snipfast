#!/usr/bin/env bash
# Dev only. Screenshots the UI in a private Xephyr + Openbox (X11, scale 1.25) and puts each next to its reference
# image. Usage: scripts/ui-shots.sh [gallery1 gallery2 gallery3 home editor overlay]...   (default: all)
# Needs Xephyr, openbox, dbus-run-session, ffmpeg. Builds debug binaries only. Output: .ai-work/snipping-tool/ui/
# Isolation: its own DISPLAY (:88), HOME, XDG dirs and D-Bus session; Wayland variables are removed; it kills only the
# processes it started, and fails if a `snip --daemon` appeared meanwhile.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
TARGET="${CARGO_TARGET_DIR:-$ROOT/target}"
OUT="$ROOT/.ai-work/snipping-tool/ui"
D=:88
SCALE=1.25
THEME_ARG="${UI_THEME:-dark}" # dark | light, for the gallery only; the app follows the system theme
[ $# -gt 0 ] || set -- gallery1 gallery2 gallery3 home editor overlay

CARGO_TARGET_DIR="$TARGET" cargo build --manifest-path "$ROOT/Cargo.toml" --example ui_gallery --bin snip
mkdir -p "$OUT"
TMP="$(mktemp -d)"
mkdir -p "$TMP/home/.config/snip" "$TMP/run" "$TMP/state" "$TMP/data"
chmod 700 "$TMP/run"
printf 'auto_copy = false\nhotkey = ""\n' >"$TMP/home/.config/snip/config.toml"

daemons_before="$(pgrep -f 'snip --daemon' || true)"
PIDS=()
cleanup() {
  for p in "${PIDS[@]}"; do kill -- "-$p" 2>/dev/null || kill "$p" 2>/dev/null || true; done
  rm -rf "$TMP"
}
trap cleanup EXIT

Xephyr "$D" -ac -nolisten tcp -screen 1280x820 >/dev/null 2>&1 &
PIDS+=($!)
sleep 1
# windows at the top-left (not centred), so the crop against the reference lines up
cat >"$TMP/rc.xml" <<'RC'
<?xml version="1.0"?>
<openbox_config xmlns="http://openbox.org/3.4/rc"><placement><policy>Smart</policy><center>no</center></placement></openbox_config>
RC
DISPLAY=$D setsid openbox --config-file "$TMP/rc.xml" >/dev/null 2>&1 &
PIDS+=($!)
sleep 1

# run <seconds> <cmd...>: starts the command in its own group, waits, grabs the screen to $TMP/shot.png, stops it.
run() {
  local wait="$1"
  shift
  setsid env -u WAYLAND_DISPLAY -u WAYLAND_SOCKET -u DBUS_SESSION_BUS_ADDRESS XDG_SESSION_TYPE=x11 DISPLAY=$D \
    HOME="$TMP/home" XDG_CONFIG_HOME="$TMP/home/.config" XDG_RUNTIME_DIR="$TMP/run" XDG_STATE_HOME="$TMP/state" \
    XDG_DATA_HOME="$TMP/data" WINIT_X11_SCALE_FACTOR=$SCALE \
    dbus-run-session -- "$@" >"$TMP/app.log" 2>&1 &
  local pid=$!
  PIDS+=("$pid")
  sleep "$wait"
  ffmpeg -loglevel error -y -f x11grab -video_size 1280x820 -i "$D" -frames:v 1 "$TMP/shot.png"
  kill -- "-$pid" 2>/dev/null || true
  wait "$pid" 2>/dev/null || true
}

# side <name> <reference.jpg|-> : crops our shot to the reference size (padded if smaller) and puts them side by side.
side() {
  local name="$1" ref="$2" ours="$OUT/$1-ours.png"
  if [ "$ref" = - ]; then
    cp "$TMP/shot.png" "$ours"
    return
  fi
  local dims w h
  dims="$(ffprobe -v error -show_entries stream=width,height -of csv=s=x:p=0 "$ref")"
  w="${dims%x*}"
  h="${dims#*x}"
  ffmpeg -loglevel error -y -i "$TMP/shot.png" -vf "pad=max(iw\,$w):max(ih\,$h):0:0,crop=$w:$h:0:0" "$ours"
  ffmpeg -loglevel error -y -i "$ref" -i "$ours" -filter_complex "hstack=inputs=2" "$OUT/$name-side.png"
}

for t in "$@"; do
  case "$t" in
    gallery[123]) run 4 "$TARGET/debug/examples/ui_gallery" "${t#gallery}" "$THEME_ARG"
      case "$t" in gallery1) side "$t" "$ROOT/images/screen-1.jpg" ;; gallery2) side "$t" "$ROOT/images/screen-3.jpg" ;; *) side "$t" - ;; esac ;;
    home) run 5 "$TARGET/debug/snip"; side home "$ROOT/images/screen-1.jpg" ;;
    editor) run 6 "$TARGET/debug/snip" --capture --mode full; side editor "$ROOT/images/screen-3.jpg" ;;
    overlay) run 5 "$TARGET/debug/snip" --capture; side overlay "$ROOT/images/screen-2.jpg" ;;
    *) echo "unknown target: $t" >&2; exit 2 ;;
  esac
  echo "done: $t"
done

left="$(comm -13 <(sort <<<"$daemons_before") <(pgrep -f 'snip --daemon' | sort) || true)"
if [ -n "$left" ]; then
  echo "a snip --daemon was left running (pids: $left); killing it" >&2
  kill $left || true
  exit 1
fi
