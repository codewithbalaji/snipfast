# Changelog

All notable changes to SnipFast are listed here. The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and the project aims to follow [Semantic Versioning](https://semver.org/).

## [Unreleased]

## [0.2.0] - 2026-12-07

### Added

- **Windows (x64; Windows 10 version 1703 or later, or Windows 11), early support:** rectangle, window, freeform and full-screen snips, the editor, copy and save, in a zip (unsigned; `SHA256SUMS` and build provenance like the Linux files). The release exe has no console window; `--help`, `--version` and usage errors use the parent console. The process asks for per-monitor DPI awareness (which is why Windows 10 needs version 1703 or later) and looks up DLLs by name in System32 only, never next to the exe (not verified on a real machine yet). Checked with the release exe on Windows 11 (build 26300) at 125% with one monitor; Windows 10, other scales and several monitors are not verified (docs/limitations.md).
- **Windows: text recognition (the Text tool)** with the OCR engine that is part of Windows (Windows.Media.Ocr), inside the SnipFast process; no new dependency. It reads in the first language in your Windows language list that has text recognition. Checked with the release exe on Windows 11 (build 26300) at 125%; not verified: Windows 10, other scales and several monitors (docs/limitations.md).
- **Windows tray and hotkey:** `snipfast --daemon` now works on Windows: a tray icon with the same menu as on Linux and a global hotkey, Ctrl+Shift+Print by default (plain Print Screen and Win+Shift+S stay with Windows). Opening SnipFast starts it, only one runs per user, and autostart is a Startup shortcut (docs/daemon.md). Checked with the release exe on Windows 11; not verified: Explorer restart, autostart, other scales (docs/daemon.md).
- **Windows screen recording:** Video mode records an area or a screen to an H.264 MP4 at up to 30 fps, inside SnipFast, with Windows' own screen capture and Media Foundation (it may use the graphics card's encoder); the bar, save dialog, naming rules and exit codes are the same as on Linux, and the tray's Record screen is enabled. Sound: see the next entry. Windows draws its own border around the recorded monitor (SnipFast cannot turn it off). Areas above 4096 x 2304 px (or the same number of pixels) and below 64 x 64 px are refused. Needs Windows 10 version 2004 or later to hide the mouse cursor. Media Foundation is loaded only when a recording starts, so SnipFast still starts on Windows N without the Media Feature Pack (not verified on N). Tried by a tester and by hand on Windows 11 (build 26300, one monitor at 125%, Intel integrated GPU with its hardware encoder): area and whole-screen recordings, cursor on and off, crash loss 0.06 to 0.33 s in seven forced kills, about 12% of one core for a 640 x 360 area and 32% for 1080p. Not verified: HDR, hybrid GPUs, several monitors, mixed scaling, 100% and 150%, Windows 10, Windows N, 4K (docs/recording.md).
- **Windows recording sound:** the bar's microphone and system-sound buttons now work on Windows (off every time, locked while recording; the save dialog title says what is on). Sound is read inside SnipFast from the default microphone and/or the default output (Windows audio, WASAPI) as they are at Start, mixed into one AAC track (128 kb/s, 48 kHz stereo) in the same MP4. Start refuses before a file is made, with a message, if microphone access is off, there is no microphone or output, or another app has the device exclusively. A device that is disconnected mid-recording goes silent and the Done line says so. With sound on, a recording that is paused for more than 10 s (for example sleep; sleep not verified) ends and keeps what it had. System sound records everything Windows plays, including other people on a call. Also: cancelling while the bar says Starting never keeps a file any more, and frames are now timed with the same clock the sound uses. Recording with the microphone and with system sound was checked by hand on Windows 11 (build 26300); not verified: CPU use with sound, an unplugged headset, Bluetooth, a 44.1 kHz output, Windows N (docs/recording.md).

### Fixed

