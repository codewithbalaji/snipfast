# Tray, hotkey and autostart

`snipfast --daemon` is a small resident process with no window. Pressing the hotkey, a left click on the tray icon, or the menu entry "New snip" starts `snipfast --capture --mode <default_mode>` as a separate process. Quit in the tray menu stops the daemon.

## The tray menu

| Entry | Starts |
|---|---|
| New snip | `--capture --mode <default_mode>`, like the hotkey and a left click |
| Snip > Rectangle, Freeform | `--capture --mode rect` / `free` |
| Delayed snip > 3, 5, 10 seconds | the `default_mode` snip with `--delay 3`, `5` or `10` |
| Record screen | `--capture --mode video` (you still drag, pick the save place and press Start) |
| Open SnipFast | the main window (another process: a second window is possible) |
| Settings… | `snipfast --settings`: the main window with the Settings card open |
| Quit | stops the daemon |

Window and Full screen are not in the menu on purpose (see [privacy](privacy.md#daemon)). The menu never reads `config.toml` and never changes anything; settings are changed in the Settings card. `snipfast --settings` takes no other arguments. Submenus and the click behaviour (a left click may open the menu instead of starting a snip, with New snip as its first entry) are **not verified on GNOME's AppIndicator**.

## Linux

Only one daemon runs at a time: a second `snipfast --daemon` prints "already running" and exits 0. On Linux, opening SnipFast from the app grid (or `snipfast` with no arguments) also starts the daemon if it is not running, so the tray icon and hotkey stay after you close the window (Quit in the tray stops it). Autostart is only needed to have them from login.

Run it with the absolute path of the binary, and keep the binary somewhere only you can write (for example `~/.local/bin`).

### One-time setup on GNOME Wayland

Tested on GNOME 50 only; KDE is not checked.

1. Put `assets/io.github.codewithbalaji.SnipFast.desktop` into `~/.local/share/applications/` (mode 0644) and replace the placeholder `Exec=/ABSOLUTE/PATH/TO/snipfast` with the absolute path of the binary, with no arguments. It must be replaced: the file does not work as shipped, and a bare `Exec=snipfast` would run whatever `snipfast` comes first on `PATH` with the permission from step 2. The portal looks the app up by this file name (the app id is `io.github.codewithbalaji.SnipFast`). Quoting in a `.desktop` file: write `%` as `%%`, and put the path in double quotes if it has spaces or any of `"` `` ` `` `$` `\`, with each of those four escaped by a `\` inside the quotes (a `\` has to be doubled once more in the file). The simplest way is a path without such characters. (The `.deb` installs a ready `.desktop` file for you.)
2. Allow screenshots for SnipFast. When SnipFast runs under this app id (from the app grid, or from an autostart entry named like the app id, see [Autostart](#autostart); not verified for autostart), the Screenshot portal asks for a per-app permission and cannot show its question, so the capture is refused. SnipFast then shows a card: **Allow** (or **Allow and snip** after a refused snip) sets exactly the entry below, and **Remove** (More > Settings > Screenshot permission > Manage…), or the second command below, undoes it. The card also opens the first time you start the main window on GNOME Wayland when the permission is not set or is turned off. The card also shows both commands under "Manual commands (gdbus)" (open by default when the window cannot change the permission). To do it by hand, grant it once:

   ```
   gdbus call --session --dest org.freedesktop.impl.portal.PermissionStore --object-path /org/freedesktop/impl/portal/PermissionStore --method org.freedesktop.impl.portal.PermissionStore.SetPermission screenshot true screenshot io.github.codewithbalaji.SnipFast "['yes']"
   ```

   This lets anything running as `io.github.codewithbalaji.SnipFast` take screenshots without asking, and the grant stays after you remove SnipFast or the `.desktop` file. Grant it only if you use the app grid or the daemon. To force a denial use the same command with `"['no']"`. To remove the entry completely (back to the default, ask):

   ```
   gdbus call --session --dest org.freedesktop.impl.portal.PermissionStore --object-path /org/freedesktop/impl/portal/PermissionStore --method org.freedesktop.impl.portal.PermissionStore.DeletePermission screenshot screenshot io.github.codewithbalaji.SnipFast
   ```

   SnipFast writes or removes only its own screenshot entry, and only when you click Allow or Remove in its window. It never does this from the daemon, the command line or the config, and never under Flatpak. It reads that entry (and only that one) when a snip was refused, when the permission card is open, and at start of the main window while the choice file `~/.local/state/snipfast/onboarding` does not exist. "Don't ask again" on the card stores `never` in that file and a refused snip then only shows an error message.
3. Start `snipfast --daemon`. The first time, GNOME shows a dialog for the shortcut "Take a screenshot" with the suggested key (Super+Shift+S). Accept it or pick another key; GNOME remembers the choice. The `hotkey` config value is only a suggestion on Wayland.
4. The tray icon needs an AppIndicator extension on GNOME (Ubuntu has it). Without it, stderr says "no tray host yet; the icon appears when one starts", the hotkey works, and the icon shows up if the extension starts later (for example right after login). The daemon only says "the tray could not start" when the tray service itself fails (for example no session bus).

### X11

There is no dialog: the daemon grabs the key itself (`hotkey`, default Super+Shift+S; Ctrl = Control, Alt = Mod1 and Super = Mod4 are assumed, as on a standard layout). If another program holds the key, stderr says so and only the tray remains.

### Good to know

- **Do not use a custom shortcut and the daemon on the same key**: both would fire and you would get two overlays. Pick one. `hotkey = ""` turns the daemon's hotkey off (tray only). An invalid config also turns the default hotkey back on, and an invalid `hotkey` value falls back to the default with a message.
- **Held key:** a trigger fires only after one second without another trigger, so holding the key (autorepeat) gives one snip. At most three snips started by the daemon may be alive at once (a snip lingers while it serves the clipboard), and at most three main or Settings windows started from the tray; one more prints a line on stderr and does nothing. A flood of tray or portal events keeps the quiet period running, so it can only keep the hotkey from firing, nothing more.
- **Activation token from the tray.** A tray click may also carry a token from the tray host (any program on the bus can supply one). It is checked (size, no NUL), goes only into the process that click starts, and is never printed or stored. GNOME sending one: not verified. Without one, the overlay may need a click before it takes keys; the hotkey passes a token on GNOME, and the mouse always works.
- **After an `xdg-desktop-portal` restart the hotkey stops silently**, and a restarted daemon occasionally got no key events in testing (cause not known). If the hotkey does nothing, quit the daemon and start it again.
- **Starting from a terminal:** snips started by the daemon inherit its stderr. If you close that terminal they may crash when they print. Start the daemon from autostart or with `setsid snipfast --daemon`.
- **Stopping:** tray Quit, or `pkill -u "$USER" -f -- '(^|/)snipfast --daemon$'`. Snips that are already open keep running.
- **Updating the binary** while the daemon runs is fine: the next trigger starts the new file at the same path.

### Autostart

Create `~/.config/autostart/io.github.codewithbalaji.SnipFast.desktop` (mode 0644). Use exactly this file name, the same as the app id: GNOME starts autostart entries in a systemd scope named after the file, and the portal takes the app id from that scope, so a different name would not match the permission from step 2. Use the absolute path and the quoting rule above:

```
[Desktop Entry]
Type=Application
Name=SnipFast daemon
Exec=/home/you/.local/bin/snipfast --daemon
Terminal=false
```

The application `.desktop` file has `Exec=` with no arguments (it opens the main window); `--daemon` appears only in the autostart file. **Autostart is not verified**: logging out and in with this file, whether the app id then matches, whether a hotkey snip captures, and whether the tray icon is there (the tray waits for the AppIndicator watcher, see step 4).

### A keyboard shortcut without the daemon

Alternatively bind `snipfast --capture` to a key with the desktop's own shortcut settings, and do not run the daemon on the same key. Use the absolute path of the binary.

- **GNOME:** Settings, Keyboard, Keyboard Shortcuts, Custom Shortcuts, add one. Name `SnipFast`, command `/home/you/path/to/snipfast --capture`, then press the key combination (for example Super+Shift+S).
- **KDE Plasma:** System Settings, Keyboard, Shortcuts, Add New, Command or Script. Command `/home/you/path/to/snipfast --capture`, then set the shortcut on the new entry.

If the overlay does not react to keys until you click it, that is the compositor's focus handling; the mouse always works.

## Windows

Windows 10 version 1703 or later, or Windows 11, x64. The tray menu is the table above, (**Record screen** opens the area picker; a recording still needs your drag, the save dialog and Start). Checked with the release exe on Windows 11 (build 26300, 125% scaling, dark theme), with synthetic input: opening the main window starts the daemon with no console; a second `--daemon` exits 0 and says "already running" on stderr; Ctrl+Shift+Print opens the overlay with Notepad, the desktop or the main window in front, and Esc works without a click; a held key gives one snip; left click, double click and every menu item work (checked before Record screen was enabled; the Record screen item is not checked by hand yet); Quit removes the icon at once; with the hotkey taken the tray still works; `hotkey = ""` leaves the tray only; an invalid value falls back to the default; closing the terminal it was started from keeps the daemon running; idle it used about 12 MB and 0% CPU. The notes under Linux > Good to know about a custom shortcut on the same key, `hotkey = ""`, the invalid-hotkey fallback, the held key and the three-live caps apply on Windows too.

- **Starting it.** Opening SnipFast (a pinned `snipfast.exe`, a shortcut or a double-click) opens the main window and starts the daemon if none is running, so the tray icon and hotkey stay after you close the window. You can also run `snipfast --daemon`: it has no console and no window. To pin SnipFast, pin the exe or a shortcut to it from Explorer's right-click menu. On Windows 11 the icon may sit in the overflow ("^") next to the clock; drag it out to keep it visible.
- **The hotkey is Ctrl+Shift+Print by default.** Plain Print Screen and the Win+Shift+S family stay with Windows' Snipping Tool. The default leaves them to Windows; if you set one, registering it usually fails and the tooltip says the key is taken (not verified). With no Print Screen key, set `hotkey = "Alt+Shift+S"` in `%APPDATA%\snipfast\config.toml` (see [configuration](configuration.md)), then choose Quit in the tray menu and open SnipFast again. `Win` is accepted as another name for `Super`. Whether the hotkey arrives while every kind of window is in front (for example an elevated program) is **not verified**.
- **A taken key.** If another program already holds the key, the daemon has no hotkey, the tray icon's tooltip says "hotkey off ... is taken by another program", and the tray still works. A key pressed while the tray menu is open is ignored.
- **A left click on the tray icon starts a snip** (New snip); a right click opens the menu. A held key gives one snip.
- **One daemon per user.** It holds an empty lock file, `%LOCALAPPDATA%\snipfast\daemon.lock`, and a second `snipfast --daemon` returns at once. The lock relies on the default access rights of your profile folder, which are not checked: another account that can write there could hold the lock, and your daemon would then behave as if one were running. Do not create folders directly under `C:\` for SnipFast (see Autostart on Windows).
- **No console.** `--daemon` never attaches to a console, so its messages ("already running", a taken hotkey) are not shown; the hotkey state is in the tooltip. Redirecting its stderr to a file (`2> file`): **not verified**.
- **Known limit:** pressing Enter or Space on the focused tray icon (Win+B, then the overflow) does not start a snip, because tray-icon does not turn keyboard activation into a click. Use the mouse, Shift+F10 or the Menu key for the menu, or the hotkey.
- **Updating:** choose Quit in the tray menu before replacing `snipfast.exe`.
- **Stopping it:** Quit in the tray menu removes the icon at once; snips that are already open keep running. If you end the process in Task Manager, Windows may leave a ghost icon until you move the mouse over it.

### Autostart on Windows

Press Win+R, enter `shell:startup`, then New > Shortcut with the target `"C:\Users\you\AppData\Local\Programs\SnipFast\snipfast.exe" --daemon` (use your own path). **Keep the exe in a folder that only you can write to.** The daemon starts that exe again on every trigger, so whoever can replace the file runs code as you. Check with `icacls "<folder>"`: only you, SYSTEM and Administrators should have W, M or F. A folder directly under `C:\` is not suitable: Authenticated Users can usually change files there. To turn it off, delete the shortcut or use Task Manager > Startup apps. SnipFast has no autostart switch of its own.

### Not verified on Windows

Explorer restarting (the icon should come back), sign-out and sign-in autostart, fast user switching (the lock is per user), the hotkey with an elevated window in front, 100% and 150% scaling and the light theme, real (not synthetic) mouse clicks, the tooltip that says a key is taken when you hover the icon, and what a program at a lower integrity level can do to the tray window (see [privacy](privacy.md#daemon)).
