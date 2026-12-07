# Configuration and exit codes

## Settings and configuration

Open **More > Settings** (or Ctrl+,) in the main window, or **Settings…** in the tray menu (`snipfast --settings`). Each control applies when you change it; there is no Save button. A change applies to the next snip (an open editor keeps the settings it started with).

The Settings card is the only place SnipFast writes `config.toml`. The daemon, the snip and editor windows, the command line and the tray never write it. (The one other write is the one-time copy of an old `snip` config into the `snipfast` folder.) What a change does:

- It reads the file again first and then does one of three things.
  - **A link, or a file of another user:** nothing is written. SnipFast still reads it (a dotfiles tool may own it), so its values apply; the card shows "config.toml is a link or belongs to another user. SnipFast reads it but never changes it. Edit it by hand." and switches its controls off.
  - **Not a plain file (a folder, a pipe), larger than 64 KiB, unreadable or not valid TOML:** nothing is written and SnipFast runs on safe defaults. The card shows "config.toml cannot be used. SnipFast uses safe defaults. Fix it by hand or delete it." and switches its controls off.
  - **No home folder (HOME or APPDATA not set):** the card says "No config folder".
- It changes only the key you changed. Your comments, the order of the lines, unknown keys, a byte order mark and the line endings (Windows or Unix) stay. A file with an odd layout (quoted keys, or multi-line values that contain key-like lines) is refused with "SnipFast cannot edit this config layout; edit it by hand" instead of risking your text. A dotted key such as `a.auto_copy` belongs to another table and is left as it is. A new key goes after the last top-level key, below the end of a multi-line value.
- It writes a temporary file next to the original and renames it over it. An existing file keeps its permissions; a new file is 0600 and a folder SnipFast creates is 0700 (Linux). It does not keep the owner, ACLs or extended attributes, and a hard link becomes a separate file.
- Only on/off values, numbers and fixed words are ever written. The hotkey is not set from the card (edit it by hand).
- If you edit the file at the same moment, different keys merge; if you replace the whole file between SnipFast's read and its rename, that one edit is lost.

The card has no setting for microphone or system sound (chosen on the recording bar each time), for skipping the save dialog, or for the screenshot permission (its Manage row only opens the permission card).

A bad file prints a warning on stderr (the error message and line number, never the line itself) and the editor shows "Config invalid, using safe defaults": `auto_copy` and `clipboard_history` are then both off, so nothing is copied or kept without you asking. Unknown keys are ignored.

- Linux: `$XDG_CONFIG_HOME/snipfast/config.toml`, else `~/.config/snipfast/config.toml`
- Windows: `%APPDATA%\snipfast\config.toml`

```toml
# Copy every snip to the clipboard as soon as you select it.
auto_copy = true
# false = ask clipboard managers / Windows clipboard history (Win+V) not to keep snips.
# Windows cloud clipboard sync is always excluded, whatever this says.
clipboard_history = true
# Linux: after the window closes, SnipFast keeps serving the clipboard until another app copies something.
# 0 = no limit; N = give up after N minutes (the clipboard then becomes empty).
clipboard_linger_max_mins = 0
# Daemon only. The key that starts a snip: modifiers Ctrl, Alt, Shift, Super (or Win) plus a-z, 0-9, F1-F12 or Print,
# joined with "+". A letter or digit needs a modifier. "" = no hotkey. On Wayland it is only a suggestion.
# Default Super+Shift+S on Linux, Ctrl+Shift+Print on Windows.
hotkey = "Super+Shift+S"
# Daemon only. The mode of snips the daemon starts: rect, window, free, full or video.
# window on Wayland needs clipboard_history = true (otherwise the hotkey opens Rectangle).
default_mode = "rect"
# Settings > Theme. system (follows the desktop), light or dark. SNIPFAST_THEME=light|dark still wins.
theme = "system"
# Draw the mouse cursor into recordings. Linux: false needs a desktop that can leave it out; otherwise the recording
# is refused before the picker opens (X11: always possible). Windows: false needs Windows 10 version 2004 or later.
record_cursor = true
```

## Exit codes

| Code | Meaning |
|---|---|
| 0 | done: the editor was reached and closed, a recording was saved, the main window was closed or started a snip, `--help` / `--version`, or `--daemon` quit from the tray or found another daemon already running |
| 1 | cancelled: Esc, close or Alt+F4 in the overlay, or Cancel before Start in the recording window, or the portal reported Cancelled (with `--return` the main window is started first) |
| 2 | usage error (bad arguments, message on stderr), `--mode window` on Wayland with `clipboard_history = false` |
| 3 | capture failed (no portal, permission denied, X11 error, Windows capture error), a Wayland window snip larger than 8192 px, the main window could not start the snip, or a recording failed or was too short |
| 4 | the window could not start (for example no GPU or GL). `--daemon`: the lock, the binary or the folder checks failed, there is neither hotkey nor tray, the hotkey stopped while there is no tray, or the hotkey and the tray both stopped |

On a capture failure (code 3) a small error window opens when nobody reads stderr (Linux: stderr is not a terminal; Windows: there is no stderr handle), for example when started from a shortcut. No window for a cancel. If New cannot start a new process (for example the binary was replaced or deleted while the window was open), an error window opens, from the main window with exit code 3 and from the editor with exit code 0.

### Windows console

The release `snipfast.exe` has no console window. In cmd or PowerShell, `--help`, `--version` and usage errors borrow that console and print there, but only when stdout and stderr are both unset: `> file` and `| more` keep working. In cmd the text appeared in order in a chained command line. PowerShell does not wait for a GUI program: the output may appear after the next prompt, and `$o = & snipfast --version` captures nothing. Use a pipe (`snipfast --version | Out-String`, `| more`), or `Start-Process snipfast -ArgumentList '--capture','--mode','video' -Wait -PassThru` and read `.ExitCode`. Started from a shortcut or Win+R there is no stderr, so a bad argument or a capture failure opens an error window instead (`--help` and `--version` show nothing there). Debug builds (`cargo run`) keep the console. Checked with the release exe on Windows 11; a real Win+R start was emulated with a launch that has no console handles.
