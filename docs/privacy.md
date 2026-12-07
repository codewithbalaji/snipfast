# Privacy model

SnipFast is built to keep your screenshots on your computer. This page lists what it does and what it cannot control.

## No network

There is no network code in SnipFast and no HTTP or TLS crate in its dependency tree (checked with `cargo tree --all-features --target all -e normal,build` and a search for common HTTP/TLS crates). Nothing is uploaded and nothing phones home. The only `tokio` crate in the tree is a build of its core with no networking, pulled in through a web-only dependency of winit. CI runs `cargo deny check` (licences, advisories, sources); that check does not itself ban network crates, so this claim rests on the dependency review above and on code review.

The Source code and author links in About open your web browser (`xdg-open` on Linux, `explorer.exe` on Windows, started only when you click, with a fixed address and nothing else). SnipFast itself makes no network connections. If no browser can be started, the address is copied to the clipboard.

## No persistence

SnipFast keeps no history, no logs and no state files, except an empty daemon lock and, on GNOME Wayland, the screen-cast restore token and the one-word permission-card choice (`onboarding`: `seen` or `never`, in `~/.local/state/snipfast`). The Settings card can change `config.toml` (see [Settings and configuration](configuration.md)); nothing else writes it. stderr only has status lines (selection size, warnings, errors); it never contains image data, clipboard content, recognised text, file paths or tokens.

## Clipboard

- **Clipboard history.** By default a copy goes into the clipboard like any other image, so clipboard managers and Windows clipboard history (Win+V) may keep it. Set `clipboard_history = false` to ask them not to. This is a request that cooperating tools honour. On Linux it sets the `x-kde-passwordManagerHint` marker; whether GNOME's XWayland bridge passes it on is not verified. On Windows an image always carries the cloud-sync exclusion (`CanUploadToCloudClipboard`). With `clipboard_history = false`, and for the idle copies while you edit, it also carries the Win+V marker (`CanIncludeInClipboardHistory`) and `ExcludeClipboardContentFromMonitorProcessing`, so Win+V and managers that honour those markers are asked not to keep it. Checked on Windows 11 (release exe, 125%): the clipboard holds the markers as 4 zero bytes, Win+V lists the first and the final copy but not the idle copies, and with `clipboard_history = false` it lists none of them. Not verified: cloud clipboard sync (needs a second device) and third-party managers such as Ditto. The markers are private clipboard formats written before the image; programs that read formats by position are not verified.
- **Edits do not remove the original from clipboard history.** The first auto-copy puts the unedited snip on the clipboard, and a clipboard manager may keep it. Later automatic copies while you edit ask managers not to keep them; the final state (on close or New) and an explicit Copy follow your `clipboard_history` setting. For sensitive snips set `auto_copy = false` and/or `clipboard_history = false`. On Wayland, Window mode puts the snip on the clipboard through GNOME whatever `auto_copy` says; use `clipboard_history = false` to hide it.
- **A lingering process holds the image.** On Linux the clipboard content belongs to the process that set it. After you close the window, `snipfast` stays alive without a window and keeps serving the image until another app copies something (it then exits by itself). Until then the image stays in that process's memory. Normally one such process exists, because the next snip replaces the previous one. Set `clipboard_linger_max_mins` to make it give up after N minutes; the clipboard is then empty. If you copied something else before closing the window, SnipFast exits at once and does not touch your clipboard.
- **`+ New` keeps the previous process.** After `+ New` the editor window is gone but, if its image is still on the clipboard, that process keeps serving it until the new snip copies something (or `clipboard_linger_max_mins`). If you cancel the new snip with Esc it stays until you copy something else. On Windows SnipFast follows the clipboard sequence number: an automatic copy (about a second after an edit, and at close or New) only replaces the clipboard if nothing changed it since our last copy, checked again with the clipboard open. Otherwise it is skipped, the status line says "The clipboard changed in another app, so the snip was not copied. Press Copy to copy it.", and closing asks before discarding (checked on Windows 11). A copy made elsewhere in the instant right after ours counts as ours.
- **Annotations do not redact.** The highlighter is see-through and shapes are outlines; the pixels underneath are still in the saved and copied image. Crop the content out instead. After cropping sensitive content, wait for "Copied" or press Copy before pasting; for sensitive snips prefer Save. (A very large older copy that is still being written when a newer one starts could win; this is rare and not fixed.)

## GNOME's window picker and the portal temp file

- **GNOME's window picker.** See the [guide](guide.md#window-snip): its clipboard copy, saved PNG, Recent entry and notification are GNOME's, not SnipFast's.
- **Portal temp file.** On Wayland the screenshot portal writes the capture to a file (on GNOME in `~/Pictures/Screenshots`). SnipFast reads it and deletes it at once, whether or not the read worked, and only if it is a regular file modified just now. If that folder is synced by a cloud client, the file can exist for a moment before it is deleted. The path and mode that KDE uses are not verified.

