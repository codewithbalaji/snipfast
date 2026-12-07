// Release builds on Windows are GUI-subsystem: no console window behind the editor. Debug and test builds keep the
// console so `cargo run` and `cargo test` print as usual; the text commands attach the parent console (platform).
#![cfg_attr(
    all(windows, not(debug_assertions), not(test)),
    windows_subsystem = "windows"
)]

mod about;
mod app;
mod brand;
#[cfg(target_os = "linux")]
mod child;
mod clip;
mod config;
#[cfg(target_os = "linux")]
mod daemon;
mod editor;
mod export;
mod home;
mod ocr;
mod overlay;
#[cfg(target_os = "linux")]
mod perm;
mod platform;
#[cfg(target_os = "linux")]
mod recbar;
#[cfg(target_os = "linux")]
mod record;
mod settings;
mod shot;
mod ui;

/// Must match the .desktop file name (assets/): the portal looks the app up by it and GNOME links windows to the icon by it.
pub const APP_ID: &str = "io.github.codewithbalaji.SnipFast";

use eframe::egui;
use std::process::ExitCode;

/// Exit codes (plan section 6).
pub const EXIT_DONE: u8 = 0; // editor reached and closed, help, version
pub const EXIT_CANCELLED: u8 = 1; // Esc, close in the overlay, or portal Cancelled
pub const EXIT_USAGE: u8 = 2; // bad args
pub const EXIT_CAPTURE: u8 = 3; // capture failed
pub const EXIT_UI: u8 = 4; // UI failed to start

const USAGE: &str = "usage: snipfast [--mode rect|window|free|full|video] [--delay 0..30]            main window\n       snipfast --capture [--return] [--mode rect|window|free|full|video] [--delay 0..30]\n       snipfast --daemon                                                       tray and global hotkey (Linux)\n       snipfast --settings                                                     main window with Settings open\n       snipfast --help | --version";

#[derive(Clone, Copy, Debug, PartialEq, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    Rect,
    Window,
    Free,
    Full,
    /// Screen recording (Linux): drag an area or press Full, then Start.
    Video,
}

