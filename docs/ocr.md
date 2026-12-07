# Text recognition (OCR)

In the editor, choose **Text**. SnipFast finds the lines of text in the picture (the part left after a crop, without your annotations) and draws a box around each one. **Copy all text** copies every line, one per line, in reading order. Click a box to copy just that line. The text is never drawn in the window or written to a log. Ctrl+C still copies the image; line copy is mouse-only. Crop first for a smaller, faster run: a new crop starts a new run.

## What you need

**Linux:** `tesseract` is optional: `sudo apt install tesseract-ocr` (this pulls in the English data). Without it, Text shows that install line and nothing else changes. SnipFast uses the system `tesseract` command with English only (`-l eng`), page mode 3. Other languages and custom `TESSDATA_PREFIX` installs are not supported: the environment is cleared on purpose.

**Windows:** nothing to install. The Text tool uses the OCR engine that is part of Windows (Windows.Media.Ocr), inside the SnipFast process. It reads in the first language in your Windows language list that has text recognition, one language per run; there is no language picker. If no language in your list has it, Text says "No text recognition language in Windows. Add one in Settings > Time & language > Language & region". If a file named like one of the Windows engine's own DLLs (for example `Windows.Media.dll`) is in the SnipFast folder, Text refuses to run and says which file to remove; snip, copy and save still work.

**Which tesseract (Linux):** `/usr/bin/tesseract`, then `/usr/local/bin/tesseract`, then the absolute entries of `PATH`. A candidate is refused if the file or its folder is world-writable, or if the file belongs to neither root nor you. So a `tesseract` in `~/.cargo/bin` or a pyenv shim does not shadow the system one when `/usr/bin` has it. It must list `eng` in `tesseract --list-langs`.

## Limits

- Images over 3840x2160 px are refused ("crop it first"). On Windows an image with a side over 10000 px is refused too (the engine's limit).
- Linux: a run is stopped after 60 s. At most one tesseract runs at a time, and it is killed when you crop again, close the window or press `+ New`.
- Windows: a started run is neither stopped nor timed out; when you crop again, close the window or press `+ New`, it finishes and its result is dropped. Runs go one at a time.
- Images up to 1 megapixel are enlarged 2x first (small text is read much better). Linux: words tesseract is less than 60% sure of are left out, so Copy all text can have gaps. Windows: the engine gives no confidence, so nothing is filtered that way.
- Linux: line boxes come from tesseract's layout analysis, so side-by-side columns are separate lines. Windows: a line's box is the union of its word boxes as the engine reports them. Column order, right-to-left text and Chinese, Japanese and Korean text are not verified.
- Linux: dark-theme images are inverted before the run. Windows: no inversion; the engine read a dark theme as it was in the check.

## Privacy

Copied text follows `clipboard_history` like any other copy, and it can stay on the clipboard longer than you expect. See [privacy](privacy.md#ocr). Timings are on the [measurements](measurements.md) page.
