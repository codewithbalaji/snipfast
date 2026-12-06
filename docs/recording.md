# Screen recording (Linux)

Choose **Video** in the main window (or `snipfast --capture --mode video`, or `default_mode = "video"` for the daemon). In the overlay drag an area, or press **Full** for the whole first monitor (winit's monitor 0). Then choose where to save the `.mp4` (a name without `.mp4` gets it appended, and an appended name that already exists is refused).

A small always-on-top window shows the area. **Move it out of the area first** (on Wayland a window cannot place itself, so it can end up in the recording), then press **Start**. It shows a red dot, a timer and **Stop**. Stop is greyed for about a second until the first frames are written. Closing the window (the close button or Alt+F4) stops the recording first and closes when the file is finished.

You get an H.264 MP4, at most 30 frames per second, with the mouse cursor. Sound (microphone and system sound) is being built and is not in the window yet: for now a recording has no audio.

## What you need

```
sudo apt install gstreamer1.0-tools gstreamer1.0-pipewire gstreamer1.0-plugins-good gstreamer1.0-plugins-bad gstreamer1.0-plugins-ugly
```

`setpriv` from util-linux is also used (Ubuntu has it). Without these packages Start says so and nothing else changes. SnipFast does not link GStreamer: it runs the system `gst-launch-1.0` (found like `tesseract`: `/usr/bin`, `/usr/local/bin`, then absolute `PATH` entries, refused if world- or group-writable) as a child, with the PipeWire stream on its stdin and the output file on its stdout. The encoder is x264 (`ultrafast`, one thread, constant quality); without it Start says to install `gstreamer1.0-plugins-ugly`.

## Wayland (GNOME)

SnipFast uses the ScreenCast portal. The first time, GNOME shows its screen picker: choose the screen that holds your area. The choice is remembered (see below), and GNOME's own screen-sharing indicator shows while a recording runs; its stop button ends the recording. Share only one screen, and the one the area is on: if its shape does not match, SnipFast refuses and forgets the saved choice. Two monitors with the same aspect ratio are not told apart (not verified with several monitors).

## X11

`ximagesrc` records the area (no portal, no system indicator, so the timer window is the indicator and cannot be minimised). Not verified: it was only checked as pipeline text, not run on an X server.

## Limits and what happens on a crash

- A recording stops after 4 hours (the timer window ends it and saves the file; a frame cap in the recorder is a second limit if SnipFast itself dies).
- A normal stop gives a plain MP4 (checked with a test source).
- If SnipFast is closed or killed in any way, even `kill -9`, the kernel tells the recorder (it runs under `setpriv --pdeathsig INT`) to finish. If the recorder itself has to be killed, or does not get to finish, the MP4 is written in one-second fragments: it is a playable, possibly fragmented file that plays up to about the last second, but it may not be a tidy, seekable file. Tested with a test video source, not with a real screen stream.
- Windows: not yet ("Video recording is not available on Windows yet").

## Remembered screen choice

SnipFast asks GNOME to remember the choice ("until revoked") and keeps the restore token in `~/.local/state/snipfast/screencast.token` (folder 0700, file 0600, only readable by you). Deleting that file makes GNOME ask again on the next recording. It does not remove GNOME's stored permission. The grant lives in the portal permission store (table `screencast`, entries for `io.github.codewithbalaji.SnipFast`). To revoke it:

```
S=(--session --dest org.freedesktop.impl.portal.PermissionStore --object-path /org/freedesktop/impl/portal/PermissionStore)
P=org.freedesktop.impl.portal.PermissionStore
A=io.github.codewithbalaji.SnipFast
for k in $(gdbus call "${S[@]}" --method "$P.List" screencast | grep -o "'[^']*'" | tr -d "'"); do
  gdbus call "${S[@]}" --method "$P.Lookup" screencast "$k" | grep -qF "'$A'" \
    && gdbus call "${S[@]}" --method "$P.DeletePermission" screencast "$k" "$A"
done
```

This works in bash and zsh. `DeletePermission(table, id, app)` removes only SnipFast's grant, not another app's on the same entry. Its signature was checked with `gdbus introspect` on the GNOME this was developed on, but it was not run, so that the picker then comes back is not checked. If an empty entry is left behind, `Delete screencast "$k"` in place of `DeletePermission ...` removes the whole entry.

The remembered choice only works because SnipFast registers its app id with the portal (the same `io.github.codewithbalaji.SnipFast` as the daemon). If that fails, the picker shows every time and nothing is stored.

## The hotkey cannot record by itself

With `default_mode = "video"` the hotkey or tray only opens the area picker. A recording always needs your drag, the save dialog and your Start click. There is no flag to start a recording without them.

## Privacy

A recording is a real file with your screen in it. See [privacy](privacy.md#video-recording). Encoder cost is on the [measurements](measurements.md) page.