impl Mode {
    /// Fixed strings, used to build child-process args (never `sh -c`).
    pub fn as_str(self) -> &'static str {
        match self {
            Mode::Rect => "rect",
            Mode::Window => "window",
            Mode::Free => "free",
            Mode::Full => "full",
            Mode::Video => "video",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Args {
    pub mode: Mode,
    pub delay: u32,
    /// `--return`: Esc in the overlay brings the main window back (set by the main window's own child).
    pub ret: bool,
}

#[derive(Debug, PartialEq)]
pub enum Cmd {
    Home(Args),
    Capture(Args),
    /// `--daemon`: resident process with a tray icon and a global hotkey (Linux).
    Daemon,
    /// `--settings`: the main window with the Settings card open.
    Settings,
    Help,
    Version,
}

/// Hand-parsed. `--capture` -> Capture, otherwise the main window (Home). `--return` needs `--capture`, in either order.
pub fn parse_args(mut args: impl Iterator<Item = String>) -> Result<Cmd, String> {
    let mut a = Args {
        mode: Mode::Rect,
        delay: 0,
        ret: false,
    };
    let (mut capture, mut daemon, mut settings, mut n) = (false, false, false, 0);
    while let Some(arg) = args.next() {
        n += 1;
        match arg.as_str() {
            "--capture" => capture = true,
            "--daemon" => daemon = true,
            "--settings" => settings = true,
            "--return" => a.ret = true,
            "--help" | "-h" => return Ok(Cmd::Help),
            "--version" | "-V" => return Ok(Cmd::Version),
            "--mode" => {
                let v = args
                    .next()
                    .ok_or("--mode needs a value (rect, window, free, full or video)")?;
                a.mode = match v.as_str() {
                    "rect" => Mode::Rect,
                    "window" => Mode::Window,
                    "free" => Mode::Free,
                    "full" => Mode::Full,
                    "video" => Mode::Video,
                    _ => {
                        return Err(format!(
                            "bad mode '{v}' (expected rect, window, free, full or video)"
                        ));
                    }
                };
            }
            "--delay" => {
                let v = args.next().ok_or("--delay needs a value (0..30 seconds)")?;
                a.delay = v
                    .parse::<u32>()
                    .ok()
                    .filter(|n| *n <= 30)
                    .ok_or_else(|| format!("bad delay '{v}' (expected 0..30 seconds)"))?;
            }
            _ => return Err(format!("unknown argument '{arg}'")),
        }
    }
    if daemon {
        return if n == 1 {
            Ok(Cmd::Daemon)
        } else {
            Err("--daemon takes no other arguments".into())
        };
    }
    if settings {
        return if n == 1 {
            Ok(Cmd::Settings)
        } else {
            Err("--settings takes no other arguments".into())
        };
    }
    match (capture, a.ret) {
        (false, true) => Err("--return requires --capture".into()),
        (false, false) => Ok(Cmd::Home(a)),
        (true, _) => Ok(Cmd::Capture(a)),
    }
}

/// Window snips on Wayland go through GNOME's own screenshot tool, which puts the PNG on the clipboard history
/// path. So with `clipboard_history = false` (also the invalid-config default) Window is not offered there.
fn window_ok(clipboard_history: bool, wayland: bool) -> bool {
    clipboard_history || !wayland
}

pub fn window_allowed(cfg: &config::Config) -> bool {
    window_ok(cfg.clipboard_history, platform::wayland())
}

const NO_VIDEO: &str = "Video recording is coming soon on Windows";

/// Video runs as an X11 client (XWayland on a Wayland session): only X11 windows can be placed, stay on top and be
/// click-through on GNOME. The recording itself still uses the portal on Wayland.
#[cfg(target_os = "linux")]
const NO_XWAYLAND: &str = "Video recording needs XWayland (DISPLAY is not set)";

const WINDOW_REFUSED: &str = "window mode on Wayland uses GNOME's screenshot tool, which keeps clipboard history; it is off because clipboard_history = false";

/// Args for the child process. Only fixed strings and digits (never a shell, S12).
pub fn child_args(capture: bool, mode: Mode, delay: u32) -> Vec<String> {
    let (mode, delay) = (mode.as_str().to_string(), delay.to_string());
    if capture {
        ["--capture", "--mode", &mode, "--delay", &delay, "--return"]
            .map(String::from)
            .to_vec()
    } else {
        ["--mode", &mode, "--delay", &delay]
            .map(String::from)
            .to_vec()
    }
}

/// Args for the overlay's photo/video switch: a fresh capture in `mode`. No delay (it already ran) and `--return`
/// only when this capture had it, so Esc goes back to where it would have.
pub fn switch_args(mode: Mode, ret: bool) -> Vec<String> {
    let mut v: Vec<String> = ["--capture", "--mode", mode.as_str()]
        .map(String::from)
        .to_vec();
    if ret {
        v.push("--return".into());
    }
    v
}

/// Args for a snip the daemon starts: no `--return` (nothing to return to), no delay. Only fixed strings (S12).
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub fn daemon_args(mode: Mode) -> Vec<String> {
    ["--capture", "--mode", mode.as_str()]
        .map(String::from)
        .to_vec()
}

/// What to do with both token variables in a child: `Some` = set, `None` = remove (so a stale one is never inherited).
pub fn child_env(token: Option<&str>) -> [(&'static str, Option<String>); 2] {
    ["XDG_ACTIVATION_TOKEN", "DESKTOP_STARTUP_ID"].map(|k| (k, token.map(String::from)))
}

/// Start `snipfast <args>` as a detached child of this process.
fn spawn_self(s: app::Spawn) -> Result<(), String> {
    let exe =
        std::env::current_exe().map_err(|e| format!("Could not find the snipfast binary: {e}"))?;
    spawn_exe(&exe, s, None)
}

/// Start `exe <args>` as a detached child in its own process group (a Ctrl+C or hang-up aimed at the parent does not
/// reach it). Error text has the io error and the exe path only, never the token.
/// `daemon = Some(live)`: the caller is the daemon. The child then gets stdin null and cwd `/`, and `live` counts the
/// children that have not exited yet (incremented here, decremented by the reaper thread).
pub fn spawn_exe(
    exe: &std::path::Path,
    s: app::Spawn,
    daemon: Option<&std::sync::Arc<std::sync::atomic::AtomicUsize>>,
) -> Result<(), String> {
    use std::sync::atomic::Ordering::SeqCst;
    if !exe.is_file() {
        return Err(format!("The snipfast binary is gone: {}", exe.display())); // e.g. replaced while running ("(deleted)")
    }
    let mut cmd = std::process::Command::new(exe);
    cmd.args(&s.args);
    for (k, v) in child_env(s.token.as_deref()) {
        match v {
            Some(v) => cmd.env(k, v),
            None => cmd.env_remove(k),
        };
    }
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut cmd, 0);
    if daemon.is_some() {
        cmd.stdin(std::process::Stdio::null()).current_dir("/");
    }
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("Could not start {}: {e}", exe.display()))?;
    let live = daemon.cloned();
    if let Some(l) = &live {
        l.fetch_add(1, SeqCst);
    }
    std::thread::spawn(move || {
        let _ = child.wait(); // reaps the child while this process lingers for the clipboard
        if let Some(l) = live {
            l.fetch_sub(1, SeqCst);
        }
    });
    Ok(())
}

/// Linux: the main window also starts the tray and hotkey daemon unless one holds the lock. Fire and forget: a failure
/// only prints one fixed line, the window still opens.
#[cfg(target_os = "linux")]
fn start_daemon() {
    if daemon::running() {
        return;
    }
    let live = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0)); // Some(..) = stdin null, cwd "/"
    let s = app::Spawn {
        args: vec!["--daemon".into()],
        token: None,
    };
    let started = std::env::current_exe()
        .map_err(|e| e.to_string())
        .and_then(|exe| spawn_exe(&exe, s, Some(&live)));
    if started.is_err() {
        eprintln!("snipfast: could not start the tray daemon");
    }
}

