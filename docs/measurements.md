# Measurements

Every number here was measured on one GNOME Wayland laptop (1920x1080, one monitor), except the Windows text recognition numbers in their own section. Nothing here is compared with other tools: none of them were measured on the same machine.

| What | Value | How it was measured |
|---|---|---|
| Release binary, with recording | 16,044,856 B (15.3 MiB) | `cargo build --release`, file size, before the audio work. Re-check for each release. |
| Release binary with the Settings card | 16,524,984 B (15.8 MiB), +311,168 B (+1.9%) over v0.1.1 (16,213,816 B, from the released tarball) | `cargo build --release` at the Settings branch, file size. Same profile (strip, fat LTO); the toolchain was not compared. |
| Main window memory | about 110 MB | GNOME Resources, main window open. Not a PSS measurement. |
| Cold start to first overlay frame | 780 to 980 ms over 5 runs (median 845 ms) | temporary first-frame timer (not part of the code); most of it is the silent portal screenshot. Measured on an earlier build. |

GStreamer and tesseract are separate programs and are not part of the binary size or the memory figure; the Windows OCR engine is part of Windows.

## Text recognition

tesseract 5.5.0, `eng`, one thread, release build, fixture images made of fake text, not real screenshots. Words were counted against a word list, so misses are not counted.

- 300x62 snip, 2 lines: 0.21 s (12 correct words).
- 600x300 image, 20 lines (120 words, enlarged 2x first): 0.64 s (120 correct).
- Dense 1920x1080 image, 347 lines: 4.7 s (1329 correct words; 1370 words were read in all, the other 41 are not on the list and were not checked).
- Typical snips (a few lines up to a window) take well under a second; dense full screens take a few seconds, so crop first.
- Dark-theme images are inverted before the run: in a one-run synthetic check that cut a dense 1080p image from 6.6 s to 4.7 s with the same word count.
- Real screenshots are not measured. The time grows faster than the size for dense text (a 4K dense page took about 34 s in an earlier spike, which is why larger images are refused).

### Windows

Windows.Media.Ocr on one Windows 11 laptop (build 26300), release test build, first language of the Windows language list, the same fake-text fixture tiled to each size, one run each (counts only, no word list). The engine is created before timing; the first run includes the first bitmap and buffer activation.

- 300x62 snip: 2 lines, 8 ms.
- 600x300 image (enlarged 2x first): 25 lines, 36 ms.
- Dense 1920x1080 image: 340 lines, 191 ms.
- Not measured: a 4K image, peak memory, real screenshots, other languages.

The release exe with text recognition is 8,441,856 B, +39,936 B over the same build before it (8,401,920 B).

## Video encoder cost

Child process, test patterns from `videotestsrc` as BGRA 1920x1080 at 30 fps, 10 s each, so source and colour conversion are much more expensive than the real PipeWire stream. Percent of one core, from the child's CPU time.

- Source and convert alone: 37 to 72%.
- Encoder alone, x264 `ultrafast`, one thread (the default): 17% (moving ball, 1080p), 5% (same, cropped to 1280x720), 19% (smpte, noise strip), 19% (full noise).
- `veryfast` on two threads, the first choice before this measurement: 53%, 27%, 82%, 74%.
- File size with `ultrafast`: about 2.1x larger on a flat picture (160 KB against 76 KB per 10 s for the ball), 1.3 to 1.4x on full noise, equal on smpte.
- Child memory: 41 to 54 MB (`veryfast`: 48 to 69 MB).
- On a real screen (a 1280x720 area of GNOME, x264 `veryfast` on two threads): 74% of a core and 64 MB. The final setting is not measured on a real stream yet.

Not measured: Windows (other than text recognition above), KDE, X11, and starting from a keyboard shortcut instead of a terminal.
