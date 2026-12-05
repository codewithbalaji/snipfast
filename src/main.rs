mod app;
mod clip;
mod config;
mod editor;
mod export;
mod overlay;
mod platform;
mod shot;

use eframe::egui;
use std::io::IsTerminal;
use std::process::ExitCode;

/// Exit codes (plan section 6).
pub const EXIT_DONE: u8 = 0; // editor reached and closed, help, version
pub const EXIT_CANCELLED: u8 = 1; // Esc, close in the overlay, or portal Cancelled
pub const EXIT_USAGE: u8 = 2; // bad args
pub const EXIT_CAPTURE: u8 = 3; // capture failed
pub const EXIT_UI: u8 = 4; // UI failed to start

const USAGE: &str = "usage: snip [--capture] [--mode rect|free|full] [--delay 0..30]\n       snip --help | --version";

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Mode {
    Rect,
    Free,
    Full,
}

impl Mode {
    /// Fixed strings, used to build child-process args (never `sh -c`).
    pub fn as_str(self) -> &'static str {
        match self {
            Mode::Rect => "rect",
            Mode::Free => "free",
            Mode::Full => "full",
        }
    }
}

#[derive(Debug, PartialEq)]
pub struct Args {
    pub mode: Mode,
    pub delay: u32,
}

#[derive(Debug, PartialEq)]
pub enum Cmd {
    Capture(Args),
    Help,
    Version,
}