/// Run the pending spawn, if any. On failure: stderr and an error window headed `what`; true if it failed.
fn run_spawn(spawn: Option<app::Spawn>, what: &str) -> bool {
    let Some(s) = spawn else { return false };
    let Err(e) = spawn_self(s) else { return false };
    eprintln!("snipfast: {e}");
    show_error(&format!("{what}. {e}"));
    true
}

/// Nobody reads stderr. Windows: no stderr handle (Explorer, shortcut, Win+R; a script's redirect is a handle).
/// Elsewhere: not a terminal (a desktop launch sends stderr to the journal).
fn stderr_unread() -> bool {
    #[cfg(windows)]
    return platform::stderr_unread();
    #[cfg(not(windows))]
    !std::io::IsTerminal::is_terminal(&std::io::stderr())
}

/// stderr, plus an error window when nobody reads stderr (started from a shortcut).
fn report(msg: &str) {
    eprintln!("snipfast: {msg}");
    if stderr_unread() {
        show_error(msg);
    }
}

/// Tiny window with the message and OK. If it cannot open, only stderr gets the reason.
fn show_error(msg: &str) {
    let msg = msg.to_owned();
    let viewport = egui::ViewportBuilder::default()
        .with_title("SnipFast")
        .with_app_id(APP_ID)
        .with_icon(crate::brand::window_icon())
        .with_inner_size([440.0, 140.0])
        .with_resizable(false);
    let res = eframe::run_ui_native(
        "snipfast",
        eframe::NativeOptions {
            viewport,
            ..Default::default()
        },
        move |ui, _| {
            egui::CentralPanel::default().show(ui, |ui| {
                ui.label(&msg);
                ui.add_space(8.0);
                if ui.button("OK").clicked() {
                    ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
                }
            });
        },
    );
    if let Err(e) = res {
        eprintln!("snipfast: could not show the error window: {e}");
    }
}

