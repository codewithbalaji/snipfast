# Screen recording

Choose **Video** in the main window (or `snipfast --capture --mode video`, or `default_mode = "video"` for the daemon). In the overlay drag an area, or choose **Screen** in the shape menu for the whole first monitor (winit's monitor 0).

## The bar

A small floating bar appears next to the area (above it if there is room, else below, else inside its top edge). A dashed white and dark border marks the area from outside; clicks go through it to the apps below. Both are placed outside the recorded pixels, so they are not in the video. Drag the bar to move it.

- **Before recording:** `[Start]`, the size, a microphone button, a system-sound button and a close button (Esc also closes). Both sound buttons are **off** every time; the choice is not remembered. The save dialog opens when you press Start and its title says what is on, for example "Save recording (microphone ON, system sound OFF)".
- **Recording:** `[Stop]`, a blinking red dot and the time, and the sound state (read only: sound cannot change during a recording). The small button on the right makes the bar a pill (dot, time, Stop); click the time to show the controls again. Stop is greyed for about a second until the first frames are written. Alt+F4 on the bar stops the recording first and closes when the file is finished.
- **Screen:** a whole screen has no outside, so the bar is in the video. It is a small pill in the top-right corner from the start, and the bar says so before you start.
- **Done:** the file name (or the error) and a close button. Exit code 0 means saved, 3 means it failed, 1 means you cancelled before a recording ended.

You get an H.264 MP4, at most 30 frames per second, with the mouse cursor unless you turn off Settings > Show the mouse cursor. If a Wayland desktop cannot leave the cursor out, the bar says so as soon as it opens (before Start and the save dialog), and the recording is refused before the picker opens: "This desktop cannot hide the mouse cursor. Turn on Show the mouse cursor in Settings." (GNOME is not checked yet.) With sound on, AAC audio (128 kb/s) is added: the microphone is the default input from your system sound settings, system sound is the default output's monitor. Tell the people on a call that you record when system sound is on. Sound needs a private `XDG_RUNTIME_DIR` (the normal desktop one) and the PulseAudio or PipeWire-Pulse socket. Recording sound from real hardware is not checked yet.

## What you need (Linux)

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

## Windows

Windows 10 version 2004 or later, or Windows 11, x64. Only Windows 11 (build 26300) was tried: one 1920 x 1080 monitor at 125%, an Intel integrated GPU, and the Intel hardware encoder from the driver store was the one that ran. 2004 or later is needed only to hide the cursor; older versions are not tested. Recording runs inside SnipFast, with no other program: Windows' own screen capture (Windows.Graphics.Capture) hands SnipFast the frames, and Media Foundation, the video encoder that is part of Windows, writes the MP4 (it may use your graphics card's hardware encoder). Nothing needs installing. On Windows N editions Media Foundation is missing until you install the Media Feature Pack (Settings > Optional features); Start then says so ("Recording needs Media Foundation ..."). Windows N is not verified.

