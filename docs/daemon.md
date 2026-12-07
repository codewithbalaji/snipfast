# Tray, hotkey and autostart (Linux)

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

Only one daemon runs at a time: a second `snipfast --daemon` prints "already running" and exits 0. On Linux, opening SnipFast from the app grid (or `snipfast` with no arguments) also starts the daemon if it is not running, so the tray icon and hotkey stay after you close the window (Quit in the tray stops it). Autostart is only needed to have them from login.

Run it with the absolute path of the binary, and keep the binary somewhere only you can write (for example `~/.local/bin`).

## One-time setup on GNOME Wayland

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

## X11

There is no dialog: the daemon grabs the key itself (`hotkey`, default Super+Shift+S; Ctrl = Control, Alt = Mod1 and Super = Mod4 are assumed, as on a standard layout). If another program holds the key, stderr says so and only the tray remains.

## Good to know

- **Do not use a custom shortcut and the daemon on the same key**: both would fire and you would get two overlays. Pick one. `hotkey = ""` turns the daemon's hotkey off (tray only). An invalid config also turns the default hotkey back on, and an invalid `hotkey` value falls back to the default with a message.
- **Held key:** a trigger fires only after one second without another trigger, so holding the key (autorepeat) gives one snip. At most three snips started by the daemon may be alive at once (a snip lingers while it serves the clipboard), and at most three main or Settings windows started from the tray; one more prints a line on stderr and does nothing. A flood of tray or portal events keeps the quiet period running, so it can only keep the hotkey from firing, nothing more.
- **Activation token from the tray.** A tray click may also carry a token from the tray host (any program on the bus can supply one). It is checked (size, no NUL), goes only into the process that click starts, and is never printed or stored. GNOME sending one: not verified. Without one, the overlay may need a click before it takes keys; the hotkey passes a token on GNOME, and the mouse always works.
- **After an `xdg-desktop-portal` restart the hotkey stops silently**, and a restarted daemon occasionally got no key events in testing (cause not known). If the hotkey does nothing, quit the daemon and start it again.
- **Starting from a terminal:** snips started by the daemon inherit its stderr. If you close that terminal they may crash when they print. Start the daemon from autostart or with `setsid snipfast --daemon`.
- **Stopping:** tray Quit, or `pkill -u "$USER" -f -- '(^|/)snipfast --daemon$'`. Snips that are already open keep running.
- **Updating the binary** while the daemon runs is fine: the next trigger starts the new file at the same path.

## Autostart

Create `~/.config/autostart/io.github.codewithbalaji.SnipFast.desktop` (mode 0644). Use exactly this file name, the same as the app id: GNOME starts autostart entries in a systemd scope named after the file, and the portal takes the app id from that scope, so a different name would not match the permission from step 2. Use the absolute path and the quoting rule above:

```
[Desktop Entry]
Type=Application
Name=SnipFast daemon
Exec=/home/you/.local/bin/snipfast --daemon
Terminal=false
```

The application `.desktop` file has `Exec=` with no arguments (it opens the main window); `--daemon` appears only in the autostart file. **Autostart is not verified**: logging out and in with this file, whether the app id then matches, whether a hotkey snip captures, and whether the tray icon is there (the tray waits for the AppIndicator watcher, see step 4).

## A keyboard shortcut without the daemon

Alternatively bind `snipfast --capture` to a key with the desktop's own shortcut settings, and do not run the daemon on the same key. Use the absolute path of the binary.

- **GNOME:** Settings, Keyboard, Keyboard Shortcuts, Custom Shortcuts, add one. Name `SnipFast`, command `/home/you/path/to/snipfast --capture`, then press the key combination (for example Super+Shift+S).
- **KDE Plasma:** System Settings, Keyboard, Shortcuts, Add New, Command or Script. Command `/home/you/path/to/snipfast --capture`, then set the shortcut on the new entry.

If the overlay does not react to keys until you click it, that is the compositor's focus handling; the mouse always works.
