# snip

A personal clone of the Windows 11 Snipping Tool, as one Rust binary (eframe/egui). Target platforms: Linux (GNOME and KDE on Wayland, plus X11) and Windows 10/11.

Milestone 1 (this state): `snip --capture` takes a frozen screenshot, lets you select a rectangle, a freeform shape or the whole screen, copies it to the clipboard, and opens a small preview window with Copy and Save (PNG or JPG). Tested on GNOME Wayland, single monitor. X11 capture is written but only smoke-tested. Windows only compiles (`cargo check --target x86_64-pc-windows-msvc`); it has not been run. Not there yet: annotations, main window, tray, global hotkey, window snip, OCR, video.

## Build and run

```
cargo build --release
./target/release/snip --capture                 # rectangle snip
./target/release/snip --capture --mode free     # freeform
./target/release/snip --capture --mode full     # whole screen, opens the preview directly
./target/release/snip --capture --delay 5       # capture 5 s later (0..30), e.g. to catch a menu
```

`snip` with no arguments does the same as `snip --capture`. In the overlay: drag to select, Esc to cancel; the toolbar switches between Rect and Free, and Full snips the whole screen at once.

Needs a Rust toolchain (edition 2024) and no extra system packages to build. On GNOME or KDE Wayland a working `xdg-desktop-portal` with a Screenshot backend (xdg-desktop-portal-gnome or xdg-desktop-portal-kde) is required at run time.

Checks used during development: `cargo test`, `cargo clippy --all-targets -- -D warnings`, `cargo deny check`.

## Keyboard shortcut (Linux)

There is no global hotkey yet, so bind `snip --capture` to a key with the desktop's own shortcut settings. Use the absolute path of the binary.

GNOME: Settings, Keyboard, Keyboard Shortcuts, Custom Shortcuts, add one. Name `Snip`, command `/home/you/path/to/snip --capture`, then press the key combination (for example Super+Shift+S).

KDE Plasma: System Settings, Keyboard, Shortcuts, Add New, Command or Script. Command `/home/you/path/to/snip --capture`, then set the shortcut on the new entry.

If the overlay does not react to keys until you click it, that is the compositor's focus handling; the mouse always works.

## Config file

Optional. Never written by snip, only read. A bad file prints a warning on stderr and the editor shows "Config invalid, using safe defaults": `auto_copy` and `clipboard_history` are then both off, so nothing is copied or kept without you asking. Unknown keys are ignored.

- Linux: `$XDG_CONFIG_HOME/snip/config.toml`, else `~/.config/snip/config.toml`
- Windows: `%APPDATA%\snip\config.toml`

```toml
# Copy every snip to the clipboard as soon as you select it.
auto_copy = true
# false = ask clipboard managers / Windows clipboard history (Win+V) not to keep snips.
# Windows cloud clipboard sync is always excluded, whatever this says.
clipboard_history = true
# Linux: after the window closes, snip keeps serving the clipboard until another app copies something.
# 0 = no limit; N = give up after N minutes (the clipboard then becomes empty).
clipboard_linger_max_mins = 0
```

## Exit codes

| Code | Meaning |
|---|---|
| 0 | done: the preview was reached and closed, or `--help` / `--version` |
| 1 | cancelled: Esc, close or Alt+F4 in the overlay, or the portal reported Cancelled |
| 2 | usage error (bad arguments, message on stderr) |
| 3 | capture failed (no portal, permission denied, X11 error, Windows capture error) |
| 4 | the window could not start (for example no GPU or GL) |

On a capture failure (code 3) a small error window opens when stderr is not a terminal, for example when started from a shortcut. No window for a cancel.

## Privacy notes

- **No network.** There are no network libraries in the dependency tree (checked with `cargo tree --all-features --target all -e normal,build` and a grep for common HTTP/TLS crates). Nothing is uploaded and nothing phones home.
- **Portal temp file.** On Wayland the screenshot portal writes the capture to a file (on GNOME in `~/Pictures/Screenshots`). snip reads it and deletes it at once, whether or not the read worked, and only if it is a regular file modified just now. If that folder is synced by a cloud client, the file can exist for a moment before it is deleted. The path and mode that KDE uses are not verified.
- **Clipboard history.** By default a copy goes into the clipboard like any other image, so clipboard managers and Windows clipboard history (Win+V) may keep it. Set `clipboard_history = false` to ask them not to. This is a request that cooperating tools honour. On Linux it sets the `x-kde-passwordManagerHint` marker; whether GNOME's XWayland bridge passes it on is not verified. On Windows it covers local history only. Windows cloud clipboard sync is always excluded.
- **A lingering process holds the image.** On Linux the clipboard content belongs to the process that set it. After you close the window, `snip` stays alive without a window and keeps serving the image until another app copies something (it then exits by itself). Until then the image stays in that process's memory. At most one such process exists, because the next snip replaces the previous one. Set `clipboard_linger_max_mins` to make it give up after N minutes; the clipboard is then empty. If you copied something else before closing the window, snip exits at once and does not touch your clipboard.
- **Saving.** Files are written to a temporary name in the target folder and then renamed over the target, with mode 0644 for a new file (an existing file keeps its mode). If you type a name without extension, `.png` is added, and an existing file of that name is never overwritten.
- **No persistence.** snip keeps no history, no state files and no logs. stderr only has status lines (selection size, warnings, errors); it never contains image data, clipboard content or tokens.

## Measured

Release build (`cargo build --release`, default profile settings, no extra size tuning), on the GNOME Wayland laptop this was developed on (1920x1080, one monitor).

- Binary size: 32 MB as built by cargo (with debug symbols, not stripped); 23 MB after `strip`.
- Cold start, from the start of `main` to the first overlay frame: 780-980 ms over 5 runs (median 845 ms). Most of it (about 560-600 ms in the earlier spike) is the silent portal screenshot. Measured with a temporary first-frame timer that is not part of the code.
- Not measured: Windows, KDE, X11, and starting from a keyboard shortcut instead of a terminal.
