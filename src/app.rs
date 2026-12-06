//! One root viewport, two stages: the frozen overlay, then (same window, morphed) the editor.
use crate::Args;
use crate::clip::Clip;
use crate::config::Config;
use crate::editor::{self, EditorAction, EditorState};
use crate::home::{self, HomeState};
use crate::overlay::{self, OverlayResult, OverlayState};
use crate::shot::{MonRect, Shot, cut};
use eframe::egui::{self, ViewportCommand as VC};
use std::time::{Duration, Instant};

/// Exit code the process ends with. Starts at 1 (cancel) and becomes 0 once the editor is reached (R2).
/// `spawn`: a new snip to start after the window is gone (`main` runs it, before the clipboard linger).
pub struct Outcome {
    pub exit: u8,
    pub spawn: Option<Spawn>,
}

/// No `Debug` derive on purpose: `token` is an activation token and must never reach a log (sentinel 3).
pub struct Spawn {
    pub args: Vec<String>,
    pub token: Option<String>,
}

/// New was pressed: ask the compositor for an activation token, wait for it (briefly), then close and let `main` spawn.
struct Handoff {
    args: Vec<String>,
    token: Option<String>,
    since: Instant,
}

/// Token arrived, or 500 ms passed without one, or the platform has no token at all.
fn handoff_ready(got_token: bool, waited: Duration, linux: bool) -> bool {
    got_token || waited > Duration::from_millis(500) || !linux
}

pub struct App<'a> {
    stage: Stage,
    cfg: &'a Config,
    out: &'a mut Outcome,
    clip: &'a mut Clip,
    handoff: Option<Handoff>,
    args: Args,
}

enum Stage {
    Home(HomeState),
    // The Shot lives only here, so it is freed when the editor takes over.
    Overlay { st: OverlayState, shot: Shot },
    Editor(Box<EditorState>),
}

impl<'a> App<'a> {
    pub fn overlay(
        shot: Shot,
        mon: MonRect,
        args: Args,
        cfg: &'a Config,
        out: &'a mut Outcome,
        clip: &'a mut Clip,
    ) -> Self {
        App {
            stage: Stage::Overlay {
                st: OverlayState::new(mon, args.mode),
                shot,
            },
            cfg,
            out,
            clip,
            handoff: None,
            args,
        }
    }

    /// `snip` with no `--capture`: the main window.
    pub fn home(args: Args, cfg: &'a Config, out: &'a mut Outcome, clip: &'a mut Clip) -> Self {
        App {
            stage: Stage::Home(HomeState {
                mode: args.mode,
                delay: args.delay,
            }),
            cfg,
            out,
            clip,
            handoff: None,
            args,
        }
    }

    fn start_handoff(&mut self, frame: &eframe::Frame, args: Vec<String>) {
        frame.request_activation_token();
        self.handoff = Some(Handoff {
            args,
            token: None,
            since: Instant::now(),
        });
    }

    /// `--mode full`: no overlay, the editor opens directly (R7).
    pub fn editor(
        img: image::RgbaImage,
        args: Args,
        cfg: &'a Config,
        out: &'a mut Outcome,
        clip: &'a mut Clip,
    ) -> Self {
        out.exit = 0;
        let st = EditorState::new(img, cfg, clip, args.mode, args.delay);
        App {
            stage: Stage::Editor(Box::new(st)),
            cfg,
            out,
            clip,
            handoff: None,
            args,
        }
    }
}

/// `snip: selection 400x300 pt -> 500x375 px` (R9). pt = px / ppp.
fn selection_line(w: u32, h: u32, ppp: f32) -> String {
    format!(
        "snip: selection {}x{} pt -> {w}x{h} px",
        (w as f32 / ppp).round(),
        (h as f32 / ppp).round()
    )
}

