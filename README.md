<p align="center">
  <img src="assets/brand/snipfast-logo.svg" alt="SnipFast logo" width="320">
</p>

<p align="center"><strong>Snip it, mark it, copy the text, record it. Nothing leaves your computer.</strong><br>A small screenshot and screen recording tool for Linux (Wayland and X11) and Windows.</p>

<p align="center">
  <a href="https://github.com/codewithbalaji/snipfast/releases"><strong>Download</strong></a> ·
  <a href="https://snipfast.bkads.in/">Website</a> ·
  <a href="#install">Getting started</a> ·
  <a href="docs/guide.md">User guide</a> ·
  <a href="CONTRIBUTING.md">Contribute</a>
</p>

<p align="center">
  <a href="Cargo.toml"><img src="https://img.shields.io/badge/Built_with-Rust-e8590c" alt="Built with Rust"></a>
  <a href="docs/limitations.md"><img src="https://img.shields.io/badge/Linux_%C2%B7_Windows-24292f" alt="Linux and Windows"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/License-MIT-e8590c" alt="MIT license"></a>
</p>

SnipFast is an open source snipping tool and screenshot tool for Linux (Wayland and X11) and Windows 10 and 11. Capture an area, a window, a freeform shape or the whole screen, annotate it, copy the text out of it with OCR, or record your screen as an MP4. It is one small Rust app (egui) that works offline. Press the hotkey, drag, paste. [See the measurements](docs/measurements.md).

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/screenshot-dark.png">
  <img src="docs/screenshot-light.png" alt="The SnipFast editor with a screenshot, the annotation toolbar and the Text tool">
</picture>

