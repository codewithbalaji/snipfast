# Changelog

All notable changes to SnipFast are listed here. The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and the project aims to follow [Semantic Versioning](https://semver.org/) once it has a first release.

## [Unreleased]

First public state of the project. Nothing is released yet.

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

- Windows only compiles (`cargo check`); it has not been run. The Windows tray and hotkey (`--daemon` exits with code 2), OCR and video are not available there yet.
- Video: X11 recording is checked only as pipeline text, and several monitors are not verified. KDE is not checked. No non-English OCR and no redaction tool.
- TODO: AppImage and Flatpak packages (Flatpak needs tesseract and the encoder bundled first).

### Development history

These milestones were development steps before the first release, moved here from the README.

- **Milestone 6:** screen recording to H.264 MP4 (`--capture --mode video`, Linux), later with microphone and system sound.
- **Milestone 5:** the editor Text tool (OCR with tesseract, Linux).
- **Milestone 4:** `--daemon` with tray icon and global hotkey (Linux).
- **Milestones 1 to 3:** the main window, rectangle, window, freeform and full-desktop snips, the overlay over all monitors, and the annotation editor with Copy and Save.
