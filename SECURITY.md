# Security policy

## Reporting a vulnerability

Please report security problems privately. Do not open a public issue.

Use GitHub private vulnerability reporting: open <https://github.com/codewithbalaji/snipfast/security/advisories/new> (the "Report a vulnerability" button on the repository's Security tab). Include the version (`snipfast --version`), your distribution, desktop and session type (Wayland or X11), and the steps to reproduce. Use fake content in any screenshot or recording you attach: reports are not the place for private data.

This is a personal project. I aim to answer within 7 days and to fix confirmed problems in the next release, with credit to you if you want it. Please allow time for a fix before you publish details.

## Supported versions

There is no release yet. Once there is, only the latest release receives security fixes.

| Version | Supported |
|---------|-----------|
| latest release (and `main`) | yes |
| anything older | no |

## What counts

In scope: anything that makes SnipFast read, keep or send data you did not ask it to; code or command execution through crafted files, environment or D-Bus input; unsafe handling of the clipboard, the recording file, the restore token or the helper programs it starts; a release artefact that does not match its checksum or provenance.

Out of scope: content that you chose to put on the clipboard or in a file (annotations do not redact; crop instead); other applications on your session that can already read your screen or your clipboard; vulnerabilities in tesseract, GStreamer, your desktop portal or the compositor (report those upstream).

## Privacy model in short

The README's "Privacy notes" section has the details. The rules that a change must not break:

- **No network.** There is no network code and no telemetry; the dependency tree has no HTTP or TLS crates. Nothing is uploaded and nothing phones home.
- **No persistence.** No history, no logs, no state files. The only files SnipFast creates by itself are an empty daemon lock and, on GNOME Wayland, the screen-cast restore token (`~/.local/state/snipfast/`, folder 0700, file 0600). It never prints image data, clipboard content, recognised text, file paths or tokens.
- **Clipboard.** Copies go to the clipboard like any other image. `clipboard_history = false` asks clipboard managers not to keep them, and `auto_copy = false` stops automatic copies. After the window closes, the process keeps serving the clipboard until another app copies something (or `clipboard_linger_max_mins`).
- **OCR.** Runs the system `tesseract` as a child process: fixed arguments, an almost empty environment, no shell, the image on stdin, no temp files. The recognised text is never logged.
- **Recording.** The system `gst-launch-1.0` runs as a child process under `setpriv --pdeathsig INT` with fixed arguments, an almost empty environment and `no_new_privs`. The file you chose is created exclusively and never reaches GStreamer as a string. A recording is a real file with your screen (and, if enabled, your voice and system sound) in it.
- **Helpers are looked up carefully.** A helper program is refused if it or its folder is writable by others, or owned by neither root nor you.
