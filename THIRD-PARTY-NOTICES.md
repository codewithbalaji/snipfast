# Third-party notices

SnipFast itself is MIT licensed (see `LICENSE`). It includes or uses the following third-party work.

## Bundled in the binary or the repository

### Fluent UI System Icons

- What: a subset of the icon font, in `assets/fonts/` (`fluent-regular.subset.ttf`, `fluent-filled.subset.ttf`, the glyph list in `fluent-icons.txt`). `scripts/build-icon-font.sh` rebuilds it from a pinned upstream commit.
- Version: 1.1.347. Source: <https://github.com/microsoft/fluentui-system-icons>
- Licence: MIT, Copyright (c) 2020 Microsoft Corporation. Full text: `assets/fonts/LICENSE-fluentui-system-icons.txt`.
- The icons are used under that licence.

### egui and eframe

- What: the GUI toolkit (egui, eframe, epaint, emath and related crates), compiled into the binary.
- Licence: MIT OR Apache-2.0. Source: <https://github.com/emilk/egui>
- egui's default fonts (`epaint_default_fonts`, licence expression `(MIT OR Apache-2.0) AND OFL-1.1 AND Ubuntu-font-1.0`) are embedded in the binary: Ubuntu-Light (Ubuntu Font Licence 1.0), Hack (MIT, with DejaVu and Bitstream Vera parts; Copyright 2018 Source Foundry Authors), NotoEmoji-Regular (SIL OFL 1.1) and a five-glyph subset of emoji-icon-font (MIT, Copyright (c) 2014 John Slegers). The licence texts are in that crate's `fonts/` folder.

## Rust dependencies

All other crates are compiled into the binary and come from crates.io. `cargo deny check licenses` (config in `deny.toml`) fails the build if a crate uses a licence outside this list: 0BSD, Apache-2.0, Apache-2.0 WITH LLVM-exception, BSD-2-Clause, BSD-3-Clause, BSL-1.0, ISC, MIT, OFL-1.1, Ubuntu-font-1.0, Unicode-3.0, Unlicense, Zlib.

Summary of the lockfile (429 crates for all targets, from `cargo deny list`, generated 2026-12-06 for `Cargo.lock` at version 0.1.0; each line is the licence choices a crate offers):

| Crates | Licence (SPDX) |
|-------:|----------------|
| 239 | Apache-2.0 OR MIT |
| 101 | MIT |
| 19 | Apache-2.0 OR MIT OR Zlib |
| 18 | Unicode-3.0 |
| 16 | Apache-2.0 |
| 5 | MIT OR Unlicense |
| 5 | Apache-2.0 OR Apache-2.0 WITH LLVM-exception OR MIT |
| 3 | BSD-3-Clause |
| 3 | Zlib |
| 2 | BSD-2-Clause |
| 2 | BSL-1.0 |
| 2 | Apache-2.0 OR BSD-3-Clause |
| 2 | Apache-2.0 OR BSD-3-Clause OR MIT |
| 2 | Apache-2.0 OR MIT OR Unicode-3.0 |
| 2 | Apache-2.0 OR BSD-2-Clause OR MIT |
| 1 each | 0BSD OR Apache-2.0 OR MIT; (MIT OR Apache-2.0) AND OFL-1.1 AND Ubuntu-font-1.0 (egui fonts, all apply); Unlicense; ISC; Apache-2.0 WITH LLVM-exception |
| 1 | Apache-2.0 OR LGPL-2.1-or-later OR MIT (`r-efi`: used under MIT or Apache-2.0) |
| 1 | Apache-2.0 OR GPL-2.0-only (`self_cell`: used under Apache-2.0) |
| 1 | snipfast itself (MIT) |

No crate in the tree is licensed only under a copyleft licence. Where a crate offers a copyleft option next to a permissive one, SnipFast uses the permissive one.

To regenerate (read-only, needs [cargo-deny](https://github.com/EmbarkStudios/cargo-deny)):

```
cargo deny list -l crate -f tsv     # one row per crate, one column per licence
cargo deny check licenses           # the policy check CI runs
```

## Programs used at runtime, not bundled

SnipFast does not link, bundle or redistribute these. If they are installed on your system, SnipFast starts them as separate processes, talks to them over D-Bus, or (Windows OCR) calls them as an in-process OS API.

| Program | Used for | Licence | How |
|---------|----------|---------|-----|
| Tesseract OCR (`tesseract`, with `eng` data) | Text tool (OCR), Linux | Apache-2.0 | System command, image on stdin, text on stdout |
| GStreamer (`gst-launch-1.0`, `gst-inspect-1.0` and the PipeWire, good, bad and ugly plugin sets) | Screen recording, Linux | LGPL-2.1-or-later (plugins vary) | System command, started as a child process |
| x264 (inside `gstreamer1.0-plugins-ugly`) | H.264 encoding | GPL-2.0-or-later | Runs inside the system GStreamer process; never linked into or shipped with SnipFast. Check the patent and licensing rules of your country before you distribute recordings made with it. |
| Windows.Graphics.Capture, Windows audio (WASAPI) and the Media Foundation H.264 and AAC encoders (part of Windows; the GPU vendor's encoder if present) | Screen recording, Windows | Microsoft Windows licence / driver licence | OS API, used in-process; not bundled |
| `setpriv` (util-linux) | Makes the recorder stop when SnipFast dies | GPL-2.0-or-later | System command |
| Windows.Media.Ocr (part of Windows) | Text tool, Windows | Microsoft Windows licence | OS API, in-process; not bundled |
| xdg-desktop-portal and your desktop's backend | Screenshot, screen-cast and shortcut portals on Wayland | LGPL-2.1-or-later and others | D-Bus calls |

The SnipFast release packages (`.deb`, tarball) contain only SnipFast and its Rust dependencies.