/// Minimal orchestration (capture -> overlay/editor -> exit code).
fn run_capture(args: Args) -> ExitCode {
    if args.mode == Mode::Video && !cfg!(target_os = "linux") {
        report(NO_VIDEO);
        return ExitCode::from(EXIT_USAGE);
    }
    let cfg = config::load();
    if args.mode == Mode::Window && !window_allowed(&cfg) {
        report(WINDOW_REFUSED);
        return ExitCode::from(EXIT_USAGE);
    }
    #[cfg(target_os = "linux")]
    if args.mode == Mode::Video && std::env::var_os("DISPLAY").is_none() {
        report(NO_XWAYLAND);
        return ExitCode::from(EXIT_CAPTURE);
    }
    if args.ret {
        // The main window that started us is still closing: keep it and its animation out of the shot.
        std::thread::sleep(std::time::Duration::from_millis(300));
    }
    if args.delay > 0 {
        std::thread::sleep(std::time::Duration::from_secs(args.delay.into()));
    }
    let shot = match platform::capture_desktop(args.mode == Mode::Window) {
        Ok(s) => s,
        Err(platform::CaptureError::Cancelled) => {
            if args.ret {
                // No window to ask for a token; a failed respawn only reaches stderr.
                if let Err(e) = spawn_self(app::Spawn {
                    args: child_args(false, args.mode, args.delay),
                    token: None,
                }) {
                    eprintln!("snipfast: {e}");
                }
            }
            return ExitCode::from(EXIT_CANCELLED);
        }
        Err(platform::CaptureError::Denied) => {
            #[cfg(target_os = "linux")]
            if perm::after_denied() {
                // A new process, so no second window system start in this one. The card is closing: keep it out of the shot.
                std::thread::sleep(std::time::Duration::from_millis(300));
                let again = app::Spawn {
                    args: switch_args(args.mode, args.ret),
                    token: None,
                };
                if let Err(e) = spawn_self(again) {
                    report(&e);
                }
            }
            #[cfg(not(target_os = "linux"))]
            report(platform::DENIED);
            return ExitCode::from(EXIT_CAPTURE);
        }
        Err(platform::CaptureError::Failed(msg)) => {
            report(&msg);
            return ExitCode::from(EXIT_CAPTURE);
        }
    };

    // Outside run_native, so a Linux copy keeps being served after the window and App are gone (R1).
    let mut clip = clip::Clip::default();
    let mut out = app::Outcome {
        exit: EXIT_CANCELLED,
        spawn: None,
    };
    // Full, and Window where the platform cannot list windows (Wayland: the returned image is already the window).
    let direct = match args.mode {
        Mode::Full => Some(shot::full_rect(&shot)),
        Mode::Window if shot.windows.is_none() => Some(shot::MonRect {
            x: 0,
            y: 0,
            w: shot.image.width(),
            h: shot.image.height(),
        }),
        _ => None,
    };
    let (app, viewport) = if let Some(rect) = direct {
        // Moves the image out of `shot` for a whole-desktop rect; the rest of `shot` is freed here either way, so
        // the whole-desktop image is not held through the editor or the clipboard linger.
        let img = shot::take_full(shot, &rect).filter(|i| shot::fits(i.width(), i.height()));
        let Some(img) = img else {
            report("Capture returned an empty or too large image (limit 8192 px).");
            return ExitCode::from(EXIT_CAPTURE);
        };
        let vp = egui::ViewportBuilder::default()
            .with_title("SnipFast")
            .with_app_id(APP_ID)
            .with_icon(crate::brand::window_icon())
            .with_inner_size([900.0, 600.0]);
        (app::App::editor(img, args, &cfg, &mut out, &mut clip), vp)
    } else {
        (
            app::App::overlay(shot, args, &cfg, &mut out, &mut clip),
            if args.mode == Mode::Video {
                overlay::viewport_video(0)
            } else {
                overlay::viewport(0)
            },
        )
    };
    // No persistence: eframe's `persistence` feature is off, so nothing is written.
    #[allow(unused_mut)]
    let mut opts = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };
    #[cfg(target_os = "linux")]
    if args.mode == Mode::Video {
        opts.event_loop_builder = Some(Box::new(|b| {
            use winit::platform::x11::EventLoopBuilderExtX11;
            b.with_x11();
        }));
    }
    let theme = cfg.theme;
    let res = eframe::run_native(
        "snipfast",
        opts,
        Box::new(|cc| {
            ui::install(&cc.egui_ctx);
            ui::set_theme_pref(&cc.egui_ctx, theme.egui());
            Ok(Box::new(app))
        }),
    );
    if let Err(e) = &res {
        eprintln!("snipfast: could not start the window: {e}"); // before the linger, which can block for a long time
    }
    if res.is_ok() {
        // Exit 1 here means Esc in the overlay, so the spawn is the main window; the editor reached means `+ New`.
        let what = if out.exit == EXIT_DONE {
            "Could not start the snip"
        } else {
            "Could not open the main window"
        };
        run_spawn(out.spawn.take(), what); // before the linger, which can block for a long time; the editor still exits 0 if it failed
    }
    clip.wait_exit(cfg.clipboard_linger_max_mins);
    if res.is_err() {
        return ExitCode::from(EXIT_UI);
    }
    ExitCode::from(out.exit)
}

