# snip

A personal clone of the Windows 11 Snipping Tool, as one Rust binary (eframe/egui). Target platforms: Linux (GNOME and KDE on Wayland, plus X11) and Windows 10/11.

Milestone 6 (this state): `snipfast --capture --mode video` (or Video in the main window, Linux) records a screen area to an H.264 MP4 (see "Video recording" below). Milestone 5: the editor has a Text tool that finds the lines of text in the snip and copies them (OCR, Linux, see "Text recognition" below). Milestone 4: `snipfast --daemon` runs a tray icon and a global hotkey on Linux (see "Daemon" below). Before that, `snipfast` opens a main window with New, a mode dropdown and a delay dropdown. New (or `snipfast --capture`) takes a frozen screenshot, lets you select a rectangle, a window, a freeform shape or the whole desktop, copies it to the clipboard, and opens the editor: pen, highlighter, eraser (removes a whole stroke), shapes (rectangle, ellipse, line, arrow), crop, undo and redo, plus Copy and Save (PNG or JPG) of the annotated image. The overlay covers every monitor. Tested on GNOME Wayland with one monitor and on X11 (Xephyr with Openbox) with one monitor. Multiple monitors, window snip on Wayland and the Wayland monitor layout are checked only partly (see "Not verified"). Windows only compiles (`cargo check --target x86_64-pc-windows-msvc`); it has not been run, and `snipfast --daemon` is a stub there (exit 2). Not there yet: the Windows tray and hotkey, text recognition on Windows (it shows "Text recognition is not available on Windows yet"), non-English text, video on Windows, audio, a redaction tool.

## Build and run

```
cargo build --release
./target/release/snipfast                           # main window with New
./target/release/snipfast --capture                 # rectangle snip
./target/release/snipfast --capture --mode free     # freeform
./target/release/snipfast --capture --mode window   # pick a window (see below)
./target/release/snipfast --capture --mode full     # whole desktop, opens the preview directly
./target/release/snipfast --capture --delay 5       # capture 5 s later (0..30), e.g. to catch a menu
./target/release/snipfast --capture --mode video    # Linux: record an area to an MP4 (see "Video recording")
./target/release/snipfast --daemon                  # Linux: tray icon and global hotkey (see "Daemon")
```