## OCR

- **OCR text is a copy like any other, and it is kept longer.** Copy all text and a line copy follow `clipboard_history` (Linux: the `x-kde-passwordManagerHint` marker; Windows: no cloud sync, and no Win+V history when `clipboard_history = false`). With the defaults, text read from a snip (for example a 2FA code or a password in the picture) goes into clipboard history and stays in the lingering `snipfast` process until another app copies something. For sensitive snips set `clipboard_history = false` and/or `clipboard_linger_max_mins`. After a text copy the automatic image copies stop replacing the clipboard (press Copy to put the image back), and closing without Save asks before discarding.
- **OCR runs a child process, with the image on a pipe.** The `tesseract` command is started with fixed arguments, an almost empty environment (`OMP_THREAD_LIMIT=1` only), working directory `/`, no shell and no temp files. Its stderr is discarded and SnipFast never prints or logs the recognised text. tesseract itself has network code (libcurl) for image names that are URLs; SnipFast always passes `stdin`, so it is never used.

## Video recording

The recorder is a child process with an almost empty environment (none on Wayland; `DISPLAY` plus `XAUTHORITY` or `HOME` on X11), working directory `/`, `no_new_privs`, no shell, and only two files: the PipeWire stream (or nothing on X11) on stdin and your output file on stdout. Its arguments are fixed words and numbers; your file name never reaches GStreamer. Through the stream SnipFast hands it, the child sees only the screen you shared (it is not sandboxed). Its stderr is passed through (`-q`; SnipFast never turns on debug output). The PipeWire node number and the crop numbers are visible to your own user in `/proc/<pid>/cmdline` while it runs. SnipFast never prints or logs the file path, the token or the node number.

GStreamer still loads plugins from your own `~/.local/share/gstreamer-1.0/plugins` and its registry cache: SnipFast checks the program file, not the plugins, so this is same-user trust (not pinned). The recording is a real file with your screen in it: keep what you record fake while testing, and delete test recordings.

## Window list, activation token, saving

- **Window list (X11, Windows).** Window rectangles are read once at capture time and used only to highlight and cut from the frozen screenshot. No titles, names or process ids are read, stored or printed. xcap (Windows) reads such data internally while it lists windows, but SnipFast never asks for it.
- **Activation token.** To give the new window keyboard focus, `+ New` asks the desktop for a one-time activation token and passes it to the new process in `XDG_ACTIVATION_TOKEN` / `DESKTOP_STARTUP_ID`. It is used once, never printed or stored, and removed from every other child's environment. A tray click may also carry a token from the tray host (any program on the bus can supply one). It is checked (size, no NUL), goes only into the process that click starts, and is never printed or stored. GNOME sending one: not verified.
- **Saving.** See the [guide](guide.md#saving): atomic rename, no overwrite of an existing name. The temporary file is named `.<name>.<pid>-<n>.part` in the target folder. It is removed on failure, but a crash or power cut can leave it behind. On Windows it is not hidden, and a sync client, indexer or antivirus watching that folder can see it for a moment.

## Screenshot permission

On your click, SnipFast sets or removes its own entry in the desktop permission store (table `screenshot`, app `io.github.codewithbalaji.SnipFast`; not under Flatpak). It reads that entry only when a snip was refused, when the permission card is open, or at start of the main window while no `onboarding` choice exists. The choice file only decides which card is shown; it never causes a write. The entry stays until you remove it, also after you uninstall SnipFast. Commands: [daemon.md](daemon.md#one-time-setup-on-gnome-wayland).

## Daemon

It reads no image or clipboard data and opens no window. It starts only the saved, checked path of its own binary with fixed arguments (never a shell, and the hotkey text never reaches a command line). The activation token the portal or the tray host sends (a tray host may send one; any program on the bus can supply one) is checked (size, no NUL), goes only into the environment of the process that trigger starts, is dropped when a trigger does not fire, and is never printed or stored. GNOME sending a tray token: not verified. The lock file `$XDG_RUNTIME_DIR/snipfast-daemon.lock` (else `~/.local/state/snipfast/daemon.lock`) is empty and 0600.

There is no socket: any program of yours that can reach the session bus, including sandboxed apps allowed to use `org.kde.*` names, can press any tray item (New snip, Snip, Delayed snip, Record screen, Open SnipFast, Settings, Quit) or the portal shortcut. Apart from the `default_mode = "full"` case below, no tray item puts the screen on the clipboard or on disk by itself: Window and Full screen are deliberately not in the menu, and Record screen still needs your drag, the save dialog and Start. With `default_mode = "full"` and `auto_copy = true` such a trigger copies the whole screen to the clipboard without a click and, with the screenshot permission granted, no portal prompt (the editor window is visible). That is accepted.

## Reporting a problem

Use fake content in any screenshot, recording or log you share. For security issues see [SECURITY.md](../SECURITY.md).
