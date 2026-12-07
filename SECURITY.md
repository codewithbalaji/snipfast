# Security policy

## Reporting a vulnerability

Please report security problems privately. Do not open a public issue.

Use GitHub private vulnerability reporting: open <https://github.com/codewithbalaji/snipfast/security/advisories/new> (the "Report a vulnerability" button on the repository's Security tab). Include the version (`snipfast --version`), your distribution or Windows version, desktop and session type (Wayland or X11), and the steps to reproduce. Use fake content in any screenshot or recording you attach: reports are not the place for private data.

This is a personal project. I aim to answer within 7 days and to fix confirmed problems in the next release, with credit to you if you want it. Please allow time for a fix before you publish details.

## Supported versions

There is no release yet. Once there is, only the latest release receives security fixes.

| Version | Supported |
|---------|-----------|
| latest release (and `main`) | yes |
| anything older | no |

## Verifying a download

Release files come with `SHA256SUMS` and a build-provenance attestation: `sha256sum -c SHA256SUMS` on Linux, `Get-FileHash -Algorithm SHA256 <file>` on Windows, or `gh attestation verify <file> --repo codewithbalaji/snipfast`. The Windows exe is not code-signed, so SmartScreen may warn; only download it from the project's GitHub Releases.

## What counts

In scope: anything that makes SnipFast read, keep or send data you did not ask it to; code or command execution through crafted files, environment, D-Bus input or window messages (Windows); unsafe handling of the clipboard, the recording file, the restore token or the helper programs it starts; the Windows recorder's own unsafe code; a release artefact that does not match its checksum or provenance.

Out of scope: content that you chose to put on the clipboard or in a file (annotations do not redact; crop instead); other applications on your session that can already read your screen or your clipboard; programs on your desktop at the same or higher integrity level (Windows), which can send window messages to SnipFast's tray; vulnerabilities in tesseract, the Windows OCR engine, GStreamer, your desktop portal or the compositor (report those upstream); vulnerabilities in Windows' screen capture, Media Foundation or GPU-driver encoders (report those to Microsoft or the vendor); programs of yours that change COM or codec registrations in your own registry.

## Privacy model in short

The README's "Privacy notes" section has the details. The rules that a change must not break:

- **No network.** There is no network code and no telemetry; the dependency tree has no HTTP or TLS crates. Nothing is uploaded and nothing phones home. On Windows the Text tool calls the OCR engine that is part of Windows inside the process; Microsoft does not document its network use (see privacy). Windows recording runs Media Foundation (and possibly the GPU driver's encoder) inside SnipFast, started without network support; what the encoder or driver does is not checked (docs/privacy.md).
- **No persistence.** No history, no logs, no state files. The only files SnipFast creates by itself are an empty daemon lock (Windows: `%LOCALAPPDATA%\snipfast\daemon.lock`) and, on GNOME Wayland, the screen-cast restore token (`~/.local/state/snipfast/`, folder 0700, file 0600). It never prints image data, clipboard content, recognised text or tokens. The only paths it shows are its own program path in a start error and the path you saved to in the status line or a save error.
- **Clipboard.** Copies go to the clipboard like any other image. `clipboard_history = false` asks clipboard managers not to keep them, and `auto_copy = false` stops automatic copies. On Windows, images and OCR text always carry the cloud-sync exclusion, and with `clipboard_history = false` (and for idle copies) also the Win+V and clipboard-manager markers; automatic copies only replace our own last copy (clipboard sequence number). Win+V honouring the markers was checked on Windows 11 for images (not for OCR text); cloud sync and third-party managers are not verified. After the window closes, the process keeps serving the clipboard until another app copies something (or `clipboard_linger_max_mins`).
- **OCR.** Linux: runs the system `tesseract` as a child process: fixed arguments, an almost empty environment, no shell, the image on stdin, no temp files. Windows: calls the OCR engine that is part of Windows inside the SnipFast process (pixels in memory, no other program, no file) and refuses to run if a file named like one of the engine's system DLLs is in the SnipFast folder. The recognised text is never logged.
- **Recording.** The system `gst-launch-1.0` runs as a child process under `setpriv --pdeathsig INT` with fixed arguments, an almost empty environment and `no_new_privs`. The file you chose is created exclusively and never reaches GStreamer as a string. A recording is a real file with your screen (and, if enabled, your voice and system sound) in it. Windows: recorded inside SnipFast with Windows' capture API and Media Foundation (loaded from System32 when a recording starts, started in its lite mode without network support); the file is created exclusively unless you confirmed an overwrite; capture DLL names next to the exe make recording refuse. If chosen, the default microphone and output are read through Windows audio (WASAPI), in-process; Windows shows its microphone indicator for the microphone (not verified), and nothing shows for system sound.
- **Helpers are looked up carefully.** A helper program is refused if it or its folder is writable by others, or owned by neither root nor you.
