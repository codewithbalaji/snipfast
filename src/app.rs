//! One root viewport, two stages: the frozen overlay, then (same window, morphed) the editor.
use crate::Args;
use crate::Mode;
use crate::clip::Clip;
use crate::config::Config;
use crate::editor::{self, EditorAction, EditorState};
use crate::home::{self, HomeState};
use crate::overlay::{self, OverlayResult, OverlayState};
use crate::shot::{MonRect, PxRect, Selection, Shot, cut, fits};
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
    /// This handoff finishes the snip as far as exit codes go (the Wayland window picker): exit 0 once spawned.
    done: bool,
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
    Overlay {
        st: Box<OverlayState>,
        shot: Shot,
    },
    Editor(Box<EditorState>),
    /// Video: the same window as the floating recording bar.
    Record(Box<crate::record::RecState>),
}

impl<'a> App<'a> {
    pub fn overlay(
        shot: Shot,
        args: Args,
        cfg: &'a Config,
        out: &'a mut Outcome,
        clip: &'a mut Clip,
    ) -> Self {
        App {
            stage: Stage::Overlay {
                st: Box::new(
                    OverlayState::new(
                        shot.monitors.clone(),
                        shot.logical.clone(),
                        args.mode,
                        crate::window_allowed(cfg),
                    )
                    .x11(args.mode == Mode::Video && cfg!(target_os = "linux")),
                ),
                shot,
            },
            cfg,
            out,
            clip,
            handoff: None,
            args,
        }
    }

    /// `snipfast` with no `--capture`: the main window. `settings` (`--settings`): the Settings card is open and the
    /// launch-time permission read is skipped.
    pub fn home(
        args: Args,
        cfg: &'a Config,
        out: &'a mut Outcome,
        clip: &'a mut Clip,
        settings: bool,
    ) -> Self {
        let mut st = HomeState::new(args.mode, args.delay, home::hint_keys(&cfg.hotkey));
        if settings {
            st.open_settings(cfg);
        } else {
            st.onboard();
        }
        App {
            stage: Stage::Home(st),
            cfg,
            out,
            clip,
            handoff: None,
            args,
        }
    }