- About > Shortcuts showed the default hotkey when the configured one used Print.
- Windows: copied OCR text with `clipboard_history = false` now also carries the clipboard-manager marker, and a copy fails if a marker format cannot be registered.
- Windows: image copies now carry the cloud-sync exclusion and, with `clipboard_history = false` (and for the idle copies while you edit), the Win+V and clipboard-manager markers. Before, the image path set none of them. Checked on Windows 11 at 125%: Win+V lists the first and final copy but not the idle copies, and with `clipboard_history = false` none of them. Cloud sync itself and third-party clipboard managers: not verified on a real machine yet.
- Windows: automatic copies no longer overwrite something you copied in another app while editing; SnipFast follows the clipboard sequence number, skips the copy and says so in the status line (checked on Windows 11 at 125%, including the discard prompt).
- Windows: a script that starts `snipfast --capture` with stderr redirected no longer waits on an error window (checked on Windows 11: exit code 2, no window).

### Changed

- CI runs the tests on Windows too.
- The hotkey accepts `Win` as another name for `Super`; Windows shows `Win`.

## [0.1.3] - 2026-12-07

### Added

- **Richer tray menu** (Linux): New snip, Snip > Rectangle / Freeform, Delayed snip > 3 / 5 / 10 seconds, Record screen, Open SnipFast, Settings… and Quit. A left click still starts New snip. The menu only starts SnipFast with fixed arguments; it never reads or writes the config. Window and Full screen are left out on purpose (docs/privacy.md). Submenus and click behaviour on GNOME are not checked yet.
- `snipfast --settings` opens the main window with the Settings card open (no other arguments).
- The tray passes the tray host's activation token (if any) to the snip or window that click starts. GNOME sending one: not verified.
- The daemon allows at most three main or Settings windows at once, separate from the three-snip limit.

### Fixed

- The shortcut tooltip in the main window appeared anywhere in the empty area, covering the toolbar. It now shows only over the hint text, under it.

## [0.1.2] - 2026-12-07

### Added

- **Settings card** (More > Settings, or Ctrl+,): theme (System, Light, Dark), copy each snip to the clipboard, the mode the hotkey and tray start, clipboard history, how long the clipboard is served, and on GNOME Wayland a Manage row that opens the permission card. Each control applies when you change it and writes only its own key.
- **Show the mouse cursor** (Settings > Video, `record_cursor`, default on). With it off, the recorder leaves the cursor out (X11: `show-pointer=false`; Wayland: the portal's hidden cursor mode). If a Wayland desktop cannot hide the cursor, the recording is refused before the picker opens, with a fixed message.
- New config keys `theme` and `record_cursor`. Older builds ignore them.

### Changed

- **The "..." menu no longer has a separate Screenshot permission entry.** The permission card is opened from Settings > Screenshot permission > Manage… (GNOME Wayland only); the text in the card, in the refusal message and in the docs says so. The first-run card and the card after a refused snip are unchanged.
- The Settings card has more room at the sides and between sections, no footer, and fits the default window without scrolling.
- **SnipFast now writes `config.toml`, only from the Settings card.** It changes only the key you changed, keeps your comments, refuses links, other users' files, files over 64 KiB, invalid files and odd layouts, and writes a new file as 0600 in a 0700 folder. See `docs/configuration.md`.
- The config file is read with a 64 KiB limit and only as a plain file (a link to a config in a dotfiles folder is still followed for reading, never for writing). Parse errors on stderr show the message and line number, not the line. A new config folder is 0700.
- The daemon turns `default_mode = "window"` into Rectangle when Window is not allowed (clipboard history off on Wayland), instead of starting a snip that is then refused.
- Checked by hand on GNOME Wayland, including the hidden cursor. Not checked yet: Windows (CI compiles it only), keyboard use with a screen reader, Ctrl+, on non-US layouts.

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

[Unreleased]: https://github.com/codewithbalaji/snipfast/compare/v0.2.0...HEAD
[0.2.0]: https://github.com/codewithbalaji/snipfast/compare/v0.1.3...v0.2.0
[0.1.3]: https://github.com/codewithbalaji/snipfast/compare/v0.1.2...v0.1.3
[0.1.2]: https://github.com/codewithbalaji/snipfast/compare/v0.1.1...v0.1.2
[0.1.1]: https://github.com/codewithbalaji/snipfast/compare/v0.1.0...v0.1.1
[0.1.0]: https://github.com/codewithbalaji/snipfast/releases/tag/v0.1.0
