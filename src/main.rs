// TODO(step 10): remove once main orchestration uses everything declared here.
#![allow(dead_code)]

mod config;
mod export;
mod overlay;
mod platform;
mod shot;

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

// Stub: orchestration (capture, UI, clipboard wait) is added in builder step 10.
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
        Ok(Cmd::Capture(args)) => {
            let cfg = config::load();
            eprintln!("snip: {args:?} {cfg:?} (capture not implemented yet)");
            ExitCode::from(EXIT_DONE)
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
