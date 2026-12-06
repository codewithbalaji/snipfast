# Known limits

- **Windows:** coming soon. The tray and hotkey (`snipfast --daemon` exits with code 2), text recognition and video recording are not there yet. Capture runs before the window sets its DPI awareness, so at display scales other than 100% the screenshot and the window rectangles may disagree.
- **The recording bar is new.** Sound (microphone and system sound) is switched on in the bar but recording from real hardware is not checked yet, and the bar's behaviour on GNOME (staying above other windows, XWayland) is not checked by the developer; it was checked on X11 in Xephyr with Openbox. In a full-screen recording the bar is in the video. See [recording](recording.md).
- **One default microphone.** The audio work uses the default PulseAudio/PipeWire input and the default output monitor. There is no device picker.
- **Text recognition** is English only and needs the system `tesseract`. See [ocr](ocr.md).
- **Not verified:** X11 with two monitors (Xephyr cannot make two RandR CRTCs), mixed scale factors, KDE, wlroots, and the Windows runtime. Autostart (log out and in) is not verified either.
- **Wayland monitor layout** comes from xdg-output through `smithay-client-toolkit`. With a headless GNOME Shell (three virtual monitors of different sizes, scale 1) the order matched winit's. On a real GNOME session with 1.25 scaling and several monitors it is not verified.
- **Tested on:** GNOME 50 on Wayland with one monitor, and X11 (Xephyr with Openbox) with one monitor.
- **Window snip on Wayland** hands off to GNOME's own screenshot tool. See the [guide](guide.md#window-snip).
- **No redaction tool.** Crop sensitive content out instead.