[Features](#what-you-can-do) · [Install](#install) · [Quick start](#quick-start) · [Privacy](#privacy) · [Known limits](#known-limits) · [Docs](#guides-and-help)

## What you can do

| Feature | What you can do |
|---|---|
| **Capture** | Snip a rectangle, a window, a freeform shape or the whole desktop, with an optional delay of 0 to 30 s to catch a menu. The overlay covers every monitor. |
| **Annotate** | Pen, highlighter, eraser, shapes (rectangle, ellipse, line, arrow), crop, undo and redo. Copy or save (PNG or JPG) the annotated picture. |
| **Copy text (OCR)** | The Text tool finds the lines of text in a snip. Copy all of it, or click a line to copy just that one. On Linux it uses the system `tesseract` (English only); on Windows the OCR engine that is part of Windows, in your Windows language list. |
| **Record your screen** | Record an area or a screen to an H.264 MP4 with the mouse cursor, from a small floating bar. Microphone and system sound can be switched on in the bar (off by default; on Windows checked by hand on Windows 11, build 26300). |
| **Tray and hotkey** | `snipfast --daemon` keeps a tray icon and a global hotkey (Super+Shift+S by default, Ctrl+Shift+Print on Windows) running. |
| **Linux and Windows** | Linux: the desktop portals on Wayland (tested on GNOME) and RandR on X11. Windows: Windows 10 (version 1703 or later) and 11, x64; one portable `snipfast.exe`, nothing to install. |
| **Light and dark** | Follows the system theme. |
| **Private by design** | No network code, no telemetry, no history, no logs. See [Privacy](#privacy). |

## Install

| Way | How |
|---|---|
| **Debian and Ubuntu** | Download the `.deb` from [GitHub Releases](https://github.com/codewithbalaji/snipfast/releases) and run `sudo apt install ./snipfast_<version>_amd64.deb`. It installs a ready `.desktop` file and icon. |
| **Windows 10 and 11 (x64)** | Needs Windows 10 version 1703 or later, or Windows 11. Download the `.zip` only from [GitHub Releases](https://github.com/codewithbalaji/snipfast/releases) and unzip it into its own folder that only you can write, then run `snipfast.exe`. Check the download first: `Get-FileHash -Algorithm SHA256 <zip>` against `SHA256SUMS`, or `gh attestation verify <zip> --repo codewithbalaji/snipfast`. The exe is not code-signed, so Windows SmartScreen may warn. |
| **Other Linux** | Download the `.tar.gz` from [GitHub Releases](https://github.com/codewithbalaji/snipfast/releases), unpack it and run `snipfast`. Keep the binary somewhere only you can write, for example `~/.local/bin`. |
| **From source** | Install Rust 1.95 or newer, then run `cargo build --release`. The binary is `target/release/snipfast`. No system `-dev` packages are needed to build. |

Packages SnipFast uses at run time. Both are optional, and a missing one only turns off its feature:

| For | Packages |
|---|---|
| Copy text (OCR), Linux | `sudo apt install tesseract-ocr` (Windows needs nothing) |
| Screen recording, Linux | `sudo apt install gstreamer1.0-tools gstreamer1.0-pipewire gstreamer1.0-plugins-good gstreamer1.0-plugins-bad gstreamer1.0-plugins-ugly` (and `setpriv` from util-linux, which Ubuntu has). Windows needs nothing. |

On Wayland you need a working `xdg-desktop-portal` with a Screenshot backend (xdg-desktop-portal-gnome or xdg-desktop-portal-kde). Tested on GNOME 50 and on X11 only; KDE is not checked.

**GNOME, one-time step:** the first time, SnipFast asks for screenshot permission; click Allow. Details and the manual command: [Tray, hotkey and autostart](docs/daemon.md#one-time-setup-on-gnome-wayland).

## Quick start

1. Start **SnipFast** from the app grid (Linux), from `snipfast.exe` or a pinned shortcut (Windows), or run `snipfast`. The main window has New, a photo/video toggle, a mode dropdown and a delay dropdown.
2. Press **New** (or Ctrl+N). Drag over what you want. Esc cancels. The snip is copied to the clipboard right away, and the editor opens.
3. Mark it up, press **Text** to copy the words out of it, then Copy (Ctrl+C) or Save (Ctrl+S).

For the hotkey and the tray icon, run `snipfast --daemon`. Super+Shift+S (Ctrl+Shift+Print on Windows) then starts a snip; the tray menu has New snip, Snip, Delayed snip, Record screen, Open SnipFast, Settings and Quit. Opening SnipFast from the app grid, or on Windows from the exe or a shortcut, starts the daemon too. Setup, autostart and a shortcut without the daemon are in [docs/daemon.md](docs/daemon.md).

To record, choose **Video** instead of the photo mode and drag an area (or pick Screen). A small floating bar appears next to it: turn the microphone or system sound on if you want them, press Start, choose where to save the `.mp4`. While recording the bar can shrink to a small pill. See [Recording](docs/recording.md).

Command line:

```
snipfast --capture                 # rectangle snip
snipfast --capture --mode window   # window, free, full or video
snipfast --capture --delay 5       # capture 5 s later
```

## Privacy

- **No network.** There is no network code in SnipFast and no HTTP or TLS library in its dependency tree. Nothing is uploaded and nothing phones home. On Windows the Text tool runs the OCR engine that is part of Windows inside the process; Microsoft does not document its network use (see [docs/privacy.md](docs/privacy.md#ocr)). CI runs `cargo deny check` for licences, advisories and sources. See [the details and the limits of this claim](docs/privacy.md#no-network).
- **No history, no logs.** SnipFast keeps no history and writes no logs. Its only files are an empty daemon lock and, on GNOME Wayland, the screen-cast restore token.
- **The clipboard is yours to manage.** Copies go on the clipboard like any other image, so a clipboard manager may keep them. Set `clipboard_history = false` to ask managers not to (on Windows this keeps snips out of Win+V history, checked on Windows 11, and also asks managers that honour the markers; the cloud sync exclusion is always set, but cloud sync itself was not verified), or `auto_copy = false` to stop automatic copies.
- **Annotations do not redact.** Pixels under a highlight or shape are still in the file. Crop sensitive content out.
- **Helper programs are checked.** On Linux, OCR and recording run the system `tesseract` and `gst-launch-1.0` as child processes with fixed arguments and an almost empty environment. On Windows, OCR is the OS engine, called inside the process; it refuses to run if a file named like one of the engine's system DLLs sits next to the exe.

Full details: [docs/privacy.md](docs/privacy.md).

## Measured

On one GNOME Wayland laptop (1920x1080, one monitor):

- Release binary: about 16 MB (16,044,856 B, file size, with recording, before the audio work).
- Main window: about 110 MB of memory (read in GNOME Resources).
- Time from start to the first overlay frame: median 845 ms over 5 runs, most of it the portal screenshot.

How each number was measured, and OCR and encoder timings, are in [docs/measurements.md](docs/measurements.md). SnipFast has not been compared with other tools.

## Known limits

- **Windows (Windows 10 version 1703 or later, or Windows 11, x64):** rectangle, window, freeform and full-screen snips, the editor, text recognition, copy and save. The tray and hotkey work (see [daemon](docs/daemon.md#windows)). Video recording works, with microphone and system sound (checked by hand on Windows 11, build 26300) (see [Recording](docs/recording.md#windows)). Checked with the release exe on Windows 11 (build 26300) at 125% scaling with one monitor: no console window, Win+V history following `clipboard_history`, automatic copies not overwriting another app's clipboard, Save, the About link, text recognition (with its System32-only DLL lookup). Not verified: Windows 10 (only Windows 11 was tested), 100% and 150% scaling (text recognition box alignment included), several monitors, cloud clipboard sync, third-party clipboard managers. See [limitations](docs/limitations.md).
- **The recording bar is new.** Its behaviour on GNOME (staying above other windows, XWayland) and recording sound from a real microphone or system output were not checked by the developer yet; it was checked on X11 in Xephyr with Openbox. In a full-screen recording the bar is in the video. If SnipFast crashes or is killed while recording, the MP4 stays playable (possibly fragmented) up to about the last second.
- **One default microphone.** There is no device picker.
- **OCR is English only on Linux.** On Windows it follows your Windows language list.
- **Window snip on Wayland** hands off to GNOME's own screenshot tool.
- **Not verified:** KDE, wlroots, several monitors with mixed scaling, and autostart after a re-login.

See [docs/limitations.md](docs/limitations.md).

## Guides and help

| You want to | Read |
|---|---|
| Use the overlay, editor, window snip and several monitors | [User guide](docs/guide.md) |
| Set up the hotkey, tray and autostart | [Tray, hotkey and autostart](docs/daemon.md) |
| Copy text from a snip | [Text recognition](docs/ocr.md) |
| Record your screen | [Recording](docs/recording.md) |
| Settings, configuration and exit codes | [Configuration and exit codes](docs/configuration.md) |
| Understand what stays on your computer | [Privacy](docs/privacy.md) |
| See the numbers | [Measurements](docs/measurements.md) |
| Report a bug or propose a feature | [Contributing](CONTRIBUTING.md), then the issue forms on GitHub |
| Report a security problem | [SECURITY.md](SECURITY.md) |

## Contributing

Read [CONTRIBUTING.md](CONTRIBUTING.md) first. SnipFast stays offline and small on purpose: no network code, no telemetry, no uploads. Changes are listed in [CHANGELOG.md](CHANGELOG.md).

## Acknowledgements

The toolbar icons are a subset of [Fluent UI System Icons](https://github.com/microsoft/fluentui-system-icons) (MIT). The logo wordmark is derived from [Inter](https://rsms.me/inter/) (SIL Open Font License 1.1). The UI is built with [egui](https://www.egui.rs). On Linux, text recognition uses [tesseract](https://github.com/tesseract-ocr/tesseract) and recording uses [GStreamer](https://gstreamer.freedesktop.org/), both as separate programs on your system; on Windows, text recognition uses the OCR engine that is part of Windows. See [THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md).

Licensed under the [MIT License](LICENSE).
