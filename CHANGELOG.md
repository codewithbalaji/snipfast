# Changelog

All notable changes to SnipFast are listed here. The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and the project aims to follow [Semantic Versioning](https://semver.org/).

## [Unreleased]

## [0.1.1] - 2026-12-07

### Changed

- **SnipFast now writes its own screenshot permission, only when you click Allow or Remove** (the entry `screenshot` / `io.github.codewithbalaji.SnipFast` in the desktop permission store; never under Flatpak, never from the daemon, the command line or the config). It reads that entry when a snip was refused, when the card is open, and at start of the main window until you have chosen. A one-word choice file `~/.local/state/snipfast/onboarding` (`seen` or `never`) is kept. See `docs/privacy.md` and `docs/daemon.md`.
- The docs and website now say Rust 1.95 or newer to build from source (the old text said 1.85).
- **Recording window is now a small floating bar** instead of the large empty window. It sits next to the area (above, below or inside its edge), is undecorated, rounded and always on top, and sizes itself to its content. Before Start it shows Start, the area size, microphone and system-sound buttons and close; while recording it shows Stop, a blinking dot, the time and the sound state, and can shrink to a small pill (dot, time, Stop) that expands on a click. You can drag it. After Stop it shows the saved name or the error. A whole-screen recording starts as the small pill in the corner and says the bar is in the video.
- A dashed border marks the recorded area from outside (click-through, not in the video).
- The video window runs as an X11 client (XWayland on a Wayland session) so the bar can be placed and stay on top; without `DISPLAY` video says it needs XWayland.
- The save dialog opens when you press Start and its title says whether the microphone and system sound are on.

### Added

- **Screenshot permission card (GNOME Wayland):** the first time you start the main window on GNOME Wayland while the screenshot permission is not set (or turned off), and after a refused snip, SnipFast shows a card with Allow (or Allow and snip), Later and, after a refused snip, Don't ask again. More > Screenshot permission reopens it and has Remove. The card shows the exact entry and, under Manual commands, the `gdbus` commands, and says it stays after uninstall and covers anything running as the same app id. Allow and Remove are hidden when the window is not on the native Wayland backend. A refused snip that is not a missing permission (the GNOME picker failed, or the permission is already granted) shows a plain message instead. After Allow the snip is started again once, in a new process.
- **Sound in the bar:** microphone and system-sound buttons (off every time, locked while recording) wired into the recorder's AAC branches. Checked: the recorder is started with the matching `pulsesrc` branches and fails cleanly when no sound server is reachable. Not checked: real microphone or system-output audio on hardware.

### Known gaps

- Staying on top of other windows, the border and XWayland behaviour on GNOME are not checked by the developer yet (checked on X11 in Xephyr with Openbox).
- No "Open folder" button after saving.
- The permission card is not checked on a real GNOME Wayland session by the developer yet (cards rendered in Xephyr only; the permission store was never called in tests).
- A snip started after Allow has no activation token, like tray snips, so it may open behind other windows.


## [0.1.0] - 2026-12-06

First public release.

### Added

- **Snips:** rectangle, window, freeform and full-desktop capture, with an optional delay (0 to 30 s). The overlay covers every monitor. `snipfast --capture --mode rect|window|free|full|video`, plus a main window with New, a mode menu and a delay menu.
- **Annotation editor:** pen, highlighter, eraser (removes a whole stroke), shapes (rectangle, ellipse, line, arrow), crop, undo and redo, Copy and Save (PNG or JPG) of the annotated image. Clipboard options in the config file (`auto_copy`, `clipboard_history`, `clipboard_linger_max_mins`).
- **Text recognition (OCR, Linux):** the Text tool finds lines of text with the system `tesseract` (English), draws a box per line, copies one line on click or all lines at once. Optional: without tesseract the tool shows an install hint.
- **Tray and global hotkey (Linux):** `snipfast --daemon` runs a tray icon and a global shortcut through the desktop portal (GNOME) with a fallback description for X11; configurable key and default mode; autostart notes in the README.
- **Screen recording (Linux, in progress):** area or full-screen H.264 MP4 through the system GStreamer (`gst-launch-1.0`, x264) started as a hardened child process, with the cursor. Microphone and system-sound capture is built in the recorder but not yet exposed in the UI. Recording stops cleanly when the GNOME session closes.
- **Wayland and X11:** the screenshot, screen-cast and global-shortcut portals on Wayland (tested on GNOME), X11 capture and monitor layout through RandR (tested in Xephyr with Openbox).
- **Look:** main window, floating capture toolbar and icon editor toolbar; light and dark themes; icons from a Fluent UI System Icons subset (MIT, see `THIRD-PARTY-NOTICES.md`); own accent colour, logo and app icon.
- **Privacy:** no network code and no telemetry; no history, state files or logs except the screen-cast restore token and an empty daemon lock; `cargo deny` licence and source policy in `deny.toml`.
- **Project files:** MIT licence, contributing guide, security policy, code of conduct, issue and pull request templates, CI (format, clippy, tests, cargo-deny; Windows clippy and check) and a draft-release workflow.

### Known gaps

- Windows: coming soon.
- Video: X11 recording is checked only as pipeline text, and several monitors are not verified. KDE is not checked. No non-English OCR and no redaction tool.
- TODO: AppImage and Flatpak packages (Flatpak needs tesseract and the encoder bundled first).

### Development history

These milestones were development steps before the first release, moved here from the README.

- **Milestone 6:** screen recording to H.264 MP4 (`--capture --mode video`, Linux), later with microphone and system sound.
- **Milestone 5:** the editor Text tool (OCR with tesseract, Linux).
- **Milestone 4:** `--daemon` with tray icon and global hotkey (Linux).
- **Milestones 1 to 3:** the main window, rectangle, window, freeform and full-desktop snips, the overlay over all monitors, and the annotation editor with Copy and Save.

[Unreleased]: https://github.com/codewithbalaji/snipfast/compare/v0.1.1...HEAD
[0.1.1]: https://github.com/codewithbalaji/snipfast/compare/v0.1.0...v0.1.1
[0.1.0]: https://github.com/codewithbalaji/snipfast/releases/tag/v0.1.0