- **Sound.** The bar has the microphone and system-sound buttons on Windows too (both off every time; the save dialog title says what is on). Sound is read inside SnipFast through Windows audio (WASAPI) from the default devices at the moment you press Start; if you change the default device later, the recording does not follow it. The chosen sources are mixed into one AAC track (128 kb/s, 48 kHz stereo) in the same MP4, and a source that plays nothing is silence. If a chosen device is disconnected during the recording, that sound goes silent, the recording continues and the Done line says so. Start refuses before any file is made with "Microphone access is off for desktop apps: Settings > Privacy & security > Microphone", "No microphone found: Windows has no default recording device", "No sound output found to record system sound from", "Another app is using the microphone or sound output exclusively; close it or turn that sound off" or "Recording failed (Windows 0x...)"; whether switching microphone access off in Windows is refused at Start or only gives a silent microphone is not verified. With sound on, if SnipFast is paused for more than 10 s (the PC went to sleep, or a stall; sleep not verified), the recording ends and the file keeps what was recorded before ("Recording stopped: SnipFast was paused for more than 10 s (sleep or a stall). NAME keeps what was recorded before"). It needs the AAC encoder that comes with Windows (on Windows N: the Media Feature Pack).
- **System sound records everything Windows plays on the default output:** other apps, other people on a call, notification sounds. Tell people on a call that you record. Use headphones: with speakers the microphone hears them (echo). A Bluetooth headset may switch to call quality while its microphone is on, and system sound may stop (not verified). Protected (DRM) and exclusive-mode audio may record as silence (not verified). Loud sources are added and clipped, with no limiter.
- **Sound on Windows is new and not yet tried with real sound hardware:** the microphone indicator (on while the microphone is on, off after Stop), the lip-sync between sound and picture, the CPU use with sound, a headset unplugged during a recording and a 44.1 kHz output are all not verified.
- **Mouse cursor.** Settings > Show the mouse cursor applies. Turning it off needs Windows 10 version 2004 or later; before that the recording is refused with a message (not verified on Windows 10).
- **Video.** H.264 (Main profile), 30 frames per second at most, about 3 bits per pixel (6 Mb/s for 1080p, at least 1 Mb/s). A still screen still gives a file as long as the recording (Media Foundation repeats the frame). A keyframe comes about every 4 seconds (measured on one PC), so seeking in the file is coarse.
- **Windows draws a border.** While a recording runs, Windows puts a coloured border around the whole monitor that holds your area (pink on the PC tried, usually yellow; the colour depends on Windows): its own sign that an app captures the screen. SnipFast cannot turn it off. On the PC tried it was not in the video (an area never touches the monitor edge, and the edges of a whole-screen video were clean). After a hard kill (`taskkill /F`) in the first seconds of a recording it stayed about 10 s: that is Windows' behaviour. SnipFast's own dashed border and the bar are placed outside the recorded area, as on Linux, and SnipFast asks Windows to keep them out of the capture (the border strips always, the bar in an area recording; Windows 10 version 2004 and later), because Windows 11 draws a shadow and rounded outline around them that otherwise showed in the first ~40 px of the video. While a recording runs they (and the bar, with its "Saved ..." text, in an area recording) are therefore also hidden from your own screenshots and screen sharing; before Windows 10 version 2004 they are not hidden. The developer recorded an area by hand on Windows 11 and it worked; that this fix removed the edge leak is not checked by a new recording yet (with several monitors at different scales their placement is not verified).
- **Small areas.** An area under 64 x 64 px is refused before a file is made ("This area is too small to record on Windows (at least 64 x 64 px); choose a larger area"): 20 x 20, 32 x 32 and 48 x 48 failed in the encoder on the PC tried, 64 x 64 worked. Other GPUs may have other minimums (not verified).
- **Size limit.** A side over 4096 px, or more pixels than 4096 x 2304, is refused before a file is made: "This area is too large to record on Windows (at most 4096 x 2304 px or the same number of pixels); choose a smaller area". The encoder's own limit is not documented, so this is a safe rule, not a measured one. Portrait 1440 x 2560 and 2160 x 3840 pass; 5120 x 1440 does not.
- **The screen changes.** If the resolution changes, the screen turns or the monitor is unplugged, the recording stops and the file is saved ("Recording stopped (the screen changed or was disconnected). Saved NAME"). If the screen layout changed between the snip and Start, Start refuses ("The screen layout changed since the capture started; start the recording again"); it never records a different monitor than the one you chose. If you rearrange same-size monitors in that moment so that another one now sits where yours was, that other monitor is recorded (its border shows it).
- **The file.** A fragmented MP4, so a crash keeps what was written. If SnipFast ends in any way, the recording ends with it and the file plays up to about the last second (0.06 to 0.33 s were lost in seven forced kills on one PC, `taskkill /F` and End task, with the release exe); a crash in the first moment can leave an empty file. After a power cut or a Windows crash nothing is promised. A name with `:` is refused ("The file name cannot contain ':'"). An existing file you typed is replaced only after the save dialog confirmed it (and if that recording then fails before any data is written, the old file is gone too, as on Linux); a name SnipFast made by adding `.mp4` is never replaced.
- **Measured on one PC** (Intel integrated GPU, hardware encoder, Windows 11 build 26300, 125% scaling): a 640 x 360 area used about 12% of one core and about 200 MB; a 1080p whole screen about 32% of one core and about 280 MB. The files were H.264 Main at 30 fps, as long as the wall clock, with a keyframe about every 4.3 s, no user or computer name in the metadata, and the colours tagged to match the converter. Checked there too: the cursor setting, the capture-DLL refusal, tray Record and the hotkey with `default_mode = "video"` opening the picker, an overwrite confirmed in the save dialog, and a `:` in the name (the save dialog refuses it itself).
- **Cancel.** Closing the bar while it says Starting (or pressing its cancel button) never keeps a file, with or without sound; once the timer shows, closing stops the recording and saves it.
- **A capture DLL next to the exe.** If a file named `Windows.Graphics.Capture.dll`, `Windows.Graphics.dll` or `Windows.dll` is in the SnipFast folder, recording refuses ("Recording is off: remove NAME from the SnipFast folder") and snipping is not affected.
- **Not verified:** a Windows toast in the video, the size-limit message, several monitors, mixed scaling (the border strips may sit inside the recorded area for about one frame when the bar moves to a monitor with a different scale), 100% and 150% scaling, HDR screens, hybrid (two GPU) laptops, Windows 10, Windows N, 4K, a resolution change during a recording, lock and sleep, a Process Monitor check of file and DLL lookups (including MMDevApi.dll, AudioSes.dll and mfAACEnc.dll), whether the MP4 writer blocks audio writes next to a still screen (a recording with sound turns Media Foundation's write throttling off to avoid that, so the writer's memory can grow if the encoder is slower than real time; a video-only recording keeps it), hardware transforms off (the software encoder), and the B1 fix by recording.

## Limits and what happens on a crash

- A recording stops after 4 hours (the bar ends it and saves the file; a frame cap in the recorder is a second limit if SnipFast itself dies).
- A normal stop gives a plain MP4 (checked with a test source).
- If SnipFast is closed or killed in any way, even `kill -9`, the kernel tells the recorder (it runs under `setpriv --pdeathsig INT`) to finish. If the recorder itself has to be killed, or does not get to finish, the MP4 is written in one-second fragments: it is a playable, possibly fragmented file that plays up to about the last second, but it may not be a tidy, seekable file. Tested with a test video source, not with a real screen stream.
- Windows: sound, a size limit and the other points are in the Windows section above. The 4 hour limit is the bar's; there is no second one inside the Windows recorder.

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
