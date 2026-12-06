# Known limits

- **Windows is experimental.** The Windows build only compiles (`cargo check --target x86_64-pc-windows-msvc`); it has not been run. The Windows tray and hotkey are missing (`snipfast --daemon` exits with code 2), and text recognition and video recording are not available there yet. Capture runs before the window sets its DPI awareness, so at display scales other than 100% the screenshot and the window rectangles may disagree.
- **Recording is being redesigned.** Sound (microphone and system sound) is being built and is not in the recording window yet. X11 recording was only checked as pipeline text. See [recording](recording.md).
- **One default microphone.** The audio work uses the default PulseAudio/PipeWire input and the default output monitor. There is no device picker.
- **Text recognition** is English only and needs the system `tesseract`. See [ocr](ocr.md).
- **Not verified:** X11 with two monitors (Xephyr cannot make two RandR CRTCs), mixed scale factors, KDE, wlroots, and the Windows runtime. Autostart (log out and in) is not verified either.
- **Wayland monitor layout** comes from xdg-output through `smithay-client-toolkit`. With a headless GNOME Shell (three virtual monitors of different sizes, scale 1) the order matched winit's. On a real GNOME session with 1.25 scaling and several monitors it is not verified.
- **Tested on:** GNOME 50 on Wayland with one monitor, and X11 (Xephyr with Openbox) with one monitor.
- **Window snip on Wayland** hands off to GNOME's own screenshot tool. See the [guide](guide.md#window-snip).
- **No redaction tool.** Crop sensitive content out instead.
