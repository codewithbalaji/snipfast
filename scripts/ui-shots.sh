#!/usr/bin/env bash
# Dev only. Screenshots the UI in a private Xephyr + Openbox (X11, scale 1.25) and puts each next to its reference
# image. Usage: scripts/ui-shots.sh [gallery1 gallery2 gallery3 home editor overlay]...   (default: all)
# Needs Xephyr, openbox, dbus-run-session, ffmpeg, ffplay. Builds debug binaries only. Output: .ai-work/snipping-tool/ui/
#
# `docs` (alone) regenerates the README screenshots in docs/ instead: screenshot-dark/light.png (editor with a pen
# stroke, a highlighter mark and an arrow), home-dark.png, overlay-dark.png. They show only a FAKE desktop drawn here
# (gradient, a fake terminal, lorem ipsum text), never the real screen and never the Microsoft reference images.
# Window crops and click coordinates below are for scale 1.25 on the 1280x820 Xephyr screen.
# Isolation: its own DISPLAY (:88), HOME, XDG dirs and D-Bus session; Wayland variables are removed; it kills only the
# processes it started, and fails if a `snipfast --daemon` appeared meanwhile.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
TARGET="${CARGO_TARGET_DIR:-$ROOT/target}"
OUT="$ROOT/.ai-work/snipping-tool/ui"
D=:88
DRAW_MOUSE=1
SCALE=1.25
THEME_ARG="${UI_THEME:-dark}" # dark | light, for the gallery only; the app follows the system theme
[ $# -gt 0 ] || set -- gallery1 gallery2 gallery3 home editor overlay
DOCS=0
if [ "$*" = docs ]; then DOCS=1; fi
case " $* " in *" docs "*) [ "$DOCS" = 1 ] || { echo "docs cannot be combined with other targets" >&2; exit 2; } ;; esac

CARGO_TARGET_DIR="$TARGET" cargo build --manifest-path "$ROOT/Cargo.toml" --example ui_gallery --bin snipfast
mkdir -p "$OUT"
TMP="$(mktemp -d)"
mkdir -p "$TMP/home/.config/snipfast" "$TMP/run" "$TMP/state" "$TMP/data"
chmod 700 "$TMP/run"
printf 'auto_copy = false\nhotkey = "%s"\n' "${UI_HOTKEY:-}" >"$TMP/home/.config/snipfast/config.toml"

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
# docs: no title bars, so the PNGs show just our own window
NODECOR=
[ "$DOCS" = 1 ] && NODECOR='<applications><application class="*"><decor>no</decor></application></applications>'
cat >"$TMP/rc.xml" <<RC
<?xml version="1.0"?>
<openbox_config xmlns="http://openbox.org/3.4/rc"><placement><policy>Smart</policy><center>no</center></placement>$NODECOR</openbox_config>
RC
DISPLAY=$D setsid openbox --config-file "$TMP/rc.xml" >/dev/null 2>&1 &
PIDS+=($!)
sleep 1