`snipfast` with no `--capture` opens the main window in the Windows 11 Snipping Tool style, following the system light or dark theme (`snipfast --mode free --delay 5` preselects the dropdowns). Its toolbar has New, a photo/video toggle, a shape dropdown and a delay dropdown; the hint under it shows the shortcut (the daemon's hotkey, or Ctrl+N without one; the "..." menu has About). Press `+ New` (or Ctrl+N): the window closes and a new process takes the snip, so the window is not in the picture. In the overlay: drag to select, Esc to cancel; the floating toolbar has the photo/video toggle (switching restarts the capture in that mode), a shape menu (Rectangle, Window, Freeform, Full screen, which snips the whole desktop at once) and Close. Esc in an overlay that was started from the main window or from the editor's `+ New` brings the main window back (`--return`, set by snip itself; `--return` without `--capture` is a usage error).

Editor: `+ New` with the same dropdowns, Pen, Highlighter, Eraser, Shapes (colour and size for the active tool), Crop (drag a new rectangle, then Apply or Enter; Cancel or Esc leaves it; a later crop can be larger again), Undo/Redo (Ctrl+Z, Ctrl+Y or Ctrl+Shift+Z), Save (Ctrl+S), Copy (Ctrl+C) and Ctrl+N. Copy, Save and the automatic copy always use the annotated, cropped picture. With `auto_copy` on, the clipboard follows your edits: about a second after the last change, and again when you close the window or press `+ New`. If another program has taken the clipboard in the meantime, snip does not overwrite it, and the window then asks before it closes.

Needs a Rust toolchain (edition 2024) and no extra system packages to build. On GNOME or KDE Wayland a working `xdg-desktop-portal` with a Screenshot backend (xdg-desktop-portal-gnome or xdg-desktop-portal-kde) is required at run time.

## Text recognition (OCR, Linux)

In the editor, choose **Text**. snip finds the lines of text in the picture (the part left after a crop, without your annotations) and draws a box around each one. **Copy all text** copies every line, one per line, in reading order. Click a box to copy just that line. The text is never drawn in the window or written to a log. Ctrl+C still copies the image; line copy is mouse-only. Crop first for a smaller, faster run: a new crop starts a new run.

- **Needs `tesseract`**, which is optional: `sudo apt install tesseract-ocr` (this pulls in the English data). Without it, Text shows that install line and nothing else changes. snip uses the system `tesseract` command with English only (`-l eng`), page mode 3. Other languages and custom `TESSDATA_PREFIX` installs are not supported: the environment is cleared on purpose.
- **Which tesseract:** `/usr/bin/tesseract`, then `/usr/local/bin/tesseract`, then the absolute entries of `PATH`. A candidate is refused if the file or its folder is world-writable, or if the file belongs to neither root nor you. So a `tesseract` in `~/.cargo/bin` or a pyenv shim does not shadow the system one when `/usr/bin` has it. It must list `eng` in `tesseract --list-langs`.
- **Limits:** images over 3840x2160 px are refused ("crop it first"); a run is stopped after 60 s; at most one tesseract runs at a time, and it is killed when you crop again, close the window or press `+ New`. Images up to 1 megapixel are enlarged 2x first (small text is read much better); words tesseract is less than 60% sure of are left out, so Copy all text can have gaps. Line boxes come from tesseract's layout analysis, so side-by-side columns are separate lines.
- **Windows:** not yet. The Text tool says "Text recognition is not available on Windows yet"; the Windows built-in OCR comes with the Windows pass.

Checks used during development: `cargo test`, `cargo clippy --all-targets -- -D warnings`, `cargo deny check`.

## Video recording (Linux)

Choose **Video** in the main window (or `snipfast --capture --mode video`, or `default_mode = "video"` for the daemon). In the overlay drag an area, or press **Full** for the whole first monitor (winit's monitor 0). Then choose where to save the `.mp4` (a name without `.mp4` gets it appended, and an appended name that already exists is refused). A small always-on-top window shows the area; **move it out of the area first** (on Wayland a window cannot place itself, so it can end up in the recording), then press **Start**. It shows a red dot, a timer and **Stop**. Stop is greyed for about a second until the first frames are written. Closing the window (the close button or Alt+F4) stops the recording first and closes when the file is finished. You get an H.264 MP4, at most 30 frames per second, with the mouse cursor, without audio.

- **Needs system packages:** `sudo apt install gstreamer1.0-tools gstreamer1.0-pipewire gstreamer1.0-plugins-good gstreamer1.0-plugins-bad gstreamer1.0-plugins-ugly` (plus `setpriv` from util-linux, which Ubuntu has). Without them Start says so and nothing else changes. snip itself does not link GStreamer: it runs the system `gst-launch-1.0` (found like `tesseract`: `/usr/bin`, `/usr/local/bin`, then absolute `PATH` entries, refused if world- or group-writable) as a child, with the PipeWire stream on its stdin and the output file on its stdout. The encoder is x264 (`ultrafast`, one thread, constant quality); without it Start says to install `gstreamer1.0-plugins-ugly`.
- **Wayland (GNOME):** the ScreenCast portal. The first time, GNOME shows its screen picker: choose the screen that holds your area. The choice is remembered (see below), and GNOME's own screen-sharing indicator shows while a recording runs; its stop button ends the recording and the file is complete. Share only one screen, and the one the area is on: if its shape does not match, snip refuses and forgets the saved choice. Two monitors with the same aspect ratio are not told apart (not verified with several monitors).
- **X11:** `ximagesrc` records the area (no portal, no system indicator, so the timer window is the indicator and cannot be minimised). Not verified: it was only checked as pipeline text, not run on an X server.
- **Limits:** a recording stops after 4 hours (the timer window ends it and saves the file; a frame cap in the recorder is a second limit if snip itself dies). If snip is closed or killed in any way (even `kill -9`) while recording, the kernel tells the recorder to finish and the file is complete (the child runs under `setpriv --pdeathsig INT`; tested with a test video source, not with a real screen stream). A normal stop gives a plain MP4 (checked with a test source); if the recorder has to be killed it stays readable up to the last second (measured with a test source).
- **Windows:** not yet ("Video recording is not available on Windows yet").
- **Remembered screen choice.** snip asks GNOME to remember the choice ("until revoked") and keeps the restore token in `~/.local/state/snipfast/screencast.token` (folder 0700, file 0600, only readable by you). Deleting that file makes GNOME ask again on the next recording. It does not remove GNOME's stored permission. The grant lives in the portal permission store (table `screencast`, entries for `io.github.codewithbalaji.SnipFast`). To revoke it:

```
S=(--session --dest org.freedesktop.impl.portal.PermissionStore --object-path /org/freedesktop/impl/portal/PermissionStore)
P=org.freedesktop.impl.portal.PermissionStore
A=io.github.codewithbalaji.Snip
for k in $(gdbus call "${S[@]}" --method "$P.List" screencast | grep -o "'[^']*'" | tr -d "'"); do
  gdbus call "${S[@]}" --method "$P.Lookup" screencast "$k" | grep -qF "'$A'" \
    && gdbus call "${S[@]}" --method "$P.DeletePermission" screencast "$k" "$A"
done
```

  (Works in bash and zsh. `DeletePermission(table, id, app)` removes only snip's grant, not another app's on the same entry; its signature was checked with `gdbus introspect` on the GNOME this was developed on, but it was not run, so that the picker then comes back is not checked. If an empty entry is left behind, `Delete screencast "$k"` in place of `DeletePermission ...` removes the whole entry.) The remembered choice only works because snip registers its app id with the portal (the same `io.github.codewithbalaji.SnipFast` as the daemon); if that fails, the picker shows every time and nothing is stored.
- **The hotkey cannot record by itself.** With `default_mode = "video"` the hotkey or tray only opens the area picker; a recording always needs your drag, the save dialog and your Start click. There is no flag to start a recording without them.

## Window snip

- **X11:** pick Window (or start with `--mode window`), hover to highlight the front-most window, click to snip exactly the highlighted frame. This needs an EWMH window manager (Openbox, GNOME, KDE and the like). Without one, snip prints a warning and Window finds nothing. The frame is the window plus the window manager's border and title bar (`_NET_FRAME_EXTENTS`), minus a GTK client-side shadow (`_GTK_FRAME_EXTENTS`). Menus and tooltips cannot be picked, a window half off-screen is cut at the screen edge, and a window covered by another one shows the covering pixels, because the cut comes from the frozen screenshot. Minimised and hidden windows, the desktop and docks are skipped. snip reads only window geometry, map state, state, type and frame extents. It never reads titles, classes or process ids.
- **Wayland (GNOME):** apps cannot list windows, so snip hands off to GNOME's own screenshot tool (the portal's interactive mode): pick Window there, click a window, confirm the "Share" dialog, and the image opens in the editor. Esc there cancels. What GNOME itself does on this path (Shell 50.1, read from its source, not something snip does or can switch off): it copies the PNG to the clipboard with no hint for clipboard history, writes a PNG to `~/Pictures/Screenshots` (snip deletes it; it stays if you deny Share, not verified), adds a "Recent" entry and shows a "Screenshot captured" notification. Because of the clipboard copy, Window is hidden on Wayland when `clipboard_history = false` (also the safe default after an invalid config), and `snipfast --mode window` then exits with code 2. The Window entries show this note as a tooltip. wlroots portals reportedly ignore the interactive request (not verified, wlroots is out of scope). KDE is not checked.
- **Windows:** window rectangles come from `xcap` and the cut from the frozen desktop. It compiles; it has not been run.

## Multiple monitors

One overlay window per monitor; the toolbar is on the first one (winit's monitor 0, which may not be your primary). A rectangle or freeform selection stays on the monitor where the drag started. Window picks a whole window even if it spans monitors. Full is the whole desktop (all monitors); if the desktop is wider or taller than 8192 px (the GPU texture limit), Full uses monitor 0 and says so, and a selection larger than 8192 px is refused with a message. If a monitor's size does not match the captured layout (for example a projector that was plugged in meanwhile), its overlay shows only a dark fill and a warning is printed. The check compares the window's monitor size with the captured one (in pixels on X11; in points on Wayland, in either orientation, within 2%). Two monitors with the same size (and, on Wayland, the same scale) that are swapped cannot be detected. Mirrored monitors get one overlay window, not two.

## Limits and not verified

- Not verified: X11 with two monitors (Xephyr cannot make two RandR CRTCs), mixed scale factors, KDE, wlroots, and the Windows runtime.
- Wayland monitor layout comes from xdg-output through `smithay-client-toolkit`. With a headless GNOME Shell (three virtual monitors of different sizes, scale 1) the order matched winit's. On a real GNOME session with 1.25 scaling and several monitors it is not verified.
- Windows: capture runs before the window sets its DPI awareness, so at display scales other than 100% the screenshot and the window rectangles may disagree. This is for the Windows pass.

## Daemon (tray and hotkey, Linux)

`snipfast --daemon` is a small resident process with no window. Pressing the hotkey, a left click on the tray icon, or the menu entry "New snip" starts `snipfast --capture --mode <default_mode>` as a separate process. Quit in the tray menu stops the daemon. Only one daemon runs at a time: a second `snipfast --daemon` prints "already running" and exits 0. On Linux, opening Snip from the app grid (or `snipfast` with no arguments) also starts the daemon if it is not running, so the tray icon and hotkey stay after you close the window (Quit in the tray stops it); autostart is only needed to have them from login. Run it with the absolute path of the binary, and keep the binary somewhere only you can write (for example `~/.local/bin`).

**One-time setup on GNOME Wayland** (tested on GNOME 50 only; KDE is not checked):

1. Put `assets/io.github.codewithbalaji.SnipFast.desktop` into `~/.local/share/applications/` (mode 0644) and replace the placeholder `Exec=/ABSOLUTE/PATH/TO/snipfast` with the absolute path of the binary, with no arguments. It must be replaced: the file does not work as shipped, and a bare `Exec=snipfast` would run whatever `snipfast` comes first on `PATH` with the permission from step 2. The portal looks the app up by this file name (the app id is `io.github.codewithbalaji.SnipFast`). Quoting in a `.desktop` file: write `%` as `%%`, and put the path in double quotes if it has spaces or any of `"` `` ` `` `$` `\`, with each of those four escaped by a `\` inside the quotes (a `\` has to be doubled once more in the file). The simplest way is a path without such characters.
2. Allow screenshots for SnipFast. When snip runs under this app id (from the app grid, or from an autostart entry named like the app id, see "Autostart"; not verified for autostart), the Screenshot portal asks for a per-app permission and cannot show its question, so the capture fails with "Screenshot permission denied by the desktop portal". Grant it once:
   ```
   gdbus call --session --dest org.freedesktop.impl.portal.PermissionStore --object-path /org/freedesktop/impl/portal/PermissionStore --method org.freedesktop.impl.portal.PermissionStore.SetPermission screenshot true screenshot io.github.codewithbalaji.SnipFast "['yes']"
   ```
   This lets anything running as `io.github.codewithbalaji.SnipFast` take screenshots without asking, and the grant stays after you remove snip or the `.desktop` file. Grant it only if you use the app grid or the daemon. To force a denial use the same command with `"['no']"`. To remove the entry completely (back to the default, ask):
   ```
   gdbus call --session --dest org.freedesktop.impl.portal.PermissionStore --object-path /org/freedesktop/impl/portal/PermissionStore --method org.freedesktop.impl.portal.PermissionStore.DeletePermission screenshot screenshot io.github.codewithbalaji.Snip
   ```
   snip never writes the permission store itself.
3. Start `snipfast --daemon`. The first time, GNOME shows a dialog for the shortcut "Take a screenshot" with the suggested key (Super+Shift+S). Accept it or pick another key; GNOME remembers the choice. The `hotkey` config value is only a suggestion on Wayland.
4. The tray icon needs an AppIndicator extension on GNOME (Ubuntu has it). Without it, stderr says "no tray host yet; the icon appears when one starts", the hotkey works, and the icon shows up if the extension starts later (for example right after login). The daemon only says "the tray could not start" when the tray service itself fails (for example no session bus).

On X11 there is no dialog: the daemon grabs the key itself (`hotkey`, default Super+Shift+S; Ctrl = Control, Alt = Mod1 and Super = Mod4 are assumed, as on a standard layout). If another program holds the key, stderr says so and only the tray remains.

Good to know:

- **Do not use a custom shortcut and the daemon on the same key**: both would fire and you would get two overlays. Pick one. `hotkey = ""` turns the daemon's hotkey off (tray only). An invalid config also turns the default hotkey back on, and an invalid `hotkey` value falls back to the default with a message.
- **Held key:** a trigger fires only after one second without another trigger, so holding the key (autorepeat) gives one snip. At most three snips started by the daemon may be alive at once (a snip lingers while it serves the clipboard); a fourth trigger prints a line on stderr and does nothing.
- **Tray snips have no activation token** (the tray library cannot get one), so on some desktops the overlay may need a click before it takes keys. The hotkey passes a token on GNOME, and the mouse always works.
- **After an `xdg-desktop-portal` restart the hotkey stops silently**, and a restarted daemon occasionally got no key events in testing (cause not known). If the hotkey does nothing, quit the daemon and start it again.
- **Starting from a terminal:** snips started by the daemon inherit its stderr. If you close that terminal they may crash when they print. Start the daemon from autostart or with `setsid snipfast --daemon`.
- **Stopping:** tray Quit, or `pkill -u "$USER" -f -- '(^|/)snipfast --daemon$'`. Snips that are already open keep running.
- **Updating the binary** while the daemon runs is fine: the next trigger starts the new file at the same path.

### Autostart

`~/.config/autostart/io.github.codewithbalaji.SnipFast.desktop` (mode 0644). Use exactly this file name, the same as the app id: GNOME starts autostart entries in a systemd scope named after the file, and the portal takes the app id from that scope, so a different name would not match the permission from step 2. Use the absolute path and the quoting rule above:

```
[Desktop Entry]
Type=Application
Name=SnipFast daemon
Exec=/home/you/.local/bin/snipfast --daemon
Terminal=false
```

The application `.desktop` file has `Exec=` with no arguments (it opens the main window); `--daemon` appears only in the autostart file. **Autostart is not verified**: logging out and in with this file, whether the app id then matches, whether a hotkey snip captures, and whether the tray icon is there (the tray waits for the AppIndicator watcher, see step 4).

## Keyboard shortcut without the daemon (Linux)

Alternatively bind `snipfast --capture` to a key with the desktop's own shortcut settings, and do not run the daemon on the same key. Use the absolute path of the binary.

GNOME: Settings, Keyboard, Keyboard Shortcuts, Custom Shortcuts, add one. Name `SnipFast`, command `/home/you/path/to/snipfast --capture`, then press the key combination (for example Super+Shift+S).

KDE Plasma: System Settings, Keyboard, Shortcuts, Add New, Command or Script. Command `/home/you/path/to/snipfast --capture`, then set the shortcut on the new entry.

If the overlay does not react to keys until you click it, that is the compositor's focus handling; the mouse always works.

## Config file

Optional. Never written by snip, only read. A bad file prints a warning on stderr and the editor shows "Config invalid, using safe defaults": `auto_copy` and `clipboard_history` are then both off, so nothing is copied or kept without you asking. Unknown keys are ignored.

- Linux: `$XDG_CONFIG_HOME/snipfast/config.toml`, else `~/.config/snipfast/config.toml`
- Windows: `%APPDATA%\snipfast\config.toml`

Renamed from "snip": on the first start, if the new folder does not exist and the old `snip/config.toml` does, the config is copied (never overwritten). State, lock and screen-choice token files start fresh in `snipfast/`; the old `~/.local/state/snip/` can be deleted, and the portal grants for the old app id `io.github.codewithbalaji.Snip` can be removed with the DeletePermission command above (with that id).

```toml
# Copy every snip to the clipboard as soon as you select it.
auto_copy = true
# false = ask clipboard managers / Windows clipboard history (Win+V) not to keep snips.
# Windows cloud clipboard sync is always excluded, whatever this says.
clipboard_history = true
# Linux: after the window closes, snip keeps serving the clipboard until another app copies something.
# 0 = no limit; N = give up after N minutes (the clipboard then becomes empty).
clipboard_linger_max_mins = 0
# Daemon only (Linux). The key that starts a snip: modifiers Ctrl, Alt, Shift, Super plus a-z, 0-9, F1-F12 or Print,
# joined with "+". A letter or digit needs a modifier. "" = no hotkey. On Wayland it is only a suggestion.
hotkey = "Super+Shift+S"
# Daemon only. The mode of snips the daemon starts: rect, window, free, full or video (Linux). window on Wayland needs clipboard_history = true.
default_mode = "rect"
```

## Exit codes

| Code | Meaning |
|---|---|
| 0 | done: the editor was reached and closed, a recording was saved, the main window was closed or started a snip, `--help` / `--version`, or `--daemon` quit from the tray or found another daemon already running |
| 1 | cancelled: Esc, close or Alt+F4 in the overlay, or Cancel before Start in the recording window, or the portal reported Cancelled (with `--return` the main window is started first) |
| 2 | usage error (bad arguments, message on stderr), `--mode window` on Wayland with `clipboard_history = false`, or `--daemon` on Windows (not available yet) |
| 3 | capture failed (no portal, permission denied, X11 error, Windows capture error), a Wayland window snip larger than 8192 px, the main window could not start the snip, or a recording failed or was too short |
| 4 | the window could not start (for example no GPU or GL). `--daemon`: the lock, the binary or the folder checks failed, there is neither hotkey nor tray, the hotkey stopped while there is no tray, or the hotkey and the tray both stopped |

On a capture failure (code 3) a small error window opens when stderr is not a terminal, for example when started from a shortcut. No window for a cancel. If New cannot start a new process (for example the binary was replaced or deleted while the window was open), an error window opens, from the main window with exit code 3 and from the editor with exit code 0.

## Third-party assets

The toolbar icons are a subset of [Fluent UI System Icons](https://github.com/microsoft/fluentui-system-icons) 1.1.347 (MIT, Copyright (c) 2020 Microsoft Corporation). The subset fonts are in `assets/fonts/` with the licence text (`LICENSE-fluentui-system-icons.txt`, also shown in the About dialog). `scripts/build-icon-font.sh` rebuilds them from the pinned upstream commit (needs fonttools 4.69.1; a normal build needs neither Python nor a network). The UI text uses egui's built-in Ubuntu font.

## Privacy notes

- **No network.** There are no network libraries in the dependency tree (checked with `cargo tree --all-features --target all -e normal,build` and a grep for common HTTP/TLS crates). Nothing is uploaded and nothing phones home.
- **GNOME's window picker.** See "Window snip": its clipboard copy, saved PNG, Recent entry and notification are GNOME's, not snip's.
- **Portal temp file.** On Wayland the screenshot portal writes the capture to a file (on GNOME in `~/Pictures/Screenshots`). snip reads it and deletes it at once, whether or not the read worked, and only if it is a regular file modified just now. If that folder is synced by a cloud client, the file can exist for a moment before it is deleted. The path and mode that KDE uses are not verified.
- **Clipboard history.** By default a copy goes into the clipboard like any other image, so clipboard managers and Windows clipboard history (Win+V) may keep it. Set `clipboard_history = false` to ask them not to. This is a request that cooperating tools honour. On Linux it sets the `x-kde-passwordManagerHint` marker; whether GNOME's XWayland bridge passes it on is not verified. On Windows it covers local history only. Windows cloud clipboard sync is always excluded.
- **Edits do not remove the original from clipboard history.** The first auto-copy puts the unedited snip on the clipboard, and a clipboard manager may keep it. Later automatic copies while you edit ask managers not to keep them; the final state (on close or New) and an explicit Copy follow your `clipboard_history` setting. For sensitive snips set `auto_copy = false` and/or `clipboard_history = false`. On Wayland, Window mode puts the snip on the clipboard through GNOME whatever `auto_copy` says; use `clipboard_history = false` to hide it.
- **OCR text is a copy like any other, and it is kept longer.** Copy all text and a line copy follow `clipboard_history` (Linux: the `x-kde-passwordManagerHint` marker; Windows: no history, no cloud sync). With the defaults, text read from a snip (for example a 2FA code or a password in the picture) goes into clipboard history and stays in the lingering `snipfast` process until another app copies something. For sensitive snips set `clipboard_history = false` and/or `clipboard_linger_max_mins`. After a text copy the automatic image copies stop replacing the clipboard (press Copy to put the image back), and closing without Save asks before discarding.
- **OCR runs a child process, with the image on a pipe.** The `tesseract` command is started with fixed arguments, an almost empty environment (`OMP_THREAD_LIMIT=1` only), working directory `/`, no shell and no temp files. Its stderr is discarded and snip never prints or logs the recognised text. tesseract itself has network code (libcurl) for image names that are URLs; snip always passes `stdin`, so it is never used.
- **Video recording.** The recorder is a child process with an almost empty environment (none on Wayland; `DISPLAY` plus `XAUTHORITY` or `HOME` on X11), working directory `/`, `no_new_privs`, no shell, and only two files: the PipeWire stream (or nothing on X11) on stdin and your output file on stdout. Its arguments are fixed words and numbers; your file name never reaches GStreamer. Through the stream snip hands it, the child sees only the screen you shared (it is not sandboxed). Its stderr is passed through (`-q`; snip never turns on debug output). The PipeWire node number and the crop numbers are visible to your own user in `/proc/<pid>/cmdline` while it runs. snip never prints or logs the file path, the token or the node number. GStreamer still loads plugins from your own `~/.local/share/gstreamer-1.0/plugins` and its registry cache: snip checks the program file, not the plugins, so this is same-user trust (not pinned). The recording is a real file with your screen in it: keep what you record fake while testing, and delete test recordings.
- **Annotations do not redact.** The highlighter is see-through and shapes are outlines; the pixels underneath are still in the saved and copied image. Crop the content out instead. After cropping sensitive content, wait for "Copied" or press Copy before pasting; for sensitive snips prefer Save. (A very large older copy that is still being written when a newer one starts could win; this is rare and not fixed.)
- **`+ New` keeps the previous process.** After `+ New` the editor window is gone but, if its image is still on the clipboard, that process keeps serving it until the new snip copies something (or `clipboard_linger_max_mins`). If you cancel the new snip with Esc it stays until you copy something else. `snipfast` does not track clipboard ownership on Windows yet (the automatic copies, about a second after an edit and at close or New, can overwrite something you copied elsewhere during editing); a proper check comes with the Windows pass.
- **Activation token.** To give the new window keyboard focus, `+ New` asks the desktop for a one-time activation token and passes it to the new process in `XDG_ACTIVATION_TOKEN` / `DESKTOP_STARTUP_ID`. It is used once, never printed or stored, and removed from every other child's environment.
- **A lingering process holds the image.** On Linux the clipboard content belongs to the process that set it. After you close the window, `snipfast` stays alive without a window and keeps serving the image until another app copies something (it then exits by itself). Until then the image stays in that process's memory. Normally one such process exists, because the next snip replaces the previous one (see `+ New` above for the exception). Set `clipboard_linger_max_mins` to make it give up after N minutes; the clipboard is then empty. If you copied something else before closing the window, snip exits at once and does not touch your clipboard.
- **Saving.** Files are written to a temporary name in the target folder and then renamed over the target, with mode 0644 for a new file (an existing file keeps its mode). If you type a name without extension, `.png` is added, and an existing file of that name is never overwritten.
- **Window list (X11, Windows).** Window rectangles are read once at capture time and used only to highlight and cut from the frozen screenshot. No titles, names or process ids are read, stored or printed. xcap (Windows) reads such data internally while it lists windows, but snip never asks for it.
- **Daemon.** It reads no image or clipboard data and opens no window. It starts only the saved, checked path of its own binary with fixed arguments (never a shell, and the hotkey text never reaches a command line). The activation token the portal sends goes only into the environment of the snip it starts, is dropped when a trigger does not fire, and is never printed or stored. The lock file `$XDG_RUNTIME_DIR/snipfast-daemon.lock` (else `~/.local/state/snipfast/daemon.lock`) is empty and 0600. There is no socket: any program of yours on the same session bus can press "New snip" or Quit through the tray or the portal. With `default_mode = "full"` and `auto_copy = true` such a trigger copies the whole screen to the clipboard without a click and, with the screenshot permission granted, no portal prompt (the editor window is visible). That is accepted.
- **No persistence.** snip keeps no history, no state files (except an empty daemon lock) and no logs. stderr only has status lines (selection size, warnings, errors); it never contains image data, clipboard content or tokens.

## Measured

Release build (`cargo build --release`, default profile settings, no extra size tuning), on the GNOME Wayland laptop this was developed on (1920x1080, one monitor).

- Binary size: 32 MB as built by cargo (with debug symbols, not stripped); 23 MB after `strip`.
- Cold start, from the start of `main` to the first overlay frame: 780-980 ms over 5 runs (median 845 ms). Most of it (about 560-600 ms in the earlier spike) is the silent portal screenshot. Measured with a temporary first-frame timer that is not part of the code.
- Not measured: Windows, KDE, X11, and starting from a keyboard shortcut instead of a terminal.
- Binary size with the Text tool: 20,025,648 B (19.1 MiB), 66 KB more than before the Text tool (no new dependency; tesseract is a separate program).
- Text recognition (tesseract 5.5.0, `eng`, one thread, release build, fixture images made of fake text, not real screenshots; words counted against a 12-word list, so misses are not counted): a 300x62 snip with 2 lines took 0.21 s (12 correct words); a 600x300 image with 20 lines (120 words, enlarged 2x first) 0.64 s (120 correct); a dense 1920x1080 image of 347 lines took 4.7 s (1329 correct words, misses not counted; 1370 words were read in all, the other 41 are not on the list and were not checked). Typical snips (a few lines up to a window) take well under a second; dense full screens take a few seconds, so crop first. Dark-theme images are inverted before the run: in a one-run synthetic check that cut a dense 1080p image from 6.6 s to 4.7 s with the same word count. Real screenshots are not measured; the time grows faster than the size for dense text (a 4K dense page took about 34 s in an earlier spike, which is why larger images are refused).
- Binary size with video recording: 16,044,856 B (15.3 MiB), 296,320 B more than before (15,748,536 B); no new crate (the ashpd `screencast` feature, the recorder code and its tests' dependencies are already in the tree). GStreamer is a separate program and is not linked.
- Video encoder CPU (child process, test patterns from `videotestsrc` as BGRA 1920x1080 at 30 fps, 10 s each, so source and colour conversion are much more expensive than the real PipeWire stream; % of one core, from the child's CPU time). The source and convert alone cost 37-72%; the encoder alone, `ultrafast` one thread: 17% (moving ball, 1080p), 5% (the same, cropped to 1280x720), 19% (smpte, noise strip), 19% (full noise). `veryfast` on two threads, the first choice before this measurement: 53%, 27%, 82%, 74%. The default is x264 `ultrafast`, one thread, quality 21: about a quarter of the encoder CPU of the `veryfast` two-thread setting (and 35-65% of `veryfast` on one thread), files about 2.1x larger on a flat picture (160 KB against 76 KB per 10 s for the ball), 1.3-1.4x on full noise and equal on smpte. Child memory 41-54 MB (`veryfast`: 48-69 MB). On a real screen (a 1280x720 area of GNOME, x264 `veryfast` on two threads): 74% of a core and 64 MB; the final setting is not measured on a real stream yet.
