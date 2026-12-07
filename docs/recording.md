# Screen recording (Linux)

Choose **Video** in the main window (or `snipfast --capture --mode video`, or `default_mode = "video"` for the daemon). In the overlay drag an area, or choose **Screen** in the shape menu for the whole first monitor (winit's monitor 0).

## The bar

A small floating bar appears next to the area (above it if there is room, else below, else inside its top edge). A dashed white and dark border marks the area from outside; clicks go through it to the apps below. Both are placed outside the recorded pixels, so they are not in the video. Drag the bar to move it.

- **Before recording:** `[Start]`, the size, a microphone button, a system-sound button and a close button (Esc also closes). Both sound buttons are **off** every time; the choice is not remembered. The save dialog opens when you press Start and its title says what is on, for example "Save recording (microphone ON, system sound OFF)".
- **Recording:** `[Stop]`, a blinking red dot and the time, and the sound state (read only: sound cannot change during a recording). The small button on the right makes the bar a pill (dot, time, Stop); click the time to show the controls again. Stop is greyed for about a second until the first frames are written. Alt+F4 on the bar stops the recording first and closes when the file is finished.
- **Screen:** a whole screen has no outside, so the bar is in the video. It is a small pill in the top-right corner from the start, and the bar says so before you start.
- **Done:** the file name (or the error) and a close button. Exit code 0 means saved, 3 means it failed, 1 means you cancelled before a recording ended.

You get an H.264 MP4, at most 30 frames per second, with the mouse cursor unless you turn off Settings > Show the mouse cursor. If a Wayland desktop cannot leave the cursor out, the bar says so as soon as it opens (before Start and the save dialog), and the recording is refused before the picker opens: "This desktop cannot hide the mouse cursor. Turn on Show the mouse cursor in Settings." (GNOME is not checked yet.) With sound on, AAC audio (128 kb/s) is added: the microphone is the default input from your system sound settings, system sound is the default output's monitor. Tell the people on a call that you record when system sound is on. Sound needs a private `XDG_RUNTIME_DIR` (the normal desktop one) and the PulseAudio or PipeWire-Pulse socket. Recording sound from real hardware is not checked yet.

## What you need

```
sudo apt install gstreamer1.0-tools gstreamer1.0-pipewire gstreamer1.0-plugins-good gstreamer1.0-plugins-bad gstreamer1.0-plugins-ugly
```

`setpriv` from util-linux is also used (Ubuntu has it). Without these packages Start says so and nothing else changes. SnipFast does not link GStreamer: it runs the system `gst-launch-1.0` (found like `tesseract`: `/usr/bin`, `/usr/local/bin`, then absolute `PATH` entries, refused if world- or group-writable) as a child, with the PipeWire stream on its stdin and the output file on its stdout. The encoder is x264 (`ultrafast`, one thread, constant quality); without it Start says to install `gstreamer1.0-plugins-ugly`.

## Wayland (GNOME)

SnipFast uses the ScreenCast portal. The first time, GNOME shows its screen picker: choose the screen that holds your area. The choice is remembered (see below), and GNOME's own screen-sharing indicator shows while a recording runs; its stop button ends the recording. Share only one screen, and the one the area is on: if its shape does not match, SnipFast refuses and forgets the saved choice. Two monitors with the same aspect ratio are not told apart (not verified with several monitors).

## XWayland

The video window runs as an X11 client even on Wayland (the photo overlay stays on Wayland): only an X11 window can be placed, kept above other windows and made click-through on GNOME. So video needs XWayland (`DISPLAY` set; Ubuntu has it) and says so otherwise (exit 3). The recording itself still uses the portal. Staying above a maximised app, the border and the bar under GNOME are not checked by the developer yet.

## X11

`ximagesrc` records the area (no portal, no system indicator, so the bar is the indicator). Checked in Xephyr with Openbox: an area recording gives an MP4 of exactly the area size, with no bar and no border in it. The bar and border are transparent windows, so an X11 session without a compositor draws their corners and gaps black (the border itself is opaque and fine).

## Limits and what happens on a crash

- A recording stops after 4 hours (the bar ends it and saves the file; a frame cap in the recorder is a second limit if SnipFast itself dies).
- A normal stop gives a plain MP4 (checked with a test source).
- If SnipFast is closed or killed in any way, even `kill -9`, the kernel tells the recorder (it runs under `setpriv --pdeathsig INT`) to finish. If the recorder itself has to be killed, or does not get to finish, the MP4 is written in one-second fragments: it is a playable, possibly fragmented file that plays up to about the last second, but it may not be a tidy, seekable file. Tested with a test video source, not with a real screen stream.
- Windows: coming soon ("Video recording is coming soon on Windows").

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

With `default_mode = "video"` the hotkey or tray only opens the area picker, and so does the tray's Record screen entry. A recording always needs your drag, the save dialog and your Start click. There is no flag to start a recording without them.

## Privacy

A recording is a real file with your screen in it. See [privacy](privacy.md#video-recording). Encoder cost is on the [measurements](measurements.md) page.