/// Overlay -> editor change of the same root viewport (order proven by the spike).
fn morph_to_editor(ctx: &egui::Context, st: &mut EditorState) {
    for c in [
        VC::Fullscreen(false),
        VC::Decorations(true),
        VC::WindowLevel(egui::WindowLevel::Normal),
        VC::Resizable(true),
    ] {
        ctx.send_viewport_cmd(c);
    }
    st.overlay = Some(ctx.input(|i| i.content_rect().size()));
    editor::fit_window(ctx, st);
    ctx.send_viewport_cmd(VC::Title("Snip".into()));
}

impl eframe::App for App<'_> {
    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        let mut start = None;
        if let Some(h) = &mut self.handoff {
            // Pending handoff: nothing the user does counts any more; close as soon as the token (or the deadline) is in.
            ui.disable();
            h.token = h.token.take().or_else(|| frame.take_activation_token());
            if self.out.spawn.is_none()
                && handoff_ready(
                    h.token.is_some(),
                    h.since.elapsed(),
                    cfg!(target_os = "linux"),
                )
            {
                self.out.spawn = Some(Spawn {
                    args: std::mem::take(&mut h.args),
                    token: h.token.take(),
                });
                ctx.send_viewport_cmd(VC::Close);
            }
            ctx.request_repaint_after(Duration::from_millis(50));
        }
        let handing_off = self.handoff.is_some();
        let args = self.args;
        let next = match &mut self.stage {
            Stage::Home(st) => {
                if home::ui(st, ui, handing_off) {
                    start = Some(crate::child_args(true, st.mode, st.delay));
                }
                None
            }
            Stage::Editor(st) => {
                if editor::ui(st, ui, self.clip, self.cfg, handing_off) == EditorAction::New
                    && !handing_off
                {
                    start = Some(crate::child_args(true, st.mode, st.delay));
                }
                None
            }
            Stage::Overlay { st, shot } => match overlay::ui(st, ui, shot) {
                OverlayResult::Cancel if !handing_off => {
                    if args.ret {
                        // Esc after New: back to the main window, with the mode the toolbar has now (exit stays 1).
                        start = Some(crate::child_args(false, st.mode(), args.delay));
                    } else {
                        ctx.send_viewport_cmd(VC::Close);
                    }
                    None
                }
                OverlayResult::None | OverlayResult::Cancel | OverlayResult::Done(_)
                    if handing_off =>
                {
                    None
                }
                OverlayResult::None | OverlayResult::Cancel => None,
                OverlayResult::Done(sel) => {
                    let img = cut(shot, &st.mon(), &sel);
                    if img.is_none() {
                        st.reset(); // degenerate selection: stay in the overlay
                    }
                    img.map(|i| (i, st.mode()))
                }
            },
        };
        if let Some(args) = start {
            self.start_handoff(frame, args);
        }
        if let Some((img, mode)) = next {
            eprintln!(
                "{}",
                selection_line(img.width(), img.height(), ctx.pixels_per_point())
            );
            self.out.exit = 0;
            let mut st = EditorState::new(img, self.cfg, self.clip, mode, args.delay);
            morph_to_editor(&ctx, &mut st);
            self.stage = Stage::Editor(Box::new(st));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn handoff_ready_truth_table() {
        let ms = Duration::from_millis;
        assert!(handoff_ready(true, ms(0), true), "token in");
        assert!(!handoff_ready(false, ms(100), true), "still waiting");
        assert!(
            !handoff_ready(false, ms(500), true),
            "exactly 500 ms is not past the deadline"
        );
        assert!(handoff_ready(false, ms(501), true), "deadline passed");
        assert!(
            handoff_ready(false, ms(0), false),
            "no token off Linux, no wait"
        );
    }

    #[test]
    fn selection_line_converts_px_to_pt() {
        assert_eq!(
            selection_line(500, 375, 1.25),
            "snip: selection 400x300 pt -> 500x375 px"
        );
        assert_eq!(
            selection_line(101, 50, 1.0),
            "snip: selection 101x50 pt -> 101x50 px"
        );
    }
}
