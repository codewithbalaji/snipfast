#!/usr/bin/env bash
# Dev only. Screenshots the UI in a private Xephyr + Openbox (X11, scale 1.25) and puts each next to its reference
# image. Usage: scripts/ui-shots.sh [gallery1 gallery2 gallery3 home editor overlay]...   (default: all)
# Needs Xephyr, openbox, dbus-run-session, ffmpeg. Builds debug binaries only. Output: .ai-work/snipping-tool/ui/
# Isolation: its own DISPLAY (:88), HOME, XDG dirs and D-Bus session; Wayland variables are removed; it kills only the
# processes it started, and fails if a `snipfast --daemon` appeared meanwhile.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
TARGET="${CARGO_TARGET_DIR:-$ROOT/target}"
OUT="$ROOT/.ai-work/snipping-tool/ui"
D=:88
SCALE=1.25
THEME_ARG="${UI_THEME:-dark}" # dark | light, for the gallery only; the app follows the system theme
[ $# -gt 0 ] || set -- gallery1 gallery2 gallery3 home editor overlay

CARGO_TARGET_DIR="$TARGET" cargo build --manifest-path "$ROOT/Cargo.toml" --example ui_gallery --bin snipfast
mkdir -p "$OUT"
TMP="$(mktemp -d)"
mkdir -p "$TMP/home/.config/snipfast" "$TMP/run" "$TMP/state" "$TMP/data"
chmod 700 "$TMP/run"
printf 'auto_copy = false\nhotkey = ""\n' >"$TMP/home/.config/snipfast/config.toml"

daemons_before="$(pgrep -f "snipfast --daemon" || true)"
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

# UI_CLICK="x,y;esc;x,y" (screen px of the Xephyr screen) clicks these points or presses Esc, 0.5 s apart, before the grab
# (XTest via ctypes).
click() {
  [ -n "${UI_CLICK:-}" ] || return 0
  DISPLAY=$D python3 -I -c '
import ctypes, sys, time
x11 = ctypes.CDLL("libX11.so.6"); xt = ctypes.CDLL("libXtst.so.6")
x11.XOpenDisplay.restype = ctypes.c_void_p
d = x11.XOpenDisplay(None)
for pt in sys.argv[1].split(";"):
    if pt == "esc":
        for down in (1, 0):
            xt.XTestFakeKeyEvent(ctypes.c_void_p(d), 9, down, 0); x11.XFlush(ctypes.c_void_p(d)); time.sleep(0.1)
        time.sleep(0.5)
        continue
    x, y = map(int, pt.split(","))
    xt.XTestFakeMotionEvent(ctypes.c_void_p(d), -1, x, y, 0); x11.XFlush(ctypes.c_void_p(d)); time.sleep(0.3)
    for down in (1, 0):
        xt.XTestFakeButtonEvent(ctypes.c_void_p(d), 1, down, 0); x11.XFlush(ctypes.c_void_p(d)); time.sleep(0.1)
    time.sleep(0.5)
' "$UI_CLICK"
}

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
  click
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
    home) run 5 "$TARGET/debug/snipfast"; side home "$ROOT/images/screen-1.jpg" ;;
    editor) run 6 "$TARGET/debug/snipfast" --capture --mode full; side editor "$ROOT/images/screen-3.jpg" ;;
    overlay) run 5 "$TARGET/debug/snipfast" --capture; side overlay "$ROOT/images/screen-2.jpg" ;;
    *) echo "unknown target: $t" >&2; exit 2 ;;
  esac
  echo "done: $t"
done

left="$(comm -13 <(sort <<<"$daemons_before") <(pgrep -f "snipfast --daemon" | sort) || true)"
if [ -n "$left" ]; then
  kill $left || true
  case " $* " in
    *" home "*) echo "note: the main window started its own daemon (pids: $left); killed it" >&2 ;;
    *) echo "a snipfast --daemon was left running (pids: $left); killed it" >&2; exit 1 ;;
  esac
fi