/// The main window (screen-1): New starts `snipfast --capture ... --return` and this process ends. `settings`: open
/// with the Settings card (`--settings`).
fn run_home(args: Args, settings: bool) -> ExitCode {
    if args.mode == Mode::Video && !cfg!(target_os = "linux") {
        report(NO_VIDEO);
        return ExitCode::from(EXIT_USAGE);
    }
    let cfg = config::load();
    if args.mode == Mode::Window && !window_allowed(&cfg) {
        report(WINDOW_REFUSED);
        return ExitCode::from(EXIT_USAGE);
    }
    #[cfg(target_os = "linux")]
    start_daemon();
    let mut clip = clip::Clip::default();
    let mut out = app::Outcome {
        exit: EXIT_DONE,
        spawn: None,
    };
    let app = app::App::home(args, &cfg, &mut out, &mut clip, settings);
    let viewport = egui::ViewportBuilder::default()
        .with_title("SnipFast")
        .with_app_id(APP_ID)
        .with_icon(crate::brand::window_icon())
        .with_inner_size([836.0, 570.0]);
    let theme = cfg.theme;
    let res = eframe::run_native(
        "snipfast",
        eframe::NativeOptions {
            viewport,
            ..Default::default()
        },
        Box::new(|cc| {
            ui::install(&cc.egui_ctx);
            ui::set_theme_pref(&cc.egui_ctx, theme.egui());
            Ok(Box::new(app))
        }),
    );
    if let Err(e) = &res {
        eprintln!("snipfast: could not start the window: {e}");
        return ExitCode::from(EXIT_UI);
    }
    if run_spawn(out.spawn.take(), "Could not start the snip") {
        return ExitCode::from(EXIT_CAPTURE);
    }
    ExitCode::from(out.exit)
}

fn main() -> ExitCode {
    #[cfg(windows)]
    platform::startup();
    let cmd = parse_args(std::env::args().skip(1));
    // GUI paths never attach. --help/--version started from Win+R stay silent (no console to show them in).
    // Daemon only while it is the Windows stub (prints and exits); WIN-2 must drop it from this list.
    #[cfg(windows)]
    if matches!(cmd, Err(_) | Ok(Cmd::Help | Cmd::Version | Cmd::Daemon)) {
        platform::attach_console();
    }
    match cmd {
        Err(e) => {
            eprintln!("snipfast: {e}\n{USAGE}");
            #[cfg(windows)]
            if platform::stderr_unread() {
                show_error(&e); // shortcut or Win+R with bad args; with a console attached this is skipped
            }
            ExitCode::from(EXIT_USAGE)
        }
        Ok(Cmd::Help) => {
            println!("{USAGE}");
            ExitCode::from(EXIT_DONE)
        }
        Ok(Cmd::Version) => {
            println!("snipfast {}", env!("CARGO_PKG_VERSION"));
            ExitCode::from(EXIT_DONE)
        }
        Ok(Cmd::Home(args)) => run_home(args, false),
        Ok(Cmd::Settings) => run_home(
            Args {
                mode: Mode::Rect,
                delay: 0,
                ret: false,
            },
            true,
        ),
        Ok(Cmd::Capture(args)) => run_capture(args),
        #[cfg(target_os = "linux")]
        Ok(Cmd::Daemon) => daemon::run(),
        #[cfg(not(target_os = "linux"))]
        Ok(Cmd::Daemon) => {
            eprintln!("snipfast: the daemon is coming soon on Windows");
            ExitCode::from(EXIT_USAGE)
        }
    }
}