    fn start_handoff(&mut self, frame: &eframe::Frame, args: Vec<String>, done: bool) {
        frame.request_activation_token();
        self.handoff = Some(Handoff {
            args,
            token: None,
            since: Instant::now(),
            done,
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

/// `snipfast: selection 400x300 pt -> 500x375 px` (R9). pt = px / ppp.
fn selection_line(w: u32, h: u32, ppp: f32) -> String {
    format!(
        "snipfast: selection {}x{} pt -> {w}x{h} px",
        (w as f32 / ppp).round(),
        (h as f32 / ppp).round()
    )
}

/// What the app does with one pass's overlay result (all viewports collapsed to one).
enum Act {
    None,
    Close,
    /// `done`: this handoff finishes the snip as far as exit codes go (exit 0), the Wayland window picker.
    Handoff {
        args: Vec<String>,
        done: bool,
    },
    Cut {
        sel: Selection,
        mon: MonRect,
        ppp: f32,
    },
    /// Video mode: an area (or a whole monitor) to record. `rect` is in image px, `mon` is the monitor it is on.
    Record {
        rect: PxRect,
        mon: MonRect,
    },
}

/// While a handoff is pending nothing counts, whichever viewport it came from. Esc with `--return` goes back
/// to the main window with the toolbar's current mode.
fn route(r: OverlayResult, handing_off: bool, ret: bool, mode: Mode, delay: u32) -> Act {
    match r {
        _ if handing_off => Act::None,
        OverlayResult::None => Act::None,
        OverlayResult::WindowPortal => Act::Handoff {
            args: crate::child_args(true, Mode::Window, 0),
            done: true,
        },
        OverlayResult::Switch(m) => Act::Handoff {
            args: crate::switch_args(m, ret),
            done: false,
        },
        OverlayResult::Cancel if ret => Act::Handoff {
            args: crate::child_args(false, mode, delay),
            done: false,
        },
        OverlayResult::Cancel => Act::Close,
        OverlayResult::Done { sel, mon, .. } if mode == Mode::Video => match sel {
            Selection::Rect(rect) => Act::Record { rect, mon },
            Selection::Full => Act::Record {
                rect: PxRect {
                    x: mon.x,
                    y: mon.y,
                    w: mon.w,
                    h: mon.h,
                },
                mon,
            },
            Selection::Free(_) => Act::None,
        },
        OverlayResult::Done { sel, mon, ppp } => Act::Cut { sel, mon, ppp },
    }
}

/// Overlay -> the floating recording bar (same root viewport; an X11 window on Linux): undecorated, fixed size, on top.
/// The bar sizes and places itself from its first frames (`recbar::Win`), once the fullscreen is really gone. It has no
/// minimise or maximise: the bar is the recording indicator.
fn morph_to_bar(ctx: &egui::Context) {
    ctx.all_styles_mut(|s| s.interaction.tooltip_delay = crate::recbar::NO_TIPS);
    for c in [
        VC::Fullscreen(false),
        VC::Decorations(false),
        VC::Resizable(false),
        VC::EnableButtons {
            close: true,
            minimized: false,
            maximize: false,
        },
        VC::WindowLevel(egui::WindowLevel::AlwaysOnTop),
    ] {
        ctx.send_viewport_cmd(c);
    }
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
    ctx.send_viewport_cmd(VC::Title("SnipFast".into()));
}

impl eframe::App for App<'_> {
    /// The video overlay and the bar are transparent windows (the overlay dims with alpha, the bar has rounded
    /// corners); everything else keeps eframe's default.
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        let clear = match &self.stage {
            Stage::Record(_) => true,
            Stage::Overlay { st, .. } => st.mode() == Mode::Video,
            _ => false,
        };
        if clear {
            [0.0; 4]
        } else {
            egui::Color32::from_rgba_unmultiplied(12, 12, 12, 180).to_normalized_gamma_f32()
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        let mut start = None;
        let mut record: Option<crate::recbar::Geo> = None;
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
                if h.done {
                    self.out.exit = 0; // a failed spawn still exits 0
                }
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
                #[cfg(target_os = "linux")]
                let wayland = crate::perm::wayland_backend(frame);
                #[cfg(not(target_os = "linux"))]
                let wayland = false;
                if home::ui(st, ui, handing_off, self.cfg, wayland) {
                    start = Some((crate::child_args(true, st.mode, st.delay), false));
                }
                None
            }
            Stage::Editor(st) => {
                if editor::ui(st, ui, self.clip, self.cfg, handing_off) == EditorAction::New
                    && !handing_off
                {
                    start = Some((crate::child_args(true, st.mode, st.delay), false));
                }
                None
            }
            Stage::Record(st) => {
                if crate::record::ui(st, ui) {
                    ctx.send_viewport_cmd(VC::Close);
                }
                crate::recbar::show_border(&ctx, &st.border(), st.origin());
                self.out.exit = st.exit_code();
                None
            }
            Stage::Overlay { st, shot } => {
                // Root window = monitor 0; the others are immediate viewports shown every pass (else egui closes them).
                let mut res = overlay::ui(st, ui, shot, 0);
                for i in 1..st.count() {
                    if overlay::overlaps_earlier(st.mons(), i) {
                        continue; // mirrored monitor: a second window over the same area would hide the toolbar
                    }
                    let id = egui::ViewportId::from_hash_of(("snipfast-mon", i));
                    // Windows would otherwise give every overlay window its own taskbar button; the root window keeps one.
                    let vp = overlay::viewport(i).with_taskbar(false);
                    let r = ctx.show_viewport_immediate(id, vp, |ui, _| {
                        if handing_off {
                            ui.disable();
                        }
                        if !handing_off && ui.input(|inp| inp.viewport().close_requested()) {
                            // Alt+F4 on another monitor ends the snip like Close does.
                            ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, VC::Close);
                        }
                        overlay::ui(st, ui, shot, i)
                    });
                    if matches!(res, OverlayResult::None) {
                        res = r;
                    }
                }
                match route(res, handing_off, args.ret, st.mode(), args.delay) {
                    Act::None => None,
                    Act::Close => {
                        ctx.send_viewport_cmd(VC::Close);
                        None
                    }
                    Act::Handoff { args, done } => {
                        start = Some((args, done));
                        None
                    }
                    Act::Record { rect, mon } => {
                        record = Some(crate::recbar::Geo::for_overlay(
                            rect,
                            mon,
                            st.mons(),
                            shot.origin,
                        ));
                        None
                    }
                    Act::Cut { sel, mon, ppp } => {
                        let img = cut(shot, &mon, &sel).filter(|i| {
                            let ok = fits(i.width(), i.height());
                            if !ok {
                                eprintln!(
                                    "snipfast: selection larger than 8192 px; pick a smaller area"
                                );
                            }
                            ok
                        });
                        if img.is_none() {
                            st.reset(); // degenerate or too big: stay in the overlay
                        }
                        img.map(|i| (i, st.mode(), ppp))
                    }
                }
            }
        };
        if let Some((args, done)) = start {
            self.start_handoff(frame, args, done);
        }
        if let Some(geo) = record {
            // Free the desktop image and the overlay textures first (the bar needs neither).
            self.stage = Stage::Home(HomeState::new(args.mode, args.delay, Vec::new()));
            morph_to_bar(&ctx);
            // An area recording keeps the bar out of the capture (its shadow and corners would leak into the edge of the
            // video); a whole-screen recording shows the pill in the video on purpose, as on Linux.
            #[cfg(windows)]
            if !geo.full {
                crate::platform::hide_frame(&*frame);
            }
            let mut bar = crate::record::RecState::new(geo, self.cfg.record_cursor);
            bar.probe_cursor();
            self.stage = Stage::Record(Box::new(bar));
        }
        if let Some((img, mode, ppp)) = next {
            eprintln!("{}", selection_line(img.width(), img.height(), ppp));
            self.out.exit = 0;
            // Free the desktop image (and overlay textures) before the editor allocates its own copies.
            self.stage = Stage::Home(HomeState::new(args.mode, args.delay, Vec::new()));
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
            "snipfast: selection 400x300 pt -> 500x375 px"
        );
        assert_eq!(
            selection_line(101, 50, 1.0),
            "snipfast: selection 101x50 pt -> 101x50 px"
        );
    }

