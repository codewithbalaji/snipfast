# User guide

SnipFast takes screenshots, lets you mark them up, copies text out of them and records your screen. This page covers everyday use. Other pages: [daemon, hotkey and autostart](daemon.md), [text recognition](ocr.md), [recording](recording.md), [settings, configuration and exit codes](configuration.md), [privacy](privacy.md), [limits](limitations.md), [measurements](measurements.md).

## Command line

```
snipfast                           # main window with New
snipfast --capture                 # rectangle snip
snipfast --capture --mode free     # freeform
snipfast --capture --mode window   # pick a window (see "Window snip")
snipfast --capture --mode full     # whole desktop, opens the preview directly
snipfast --capture --delay 5       # capture 5 s later (0..30), e.g. to catch a menu
snipfast --capture --mode video    # Linux: record an area to an MP4 (see recording.md)
snipfast --daemon                  # Linux: tray icon and global hotkey (see daemon.md)
snipfast --settings                # main window with Settings open (no other arguments)
```

From a source build, use `./target/release/snipfast`.

## Main window

`snipfast` with no `--capture` opens the main window and follows the system light or dark theme (`snipfast --mode free --delay 5` preselects the dropdowns). Its toolbar has New, a photo/video toggle, a mode dropdown and a delay dropdown. The hint under it shows the shortcut: the daemon's hotkey, or Ctrl+N without one. The "..." menu has Settings (theme, clipboard, the hotkey start mode, the cursor in recordings; also Ctrl+,), and About. On GNOME Wayland, Settings also has a Screenshot permission row (Manage… opens the permission card). Settings is described in [configuration](configuration.md).

Press New (or Ctrl+N). The window closes and a new process takes the snip, so the window is not in the picture.

## The overlay

Drag to select, Esc to cancel. The floating toolbar has the photo/video toggle (switching restarts the capture in that mode), a mode menu (Rectangle, Window, Freeform, Full screen, which snips the whole desktop at once) and Close.

Esc in an overlay that was started from the main window or from the editor's `+ New` brings the main window back. SnipFast sets `--return` itself for this; `--return` without `--capture` is a usage error.

## Editor

Tools: Pen, Highlighter, Eraser (removes a whole stroke), Shapes (rectangle, ellipse, line, arrow; colour and size for the active tool), Crop, and Text (see [text recognition](ocr.md)).

| Action | Key |
|---|---|
| New snip with the same dropdowns | `+ New` or Ctrl+N |
| Crop | drag a new rectangle, then Apply or Enter; Cancel or Esc leaves it; a later crop can be larger again |
| Undo / Redo | Ctrl+Z, Ctrl+Y or Ctrl+Shift+Z |
| Save (PNG or JPG) | Ctrl+S |
| Copy | Ctrl+C |

Copy, Save and the automatic copy always use the annotated, cropped picture. With `auto_copy` on, the clipboard follows your edits: about a second after the last change, and again when you close the window or press `+ New`. If another program has taken the clipboard in the meantime, SnipFast does not overwrite it, and the window then asks before it closes. On Windows this is judged by the clipboard sequence number, so any change by another app counts; the status line then says the snip was not copied, and Copy puts it back.

Annotations do not redact. The highlighter is see-through and shapes are outlines, so the pixels underneath are still in the saved and copied image. Crop the content out instead.

## Window snip

- **X11:** pick Window (or start with `--mode window`), hover to highlight the front-most window, click to snip exactly the highlighted frame. This needs an EWMH window manager (Openbox, GNOME, KDE and the like). Without one, SnipFast prints a warning and Window finds nothing. The frame is the window plus the window manager's border and title bar (`_NET_FRAME_EXTENTS`), minus a GTK client-side shadow (`_GTK_FRAME_EXTENTS`). Menus and tooltips cannot be picked, a window half off-screen is cut at the screen edge, and a window covered by another one shows the covering pixels, because the cut comes from the frozen screenshot. Minimised and hidden windows, the desktop and docks are skipped. SnipFast reads only window geometry, map state, state, type and frame extents. It never reads titles, classes or process ids.
- **Wayland (GNOME):** apps cannot list windows, so SnipFast hands off to GNOME's own screenshot tool (the portal's interactive mode): pick Window there, click a window, confirm the "Share" dialog, and the image opens in the editor. Esc there cancels. What GNOME itself does on this path (Shell 50.1, read from its source, not something SnipFast does or can switch off): it copies the PNG to the clipboard with no hint for clipboard history, writes a PNG to `~/Pictures/Screenshots` (SnipFast deletes it; it stays if you deny Share, not verified), adds a "Recent" entry and shows a "Screenshot captured" notification. Because of the clipboard copy, Window is hidden on Wayland when `clipboard_history = false` (also the safe default after an invalid config), and `snipfast --mode window` then exits with code 2. The Window entries show this note as a tooltip. wlroots portals reportedly ignore the interactive request (not verified, wlroots is out of scope). KDE is not checked.
- **Windows:** pick Window (or start with `--mode window`), hover to highlight the front-most window, click to snip it. The rectangles come from `xcap` (visible, not minimised windows, front-most first) and the cut comes from the frozen desktop, so a window covered by another one shows the covering pixels, as on X11. Titles, app names and process ids are never read. Whether hidden (cloaked) windows are skipped is not verified.

## Multiple monitors

One overlay window per monitor; the toolbar is on the first one (winit's monitor 0, which may not be your primary). A rectangle or freeform selection stays on the monitor where the drag started. Window picks a whole window even if it spans monitors. Full is the whole desktop (all monitors); if the desktop is wider or taller than 8192 px (the GPU texture limit), Full uses monitor 0 and says so, and a selection larger than 8192 px is refused with a message.

If a monitor's size does not match the captured layout (for example a projector that was plugged in meanwhile), its overlay shows only a dark fill and a warning is printed. The check compares the window's monitor size with the captured one (in pixels on X11; in points on Wayland, in either orientation, within 2%). Two monitors with the same size (and, on Wayland, the same scale) that are swapped cannot be detected. Mirrored monitors get one overlay window, not two.

## Saving

Files are written to a temporary name in the target folder and then renamed over the target, with mode 0644 for a new file (an existing file keeps its mode). If you type a name without extension, `.png` is added, and an existing file of that name is never overwritten.

## Build from source

You need a Rust toolchain (edition 2024, Rust 1.95 or newer). No system `-dev` packages are needed to build: Wayland, xkbcommon and OpenGL are loaded at run time.

```
cargo build --release
```

Checks used during development: `cargo test`, `cargo clippy --all-targets -- -D warnings`, `cargo deny check`. On GNOME or KDE Wayland a working `xdg-desktop-portal` with a Screenshot backend (xdg-desktop-portal-gnome or xdg-desktop-portal-kde) is required at run time. On GNOME also read the one-time permission step in [daemon.md](daemon.md#one-time-setup-on-gnome-wayland).