#[cfg(test)]
mod args_tests {
    use super::*;

    fn p(s: &str) -> Result<Cmd, String> {
        parse_args(s.split_whitespace().map(String::from))
    }
    fn cap(mode: Mode, delay: u32) -> Result<Cmd, String> {
        Ok(Cmd::Capture(Args {
            mode,
            delay,
            ret: false,
        }))
    }
    fn home(mode: Mode, delay: u32) -> Result<Cmd, String> {
        Ok(Cmd::Home(Args {
            mode,
            delay,
            ret: false,
        }))
    }

    #[test]
    fn args_defaults() {
        assert_eq!(p(""), home(Mode::Rect, 0));
        assert_eq!(p("--capture"), cap(Mode::Rect, 0));
    }

    #[test]
    fn args_mode_and_delay() {
        assert_eq!(p("--mode free"), home(Mode::Free, 0));
        assert_eq!(p("--mode window"), home(Mode::Window, 0));
        assert_eq!(p("--capture --mode window"), cap(Mode::Window, 0));
        assert_eq!(p("--mode free --delay 5"), home(Mode::Free, 5));
        assert_eq!(p("--capture --mode full --delay 30"), cap(Mode::Full, 30));
        assert_eq!(p("--capture --delay 0"), cap(Mode::Rect, 0));
        assert_eq!(p("--capture --mode video"), cap(Mode::Video, 0));
        assert_eq!(p("--mode video --delay 3"), home(Mode::Video, 3));
        assert!(p("--mode VIDEO").is_err());
    }

    #[test]
    fn args_return_needs_capture_in_either_order() {
        let ret = Ok(Cmd::Capture(Args {
            mode: Mode::Rect,
            delay: 0,
            ret: true,
        }));
        assert_eq!(p("--capture --return"), ret);
        assert_eq!(p("--return --capture"), ret);
        assert!(p("--return").is_err());
        assert!(p("--return --mode free").is_err());
    }

    #[test]
    fn child_args_round_trip_through_parse_args() {
        for m in [
            Mode::Rect,
            Mode::Window,
            Mode::Free,
            Mode::Full,
            Mode::Video,
        ] {
            for d in [0, 3, 5, 10, 30] {
                let ret = Ok(Cmd::Capture(Args {
                    mode: m,
                    delay: d,
                    ret: true,
                }));
                assert_eq!(parse_args(child_args(true, m, d).into_iter()), ret);
                assert_eq!(parse_args(child_args(false, m, d).into_iter()), home(m, d));
            }
        }
    }

    #[test]
    fn switch_args_keep_return_only_when_set() {
        for ret in [false, true] {
            for m in [Mode::Rect, Mode::Video] {
                assert_eq!(
                    parse_args(switch_args(m, ret).into_iter()),
                    Ok(Cmd::Capture(Args {
                        mode: m,
                        delay: 0,
                        ret
                    }))
                );
            }
        }
    }

    #[test]
    fn child_args_are_only_fixed_words_and_digits() {
        let ok = [
            "--capture",
            "--return",
            "--mode",
            "--delay",
            "rect",
            "window",
            "free",
            "full",
            "video",
        ];
        for m in [
            Mode::Rect,
            Mode::Window,
            Mode::Free,
            Mode::Full,
            Mode::Video,
        ] {
            for a in child_args(true, m, 7)
                .into_iter()
                .chain(child_args(false, m, 7))
            {
                assert!(ok.contains(&a.as_str()) || a == "7", "{a}");
            }
        }
    }

    #[test]
    fn child_env_removes_or_sets_both_variables() {
        let none = child_env(None);
        assert!(none.iter().all(|(_, v)| v.is_none()));
        let set = child_env(Some("t0k"));
        assert!(set.iter().all(|(_, v)| v.as_deref() == Some("t0k")));
        let names: Vec<_> = set.iter().map(|(k, _)| *k).collect();
        assert_eq!(names, ["XDG_ACTIVATION_TOKEN", "DESKTOP_STARTUP_ID"]);
    }