    fn done() -> OverlayResult {
        OverlayResult::Done {
            sel: Selection::Full,
            mon: MonRect {
                x: 0,
                y: 0,
                w: 10,
                h: 10,
            },
            ppp: 1.0,
        }
    }

    #[test]
    fn route_truth_table() {
        let r = |res, hand, ret| route(res, hand, ret, Mode::Free, 3);
        // Handoff pending: every result is ignored, whichever viewport sent it.
        for ret in [false, true] {
            assert!(matches!(r(done(), true, ret), Act::None));
            assert!(matches!(r(OverlayResult::Cancel, true, ret), Act::None));
            assert!(matches!(r(OverlayResult::None, true, ret), Act::None));
        }
        assert!(matches!(r(OverlayResult::None, false, true), Act::None));
        assert!(matches!(r(OverlayResult::Cancel, false, false), Act::Close));
        let Act::Handoff { args, done: d } = r(OverlayResult::Cancel, false, true) else {
            panic!("no handoff")
        };
        assert_eq!(
            args,
            crate::child_args(false, Mode::Free, 3),
            "main window, toolbar mode"
        );
        assert!(!d, "exit stays 1");
        for ret in [false, true] {
            let Act::Handoff { args, done: d } = r(OverlayResult::WindowPortal, false, ret) else {
                panic!("no handoff")
            };
            assert_eq!(args, crate::child_args(true, Mode::Window, 0));
            assert!(d, "exit 0");
            assert!(matches!(
                r(OverlayResult::WindowPortal, true, ret),
                Act::None
            ));
        }
        assert!(matches!(r(done(), false, false), Act::Cut { .. }));
        assert!(matches!(r(done(), false, true), Act::Cut { .. }));
        // The photo/video toggle starts a fresh capture; --return only when this one had it.
        for ret in [false, true] {
            let Act::Handoff { args, done: d } = r(OverlayResult::Switch(Mode::Video), false, ret)
            else {
                panic!("no handoff")
            };
            assert_eq!(args, crate::switch_args(Mode::Video, ret));
            assert!(!d, "exit stays 1");
            assert!(matches!(
                r(OverlayResult::Switch(Mode::Video), true, ret),
                Act::None
            ));
        }
    }

    #[test]
    fn route_video_records() {
        let r = |res, hand| route(res, hand, false, Mode::Video, 0);
        let mon = MonRect {
            x: 10,
            y: 20,
            w: 300,
            h: 200,
        };
        // Full (the toolbar button) records the whole monitor it carries.
        let full = OverlayResult::Done {
            sel: Selection::Full,
            mon,
            ppp: 1.0,
        };
        let Act::Record { rect, mon: m } = r(full, false) else {
            panic!("not a recording")
        };
        assert_eq!((rect.x, rect.y, rect.w, rect.h), (10, 20, 300, 200));
        assert_eq!(m, mon);
        let drag = OverlayResult::Done {
            sel: Selection::Rect(PxRect {
                x: 50,
                y: 60,
                w: 100,
                h: 80,
            }),
            mon,
            ppp: 1.0,
        };
        let Act::Record { rect, .. } = r(drag, false) else {
            panic!("not a recording")
        };
        assert_eq!((rect.x, rect.y, rect.w, rect.h), (50, 60, 100, 80));
        assert!(matches!(r(done(), true), Act::None), "handoff pending");
        // A polygon has no meaning for a recording.
        let free = OverlayResult::Done {
            sel: Selection::Free(vec![]),
            mon,
            ppp: 1.0,
        };
        assert!(matches!(r(free, false), Act::None));
        // Other modes still cut.
        assert!(matches!(
            route(done(), false, false, Mode::Rect, 0),
            Act::Cut { .. }
        ));
    }
}
