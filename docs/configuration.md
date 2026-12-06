# Configuration and exit codes

## Config file

Optional. Never written by SnipFast, only read. A bad file prints a warning on stderr and the editor shows "Config invalid, using safe defaults": `auto_copy` and `clipboard_history` are then both off, so nothing is copied or kept without you asking. Unknown keys are ignored.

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
# Daemon only (Linux). The key that starts a snip: modifiers Ctrl, Alt, Shift, Super plus a-z, 0-9, F1-F12 or Print,
# joined with "+". A letter or digit needs a modifier. "" = no hotkey. On Wayland it is only a suggestion.
hotkey = "Super+Shift+S"
# Daemon only. The mode of snips the daemon starts: rect, window, free, full or video (Linux).
# window on Wayland needs clipboard_history = true.
default_mode = "rect"
```

## Exit codes

| Code | Meaning |
|---|---|
| 0 | done: the editor was reached and closed, a recording was saved, the main window was closed or started a snip, `--help` / `--version`, or `--daemon` quit from the tray or found another daemon already running |
| 1 | cancelled: Esc, close or Alt+F4 in the overlay, or Cancel before Start in the recording window, or the portal reported Cancelled (with `--return` the main window is started first) |
| 2 | usage error (bad arguments, message on stderr), `--mode window` on Wayland with `clipboard_history = false`, or `--daemon` on Windows (not available yet) |
| 3 | capture failed (no portal, permission denied, X11 error, Windows capture error), a Wayland window snip larger than 8192 px, the main window could not start the snip, or a recording failed or was too short |
| 4 | the window could not start (for example no GPU or GL). `--daemon`: the lock, the binary or the folder checks failed, there is neither hotkey nor tray, the hotkey stopped while there is no tray, or the hotkey and the tray both stopped |

On a capture failure (code 3) a small error window opens when stderr is not a terminal, for example when started from a shortcut. No window for a cancel. If New cannot start a new process (for example the binary was replaced or deleted while the window was open), an error window opens, from the main window with exit code 3 and from the editor with exit code 0.