    #[test]
    fn args_daemon_only_alone() {
        assert_eq!(p("--daemon"), Ok(Cmd::Daemon));
        for bad in [
            "--daemon --capture",
            "--capture --daemon",
            "--daemon --mode full",
            "--daemon --return",
            "--mode full --daemon",
            "--daemon --daemon",
        ] {
            assert!(p(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn args_settings_only_alone() {
        assert_eq!(p("--settings"), Ok(Cmd::Settings));
        assert_eq!(p("--settings --help"), Ok(Cmd::Help));
        for bad in [
            "--settings --capture",
            "--capture --settings",
            "--settings --mode full",
            "--mode full --settings",
            "--settings --daemon",
            "--daemon --settings",
            "--settings --return",
            "--settings --delay 3",
            "--settings --settings",
        ] {
            assert!(p(bad).is_err(), "{bad}");
        }
        assert_eq!(
            p("--settings --capture"),
            Err("--settings takes no other arguments".into())
        );
        assert!(USAGE.contains("--settings"));
    }

    #[test]
    fn daemon_args_parse_as_capture_without_return() {
        for m in [
            Mode::Rect,
            Mode::Window,
            Mode::Free,
            Mode::Full,
            Mode::Video,
        ] {
            assert_eq!(parse_args(daemon_args(m).into_iter()), cap(m, 0));
            assert_eq!(daemon_args(m), ["--capture", "--mode", m.as_str()]);
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn spawn_exe_counts_live_children() {
        use std::sync::{Arc, atomic::AtomicUsize, atomic::Ordering::SeqCst};
        let live = Arc::new(AtomicUsize::new(0));
        let s = app::Spawn {
            args: vec!["0.5".into()],
            token: None,
        };
        spawn_exe(std::path::Path::new("/bin/sleep"), s, Some(&live)).unwrap();
        assert_eq!(live.load(SeqCst), 1);
        let t = std::time::Instant::now();
        while live.load(SeqCst) != 0 {
            assert!(t.elapsed().as_secs() < 3, "reaper did not decrement");
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        let gone = app::Spawn {
            args: vec![],
            token: None,
        };
        assert!(
            spawn_exe(
                std::path::Path::new("/nonexistent/snipfast"),
                gone,
                Some(&live)
            )
            .is_err()
        );
        assert_eq!(live.load(SeqCst), 0);
    }

    #[test]
    fn args_help_version() {
        assert_eq!(p("--help"), Ok(Cmd::Help));
        assert_eq!(p("--version"), Ok(Cmd::Version));
    }

    #[test]
    fn args_errors() {
        for bad in [
            "--bogus",
            "--mode",
            "--mode win",
            "--mode FULL",
            "--delay",
            "--delay 31",
            "--delay -1",
            "--delay abc",
            "--delay 1.5",
            "--delay 99999999999",
            "rect",
        ] {
            assert!(p(bad).is_err(), "{bad} should fail");
        }
    }

    #[test]
    fn args_flag_as_value_and_delay_edges() {
        assert!(p("--mode --delay 5").is_err(), "a flag is not a mode");
        assert!(p("--delay --mode free").is_err(), "a flag is not a delay");
        assert_eq!(p("--delay 030"), home(Mode::Rect, 30));
        assert!(p("--delay 31").is_err() && p("--delay ").is_err());
        assert_eq!(
            p("--delay 5 --delay 7"),
            home(Mode::Rect, 7),
            "last one wins"
        );
    }

    #[test]
    fn args_mode_as_str_roundtrip() {
        for m in [
            Mode::Rect,
            Mode::Window,
            Mode::Free,
            Mode::Full,
            Mode::Video,
        ] {
            assert_eq!(p(&format!("--mode {}", m.as_str())), home(m, 0));
        }
    }

    #[test]
    fn args_exit_codes_fixed() {
        assert_eq!(
            [EXIT_DONE, EXIT_CANCELLED, EXIT_USAGE, EXIT_CAPTURE, EXIT_UI],
            [0, 1, 2, 3, 4]
        );
    }

    #[test]
    fn window_ok_only_refused_on_wayland_without_history() {
        assert!(!window_ok(false, true));
        assert!(window_ok(true, true));
        assert!(
            window_ok(false, false),
            "X11 and Windows read no clipboard history"
        );
        assert!(window_ok(true, false));
    }
}