# UI_CLICK="x,y;esc;x,y;drag:x,y,x,y,x,y;move:x,y" (screen px of the Xephyr screen) clicks these points, presses Esc, drags
# along a polyline or just moves the pointer, 0.5 s apart, before the grab (XTest via ctypes).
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
    def move(x, y):
        xt.XTestFakeMotionEvent(ctypes.c_void_p(d), -1, x, y, 0); x11.XFlush(ctypes.c_void_p(d)); time.sleep(0.3)
    if pt.startswith(("drag:", "move:")):
        kind, _, nums = pt.partition(":")
        n = list(map(int, nums.split(",")))
        pts = list(zip(n[::2], n[1::2]))
        move(*pts[0])
        if kind == "move":
            continue
        xt.XTestFakeButtonEvent(ctypes.c_void_p(d), 1, 1, 0); x11.XFlush(ctypes.c_void_p(d)); time.sleep(0.1)
        for (ax, ay), (bx, by) in zip(pts, pts[1:]):
            for i in range(1, 13):
                xt.XTestFakeMotionEvent(ctypes.c_void_p(d), -1, ax + (bx - ax) * i // 12, ay + (by - ay) * i // 12, 0)
                x11.XFlush(ctypes.c_void_p(d)); time.sleep(0.02)
        xt.XTestFakeButtonEvent(ctypes.c_void_p(d), 1, 0, 0); x11.XFlush(ctypes.c_void_p(d)); time.sleep(0.5)
        continue
    x, y = map(int, pt.split(","))
    move(x, y)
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
  ffmpeg -loglevel error -y -f x11grab -draw_mouse "$DRAW_MOUSE" -video_size 1280x820 -i "$D" -frames:v 1 "$TMP/shot.png"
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

# docs: draws a fake desktop (gradient, taskbar, a fake terminal and a fake notes window, lorem ipsum only) and shows it
# on the whole screen, so that every capture and screenshot contains nothing but this.
fake_desktop() {
  local mono=/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf sans=/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf
  local vf="" y=150 line col txt
  vf+="drawbox=x=0:y=770:w=1280:h=50:color=0x10141c@0.85:t=fill,"
  for x in 24 76 128 180; do vf+="drawbox=x=$x:y=781:w=28:h=28:color=0xffffff@0.35:t=fill,"; done
  vf+="drawbox=x=96:y=70:w=780:h=440:color=0x1b1d23:t=fill,drawbox=x=96:y=70:w=780:h=34:color=0x32353f:t=fill,"
  vf+="drawbox=x=112:y=81:w=12:h=12:color=0xff5f57:t=fill,drawbox=x=132:y=81:w=12:h=12:color=0xfebc2e:t=fill,drawbox=x=152:y=81:w=12:h=12:color=0x28c840:t=fill,"
  vf+="drawtext=fontfile=$sans:text='fake terminal':fontcolor=0xb8bcc8:fontsize=15:x=440:y=79,"
  while IFS='|' read -r col txt; do
    vf+="drawtext=fontfile=$mono:text='$txt':fontcolor=$col:fontsize=17:x=116:y=$y,"
    y=$((y + 30))
  done <<'LINES'
0x7ee787|$ ./build --fake-target
0xc9d1d9|fake log line 001 - lorem ipsum dolor sit amet
0xc9d1d9|fake log line 002 - consectetur adipiscing elit
0xc9d1d9|fake log line 003 - sed do eiusmod tempor
0xff7b72|[ERROR] fake error - lorem ipsum dolor sit
0xc9d1d9|fake log line 005 - ut labore et dolore magna
0xe3b341|[WARN] fake warning - aliqua ut enim ad minim
0xc9d1d9|fake log line 007 - veniam quis nostrud
0x7ee787|$ lorem --ipsum
LINES
  vf+="drawbox=x=660:y=420:w=560:h=320:color=0xf4f1ea:t=fill,drawbox=x=660:y=420:w=560:h=34:color=0xdcd6c8:t=fill,"
  vf+="drawtext=fontfile=$sans:text='fake notes':fontcolor=0x555555:fontsize=15:x=900:y=429,"
  y=482
  for txt in "Lorem ipsum dolor sit amet" "consectetur adipiscing elit" "sed do eiusmod tempor incididunt" "ut labore et dolore magna aliqua" "Ut enim ad minim veniam"; do
    vf+="drawtext=fontfile=$sans:text='$txt':fontcolor=0x3a3a3a:fontsize=19:x=684:y=$y,"
    y=$((y + 40))
  done
  ffmpeg -loglevel error -y -f lavfi -i "gradients=s=1280x820:c0=0x16325c:c1=0x8a3f7a:x0=0:y0=0:x1=1280:y1=820:d=1" \
    -vf "${vf%,}" -frames:v 1 "$TMP/desk.png"
  setsid env DISPLAY=$D ffplay -loglevel quiet -noborder -x 1280 -y 820 -left 0 -top 0 "$TMP/desk.png" >/dev/null 2>&1 &
  PIDS+=($!)
  sleep 2
}

# crop <w> <h> <out>: the top-left w x h of the screen grab, to docs/.
crop() { ffmpeg -loglevel error -y -i "$TMP/shot.png" -vf "crop=$1:$2:0:0" "$ROOT/docs/$3"; }

docs_shots() {
  mkdir -p "$ROOT/docs"
  DRAW_MOUSE=0
  fake_desktop
  # pen (red) circles the error line, highlighter (yellow) over the warning, arrow from the notes window to the error
  for th in dark light; do
    SNIPFAST_THEME=$th UI_CLICK="$DOCS_EDITOR_CLICKS" run 6 "$TARGET/debug/snipfast" --capture --mode full
    crop "$DOCS_EDITOR_W" "$DOCS_EDITOR_H" "screenshot-$th.png"
    echo "done: screenshot-$th"
  done
  SNIPFAST_THEME=dark run 5 "$TARGET/debug/snipfast"
  crop "$DOCS_HOME_W" "$DOCS_HOME_H" home-dark.png
  SNIPFAST_THEME=dark run 5 "$TARGET/debug/snipfast" --capture
  cp "$TMP/shot.png" "$ROOT/docs/overlay-dark.png"
  echo "done: home, overlay"
}

DOCS_EDITOR_W=1026 DOCS_EDITOR_H=658 DOCS_HOME_W=1045 DOCS_HOME_H=712
# screen px: pen ellipse round the error line; highlighter tool, bar over the warning line; shapes tool (click twice for
# the flyout), arrow, a click on empty toolbar to close the flyout, then the arrow from the notes to the error line.
DOCS_EDITOR_CLICKS="${DOCS_EDITOR_CLICKS:-drag:460,263,453,269,433,274,402,278,363,281,319,282,275,281,236,278,205,274,185,269,178,263,185,257,205,252,236,248,275,245,319,244,363,245,402,248,433,252,453,257,460,263,453,269;431,31;drag:188,300,465,300;531,31;531,31;705,86;790,31;drag:700,420,478,272;move:1200,800}"
if [ "$DOCS" = 1 ]; then docs_shots; fi
for t in "$@"; do
  case "$t" in
    gallery[123]) run 4 "$TARGET/debug/examples/ui_gallery" "${t#gallery}" "$THEME_ARG"
      case "$t" in gallery1) side "$t" "$ROOT/images/screen-1.jpg" ;; gallery2) side "$t" "$ROOT/images/screen-3.jpg" ;; *) side "$t" - ;; esac ;;
    home) run 5 "$TARGET/debug/snipfast"; side home "$ROOT/images/screen-1.jpg" ;;
    editor) run 6 "$TARGET/debug/snipfast" --capture --mode full; side editor "$ROOT/images/screen-3.jpg" ;;
    overlay) run 5 "$TARGET/debug/snipfast" --capture; side overlay "$ROOT/images/screen-2.jpg" ;;
    docs) ;;
    *) echo "unknown target: $t" >&2; exit 2 ;;
  esac
  echo "done: $t"
done

left="$(comm -13 <(sort <<<"$daemons_before") <(pgrep -f "snipfast --daemon" | sort) || true)"
if [ -n "$left" ]; then
  kill $left || true
  case " $* " in
    *" home "* | *" docs "*) echo "note: the main window started its own daemon (pids: $left); killed it" >&2 ;;
    *) echo "a snipfast --daemon was left running (pids: $left); killed it" >&2; exit 1 ;;
  esac
fi