/// Hand-parsed. No args or `--capture` -> Capture(Rect, 0).
pub fn parse_args(mut args: impl Iterator<Item = String>) -> Result<Cmd, String> {
    let mut a = Args { mode: Mode::Rect, delay: 0 };
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--capture" => {}
            "--help" | "-h" => return Ok(Cmd::Help),
            "--version" | "-V" => return Ok(Cmd::Version),
            "--mode" => {
                let v = args.next().ok_or("--mode needs a value (rect, free or full)")?;
                a.mode = match v.as_str() {
                    "rect" => Mode::Rect,
                    "free" => Mode::Free,
                    "full" => Mode::Full,
                    _ => return Err(format!("bad mode '{v}' (expected rect, free or full)")),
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
    Ok(Cmd::Capture(a))
}

/// Tiny window with the message and OK. If it cannot open, only stderr gets the reason.
fn show_error(msg: &str) {
    let msg = msg.to_owned();
    let viewport = egui::ViewportBuilder::default().with_title("Snip").with_inner_size([440.0, 140.0]).with_resizable(false);
    let res = eframe::run_ui_native("snip", eframe::NativeOptions { viewport, ..Default::default() }, move |ui, _| {
        egui::CentralPanel::default().show(ui, |ui| {
            ui.label(&msg);
            ui.add_space(8.0);
            if ui.button("OK").clicked() {
                ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
            }
        });
    });
    if let Err(e) = res {
        eprintln!("snip: could not show the error window: {e}");
    }
}

/// Minimal orchestration (capture -> overlay/editor -> exit code).
fn run_capture(args: Args) -> ExitCode {
    let cfg = config::load();
    if args.delay > 0 {
        std::thread::sleep(std::time::Duration::from_secs(args.delay.into()));
    }
    let shot = match platform::capture_desktop() {
        Ok(s) => s,
        Err(platform::CaptureError::Cancelled) => return ExitCode::from(EXIT_CANCELLED),
        Err(platform::CaptureError::Failed(msg)) => {
            eprintln!("snip: {msg}");
            if !std::io::stderr().is_terminal() {
                show_error(&msg); // started from a shortcut: nobody reads stderr
            }
            return ExitCode::from(EXIT_CAPTURE);
        }
    };
    if shot.monitors.len() > 1 {
        eprintln!("snip: warning: {} monitors; only the first one is shown (multi-monitor comes later)", shot.monitors.len());
    }
    let mon = shot
        .monitors
        .first()
        .copied()
        .unwrap_or(shot::MonRect { x: 0, y: 0, w: shot.image.width(), h: shot.image.height() });

    // Outside run_native, so a Linux copy keeps being served after the window and App are gone (R1).
    let mut clip = clip::Clip::default();
    let mut out = app::Outcome { exit: EXIT_CANCELLED };
    let (app, viewport) = if args.mode == Mode::Full {
        let Some(img) = shot::cut(&shot, &mon, &shot::Selection::Full) else {
            eprintln!("snip: capture returned an empty monitor area");
            return ExitCode::from(EXIT_CAPTURE);
        };
        drop(shot); // the whole-desktop image is not needed through the clipboard linger
        let vp = egui::ViewportBuilder::default().with_title("Snip").with_inner_size([900.0, 600.0]);
        (app::App::editor(img, &cfg, &mut out, &mut clip), vp)
    } else {
        let vp = egui::ViewportBuilder::default()
            .with_title("Snip")
            .with_decorations(false)
            .with_monitor(0)
            .with_window_level(egui::WindowLevel::AlwaysOnTop);
        (app::App::overlay(shot, mon, args.mode, &cfg, &mut out, &mut clip), vp)
    };
    // No persistence: eframe's `persistence` feature is off, so nothing is written.
    let opts = eframe::NativeOptions { viewport, ..Default::default() };
    let res = eframe::run_native("snip", opts, Box::new(|_cc| Ok(Box::new(app))));
    if let Err(e) = &res {
        eprintln!("snip: could not start the window: {e}"); // before the linger, which can block for a long time
    }
    clip.wait_exit(cfg.clipboard_linger_max_mins);
    if res.is_err() {
        return ExitCode::from(EXIT_UI);
    }
    ExitCode::from(out.exit)
}

fn main() -> ExitCode {
    match parse_args(std::env::args().skip(1)) {
        Err(e) => {
            eprintln!("snip: {e}\n{USAGE}");
            ExitCode::from(EXIT_USAGE)
        }
        Ok(Cmd::Help) => {
            println!("{USAGE}");
            ExitCode::from(EXIT_DONE)
        }
        Ok(Cmd::Version) => {
            println!("snip {}", env!("CARGO_PKG_VERSION"));
            ExitCode::from(EXIT_DONE)
        }
        Ok(Cmd::Capture(args)) => run_capture(args),
    }
}

#[cfg(test)]
mod args_tests {
    use super::*;

    fn p(s: &str) -> Result<Cmd, String> {
        parse_args(s.split_whitespace().map(String::from))
    }
    fn cap(mode: Mode, delay: u32) -> Result<Cmd, String> {
        Ok(Cmd::Capture(Args { mode, delay }))
    }

    #[test]
    fn args_defaults() {
        assert_eq!(p(""), cap(Mode::Rect, 0));
        assert_eq!(p("--capture"), cap(Mode::Rect, 0));
    }

    #[test]
    fn args_mode_and_delay() {
        assert_eq!(p("--mode free"), cap(Mode::Free, 0));
        assert_eq!(p("--capture --mode full --delay 30"), cap(Mode::Full, 30));
        assert_eq!(p("--delay 0"), cap(Mode::Rect, 0));
    }

    #[test]
    fn args_help_version() {
        assert_eq!(p("--help"), Ok(Cmd::Help));
        assert_eq!(p("--version"), Ok(Cmd::Version));
    }

    #[test]
    fn args_errors() {
        for bad in [
            "--bogus", "--mode", "--mode window", "--mode FULL", "--delay", "--delay 31",
            "--delay -1", "--delay abc", "--delay 1.5", "--delay 99999999999", "rect",
        ] {
            assert!(p(bad).is_err(), "{bad} should fail");
        }
    }

    #[test]
    fn args_mode_as_str_roundtrip() {
        for m in [Mode::Rect, Mode::Free, Mode::Full] {
            assert_eq!(p(&format!("--mode {}", m.as_str())), cap(m, 0));
        }
    }

    #[test]
    fn args_exit_codes_fixed() {
        assert_eq!([EXIT_DONE, EXIT_CANCELLED, EXIT_USAGE, EXIT_CAPTURE, EXIT_UI], [0, 1, 2, 3, 4]);
    }
}
