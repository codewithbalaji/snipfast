# Text recognition (OCR, Linux)

In the editor, choose **Text**. SnipFast finds the lines of text in the picture (the part left after a crop, without your annotations) and draws a box around each one. **Copy all text** copies every line, one per line, in reading order. Click a box to copy just that line. The text is never drawn in the window or written to a log. Ctrl+C still copies the image; line copy is mouse-only. Crop first for a smaller, faster run: a new crop starts a new run.

## What you need

`tesseract` is optional: `sudo apt install tesseract-ocr` (this pulls in the English data). Without it, Text shows that install line and nothing else changes. SnipFast uses the system `tesseract` command with English only (`-l eng`), page mode 3. Other languages and custom `TESSDATA_PREFIX` installs are not supported: the environment is cleared on purpose.

**Which tesseract:** `/usr/bin/tesseract`, then `/usr/local/bin/tesseract`, then the absolute entries of `PATH`. A candidate is refused if the file or its folder is world-writable, or if the file belongs to neither root nor you. So a `tesseract` in `~/.cargo/bin` or a pyenv shim does not shadow the system one when `/usr/bin` has it. It must list `eng` in `tesseract --list-langs`.

## Limits

- Images over 3840x2160 px are refused ("crop it first").
- A run is stopped after 60 s. At most one tesseract runs at a time, and it is killed when you crop again, close the window or press `+ New`.
- Images up to 1 megapixel are enlarged 2x first (small text is read much better). Words tesseract is less than 60% sure of are left out, so Copy all text can have gaps.
- Line boxes come from tesseract's layout analysis, so side-by-side columns are separate lines.
- Windows: coming soon. The Text tool is disabled and its tooltip says "Text recognition is coming soon on Windows".

## Privacy

Copied text follows `clipboard_history` like any other copy, and it can stay on the clipboard longer than you expect. See [privacy](privacy.md#ocr). Timings are on the [measurements](measurements.md) page.
