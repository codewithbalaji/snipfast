//! M1 editor: a preview of the snip with Copy, Save and a discard prompt.
mod ops;
mod render;
use crate::clip::Clip;
use crate::config::Config;
use crate::export;
use eframe::egui::{self, Event, Id, Key, Modifiers, Rect, Vec2, ViewportCommand as VC};
use image::RgbaImage;
use ops::Doc;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, TryRecvError};
use std::time::{Duration, Instant};

pub struct EditorState {
    doc: Doc,
    /// `render(&doc)` at `rendered_rev`; the only source of pixels (see `fresh`).
    rendered: RgbaImage,
    rendered_rev: Option<u64>,
    tex: Option<egui::TextureHandle>,
    /// (rev, history flag) of the last copy that was started. None after a failed serving thread.
    copied: Option<(u64, bool)>,
    /// Debounce for the idle re-copy only: the rev an automatic copy was last tried for.
    copy_tried_rev: Option<u64>,
    saved_rev: Option<u64>,
    discard_confirmed: bool,
    confirm_close: bool,
    status: String,
    save_rx: Option<mpsc::Receiver<Option<PathBuf>>>,
    /// Window size we asked for (points). None until `fit_window` ran.
    target: Option<Vec2>,
    resent: bool,
    /// Overlay window size (points) when we morphed from it; None for `--mode full`. See `should_resend`.
    pub overlay: Option<Vec2>,
    /// First `ui()` frame, for the 1 s monitor-size wait (not window creation, which can be slow).
    started: Option<Instant>,
}

/// What a close request (Alt+F4, window X) should do.
#[derive(Debug, PartialEq)]
enum CloseAction {
    Allow,
    Prompt,
    Block,
}

fn close_action(st: &EditorState, handing_off: bool) -> CloseAction {
    if handing_off {
        CloseAction::Allow // New was pressed and the flush already ran; nothing may keep this window open
    } else if st.save_rx.is_some() {
        CloseAction::Block // closing now would drop the save silently
    } else if st.needs_discard_prompt() {
        CloseAction::Prompt
    } else {
        CloseAction::Allow
    }
}

/// P3b one-shot: the window is not fullscreen, is neither at the target size nor still at the overlay size (the
/// window manager has not acted yet, X11 reports the desired state at once), so something else resized it.
fn should_resend(resent: bool, target: Option<Vec2>, fullscreen: Option<bool>, size: Vec2, overlay: Option<Vec2>) -> bool {
    let differs = |a: Vec2| (size.x - a.x).abs() > 20.0 || (size.y - a.y).abs() > 20.0;
    let (false, Some(t), Some(false)) = (resent, target, fullscreen) else { return false };
    differs(t) && overlay.is_none_or(differs)
}

/// Idle re-copy after an edit: automatic copies need `auto_copy`, a clipboard we still own (else we would overwrite
/// something the user copied elsewhere), a rev not yet tried (a failed copy is not retried forever) and 1 s without edits.
fn idle_copy_due(auto: bool, owns: bool, tried: Option<u64>, rev: u64, idle: Duration) -> bool {
    auto && owns && tried != Some(rev) && idle >= Duration::from_secs(1)
}

/// Copy owed at close or New: None = nothing to do, Some(history flag) = copy now with that flag.
/// Like the idle copy it only runs while we own the clipboard. A rev not yet copied is copied with the user's
/// history setting; an idle copy of the current rev (history excluded) is copied once more when history is wanted.
fn flush_copy(auto: bool, hist: bool, rev: u64, copied: Option<(u64, bool)>, owns: bool) -> Option<bool> {
    if !auto || !owns {
        return None;
    }
    match copied {
        Some((r, h)) if r == rev => (hist && !h).then_some(true),
        _ => Some(hist),
    }
}

impl EditorState {
    pub fn new(img: RgbaImage, cfg: &Config, clip: &mut Clip) -> Self {
        let mut st = EditorState {
            rendered: img.clone(),
            rendered_rev: Some(0),
            doc: Doc::new(img),
            tex: None,
            copied: None,
            copy_tried_rev: None,
            saved_rev: None,
            discard_confirmed: false,
            confirm_close: false,
            status: cfg.warning.clone().unwrap_or_default(),
            save_rx: None,
            target: None,
            resent: false,
            overlay: None,
            started: None,
        };
        if cfg.auto_copy {
            // First auto-copy (M1): the unedited base, with the user's history setting. `rendered` is the base at rev 0.
            let first = render::flatten(&st.doc, &st.rendered);
            st.start_copy(clip, &first, cfg.clipboard_history);
        }
        st
    }

    /// Render and upload when the doc changed since the last render (or there is no texture yet).
    /// Every pixel consumer (canvas, copy, save, idle copy, flush) goes through here, so none sees a stale image.
    fn fresh(&mut self, ctx: &egui::Context) {
        let stale = self.rendered_rev != Some(self.doc.rev);
        if stale {
            self.rendered = render::render(&self.doc);
            self.rendered_rev = Some(self.doc.rev);
        }
        if stale || self.tex.is_none() {
            let ci = egui::ColorImage::from_rgba_unmultiplied(
                [self.rendered.width() as _, self.rendered.height() as _],
                self.rendered.as_raw(),
            );
            match &mut self.tex {
                Some(t) => t.set(ci, Default::default()),
                None => self.tex = Some(ctx.load_texture("snip", ci, Default::default())),
            }
        }
    }

    /// The image to copy or save: the current rev, cropped.
    fn flat(&mut self, ctx: &egui::Context) -> RgbaImage {
        self.fresh(ctx);
        render::flatten(&self.doc, &self.rendered)
    }

    /// Start a copy of `img`, which must be the current rev (see `flat`). Records the rev actually copied.
    fn start_copy(&mut self, clip: &mut Clip, img: &RgbaImage, history: bool) {
        let rev = self.doc.rev;
        self.copy_tried_rev = Some(rev);
        match clip.copy(img, history) {
            Ok(()) => {
                self.copied = Some((rev, history));
                self.status = "Copied".into();
            }
            Err(e) => self.status = e,
        }
    }

    /// Close and New: the final state goes to the clipboard before the discard prompt is considered.
    fn flush(&mut self, ctx: &egui::Context, clip: &mut Clip, cfg: &Config) {
        let owns = clip.owns();
        if let Some(history) = flush_copy(cfg.auto_copy, cfg.clipboard_history, self.doc.rev, self.copied, owns) {
            let img = self.flat(ctx);
            self.start_copy(clip, &img, history);
        }
    }

    /// Unsaved and uncopied work is about to be closed (and the user has not already agreed).
    fn needs_discard_prompt(&self) -> bool {
        let rev = Some(self.doc.rev);
        !self.discard_confirmed && self.copied.map(|c| c.0) != rev && self.saved_rev != rev
    }

    /// Size of the picture shown (the crop, else the whole base), in px.
    pub fn img_px(&self) -> [u32; 2] {
        self.doc.crop().map_or_else(|| [self.doc.base.width(), self.doc.base.height()], |c| [c.w, c.h])
    }
}


/// Window size in points: the image at 1 physical px = 1 px plus room for the bar, within 80% of the monitor.
pub fn editor_size(img_px: [u32; 2], ppp: f32, mon_pt: Option<Vec2>) -> Vec2 {
    let want = Vec2::new(img_px[0] as f32, img_px[1] as f32) / ppp + Vec2::new(32.0, 72.0);
    let min = Vec2::new(480.0, 320.0);
    let max = mon_pt.map_or(Vec2::new(900.0, 600.0), |m| m * 0.8).max(min);
    want.clamp(min, max)
}

/// Ask for the editor window size. Also used by the morph (overlay -> editor).
pub fn fit_window(ctx: &egui::Context, st: &mut EditorState) {
    let mon_pt = ctx.input(|i| i.viewport().monitor_size);
    let size = editor_size(st.img_px(), ctx.pixels_per_point(), mon_pt);
    ctx.send_viewport_cmd(VC::InnerSize(size));
    st.target = Some(size);
}

/// Pure save step: pick the format from the extension, refuse to overwrite a file we only named by appending ".png" (S8).
fn save_to(img: &RgbaImage, chosen: &Path) -> Result<PathBuf, String> {
    let (fmt, path, appended) = export::format_for(chosen);
    if appended && path.symlink_metadata().is_ok() {
        let name = path.file_name().map_or_else(|| path.display().to_string(), |n| n.to_string_lossy().into_owned());
        return Err(format!("{name} already exists. Choose another name."));
    }
    export::save_atomic(&path, &export::encode(img, fmt)?)?;
    Ok(path)
}

/// `handing_off`: New was pressed and the window is about to close. Shortcuts and Copy are ignored then.
pub fn ui(st: &mut EditorState, ui: &mut egui::Ui, clip: &mut Clip, cfg: &Config, handing_off: bool) {
    let ctx = ui.ctx().clone();
    if let Some(e) = clip.take_error() {
        st.copied = None; // the serving thread failed, so the snip is not on the clipboard
        st.status = e;
    }
    if idle_copy_due(cfg.auto_copy, clip.owns(), st.copy_tried_rev, st.doc.rev, st.doc.changed.elapsed()) {
        let img = st.flat(&ctx);
        st.start_copy(clip, &img, false); // idle copies never ask to be kept in clipboard history
    } else if cfg.auto_copy && st.copy_tried_rev != Some(st.doc.rev) {
        ctx.request_repaint_after(Duration::from_millis(250)); // wake up for the idle re-copy
    }
    if st.target.is_none() {
        // `--mode full` starts here without a morph. A new window may not know its monitor on frame 1:
        // wait for it (up to 1 s), then fit with the 900x600 ceiling.
        let started = *st.started.get_or_insert_with(Instant::now);
        if ctx.input(|i| i.viewport().monitor_size.is_some()) || started.elapsed() > Duration::from_secs(1) {
            fit_window(&ctx, st);
        } else {
            ctx.request_repaint_after(Duration::from_millis(50));
        }
    }
    // P3b (spike): the compositor's unfullscreen configure can override InnerSize; send it once more.
    let (fullscreen, size) = ctx.input(|i| (i.viewport().fullscreen, i.content_rect().size()));
    // Only after a morph (overlay known); `--mode full` skips the re-send.
    if st.overlay.is_some() && should_resend(st.resent, st.target, fullscreen, size, st.overlay) {
        st.resent = true;
        ctx.send_viewport_cmd(VC::InnerSize(st.target.unwrap_or(size)));
    }

    let keys = !handing_off && !ctx.egui_wants_keyboard_input();
    let (copy_ev, save_key) = if keys {
        ui.input_mut(|i| (i.events.iter().any(|e| matches!(e, Event::Copy)), i.consume_key(Modifiers::COMMAND, Key::S)))
    } else {
        (false, false)
    };
    let mut save = save_key;
    egui::Panel::top("editor_bar").show(ui, |ui| {
        ui.horizontal(|ui| {
            if ui.button("Copy").clicked() || copy_ev {
                let img = st.flat(&ctx);
                st.start_copy(clip, &img, cfg.clipboard_history);
            }
            save |= ui.button("Save").clicked();
            ui.label(&st.status);
        });
    });
    egui::CentralPanel::default().show(ui, |ui| {
        st.fresh(&ctx);
        let Some(tex) = &st.tex else { return };
        let ppp = ctx.pixels_per_point();
        let [bw, bh] = [st.doc.base.width() as f32, st.doc.base.height() as f32];
        let [cw, ch] = st.img_px().map(|v| v as f32);
        let (cx, cy) = st.doc.crop().map_or((0.0, 0.0), |c| (c.x as f32, c.y as f32));
        let uv = Rect::from_min_max(egui::pos2(cx / bw, cy / bh), egui::pos2((cx + cw) / bw, (cy + ch) / bh));
        let avail = ui.available_rect_before_wrap();
        let nat = Vec2::new(cw, ch) / ppp;
        let scale = (avail.width() / nat.x).min(avail.height() / nat.y).min(1.0);
        ui.painter().image(tex.id(), Rect::from_center_size(avail.center(), nat * scale), uv, egui::Color32::WHITE);
    });

    if save && st.save_rx.is_none() {
        st.save_rx = Some(export::spawn_save_dialog());
    }
    if let Some(rx) = &st.save_rx {
        match rx.try_recv() {
            Ok(Some(p)) => {
                st.save_rx = None;
                let img = st.flat(&ctx);
                match save_to(&img, &p) {
                    Ok(done) => {
                        st.saved_rev = Some(st.doc.rev);
                        st.status = format!("Saved to {}", done.display());
                    }
                    Err(e) => st.status = e,
                }
            }
            Ok(None) => st.save_rx = None, // cancelled
            Err(TryRecvError::Empty) => ctx.request_repaint_after(Duration::from_millis(100)),
            Err(TryRecvError::Disconnected) => {
                st.save_rx = None;
                st.status = "The save dialog failed to open.".into();
            }
        }
    }

    // R2: Discard sets discard_confirmed, so the Close it sends is not cancelled again.
    if ctx.input(|i| i.viewport().close_requested()) {
        if !handing_off {
            st.flush(&ctx, clip, cfg); // before the prompt check: the user's last stroke may already be on the clipboard
        }
        match close_action(st, handing_off) {
            CloseAction::Allow => {}
            CloseAction::Prompt => {
                ctx.send_viewport_cmd(VC::CancelClose);
                st.confirm_close = true;
            }
            CloseAction::Block => {
                ctx.send_viewport_cmd(VC::CancelClose);
                st.status = "Finish or cancel the save dialog first".into();
            }
        }
    }
    if st.confirm_close {
        let r = egui::Modal::new(Id::unique(egui::IdSalt::new("discard"))).show(&ctx, |ui| {
            ui.heading("Discard this snip?");
            ui.label("It was not copied or saved.");
            ui.horizontal(|ui| {
                if ui.button("Discard").clicked() {
                    st.discard_confirmed = true;
                    ctx.send_viewport_cmd(VC::Close);
                }
                if ui.button("Cancel").clicked() {
                    st.confirm_close = false;
                }
            });
        });
        if r.should_close() {
            st.confirm_close = false;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    fn cfg(auto_copy: bool) -> Config {
        Config { auto_copy, ..Config::default() }
    }

    fn tmp(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("snip-editor-{}-{tag}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn editor_size_fits_image_and_clamps() {
        let mon = Some(Vec2::new(1536.0, 864.0));
        // 500x375 px at 1.25 = 400x300 pt + bar room.
        assert_eq!(editor_size([500, 375], 1.25, mon), Vec2::new(480.0, 372.0));
        // Big image: 80% of the monitor.
        assert_eq!(editor_size([1920, 1080], 1.25, mon), Vec2::new(1536.0 * 0.8, 864.0 * 0.8));
        // Tiny image: minimum.
        assert_eq!(editor_size([10, 10], 1.0, mon), Vec2::new(480.0, 320.0));
        // Unknown monitor: fixed ceiling.
        assert_eq!(editor_size([4000, 4000], 1.0, None), Vec2::new(900.0, 600.0));
    }

    fn state() -> EditorState {
        let img = RgbaImage::from_pixel(8, 8, Rgba([1, 2, 3, 255]));
        EditorState::new(img, &cfg(false), &mut Clip::default()) // auto_copy off: never touches the clipboard
    }
    fn edit(st: &mut EditorState) {
        st.doc.push(ops::Op::Crop(crate::shot::PxRect { x: 0, y: 0, w: 4, h: 4 }));
    }

    #[test]
    fn discard_prompt_rules() {
        let mut st = state();
        assert!(st.needs_discard_prompt());
        st.discard_confirmed = true;
        assert!(!st.needs_discard_prompt());
        // A copied snip closes silently.
        st.discard_confirmed = false;
        st.copied = Some((st.doc.rev, false));
        assert!(!st.needs_discard_prompt());
    }

    #[test]
    fn discard_prompt_follows_revs() {
        let mut st = state();
        st.copied = Some((0, true));
        assert!(!st.needs_discard_prompt());
        edit(&mut st); // rev 1 was neither copied nor saved
        assert!(st.needs_discard_prompt());
        st.saved_rev = Some(st.doc.rev);
        assert!(!st.needs_discard_prompt());
        edit(&mut st);
        assert!(st.needs_discard_prompt());
        st.doc.undo(); // undo is a new rev too, so the saved state does not count
        assert!(st.needs_discard_prompt());
        st.copied = None; // failed copy
        st.saved_rev = None;
        assert!(st.needs_discard_prompt());
    }

    #[test]
    fn close_action_rules() {
        let mut st = state();
        assert_eq!(close_action(&st, false), CloseAction::Prompt);
        // R2: Discard sets discard_confirmed, the Close it sends must go through.
        st.discard_confirmed = true;
        assert_eq!(close_action(&st, false), CloseAction::Allow);
        // A pending save dialog blocks the close whatever else is true.
        st.save_rx = Some(mpsc::channel().1);
        assert_eq!(close_action(&st, false), CloseAction::Block);
        st.discard_confirmed = false;
        assert_eq!(close_action(&st, false), CloseAction::Block);
    }

    #[test]
    fn close_action_allows_while_handing_off() {
        let mut st = state();
        assert_eq!(close_action(&st, true), CloseAction::Allow, "prompt due, still allowed");
        st.save_rx = Some(mpsc::channel().1);
        assert_eq!(close_action(&st, true), CloseAction::Allow, "handoff beats a pending save");
        assert_eq!(close_action(&st, false), CloseAction::Block);
    }

    #[test]
    fn idle_copy_due_rules() {
        let (s0, s1, s2) = (Duration::ZERO, Duration::from_secs(1), Duration::from_secs(2));
        assert!(idle_copy_due(true, true, None, 1, s1));
        assert!(idle_copy_due(true, true, Some(0), 1, s2));
        assert!(!idle_copy_due(false, true, None, 1, s2), "auto_copy off");
        assert!(!idle_copy_due(true, false, None, 1, s2), "clipboard no longer ours");
        assert!(!idle_copy_due(true, true, Some(1), 1, s2), "already tried (or failed): no retry loop");
        assert!(!idle_copy_due(true, true, None, 1, s0), "still editing");
        assert!(!idle_copy_due(true, true, None, 1, Duration::from_millis(999)));
    }

    #[test]
    fn flush_copy_rules() {
        // auto_copy off, or not our clipboard: never.
        assert_eq!(flush_copy(false, true, 3, None, true), None);
        assert_eq!(flush_copy(true, true, 3, None, false), None);
        assert_eq!(flush_copy(true, true, 3, Some((2, true)), false), None);
        // Current rev not copied yet: copy with the user's history setting.
        assert_eq!(flush_copy(true, true, 3, Some((2, true)), true), Some(true));
        assert_eq!(flush_copy(true, false, 3, Some((2, false)), true), Some(false));
        assert_eq!(flush_copy(true, false, 3, None, true), Some(false), "failed copy: try again at close");
        // Idle copy of this rev (history excluded) + history wanted: one more copy with history.
        assert_eq!(flush_copy(true, true, 3, Some((3, false)), true), Some(true));
        assert_eq!(flush_copy(true, false, 3, Some((3, false)), true), None, "history not wanted");
        // Already copied with history.
        assert_eq!(flush_copy(true, true, 3, Some((3, true)), true), None);
    }

    #[test]
    fn rev1_a_flushed_stroke_closes_without_a_prompt() {
        let mut st = state();
        edit(&mut st);
        assert_eq!(close_action(&st, false), CloseAction::Prompt, "before the flush");
        let hist = flush_copy(true, true, st.doc.rev, st.copied, true).expect("the new rev is owed a copy");
        st.copied = Some((st.doc.rev, hist)); // what start_copy records (no real clipboard in tests)
        assert_eq!(close_action(&st, false), CloseAction::Allow);
    }

    #[test]
    fn fresh_renders_only_when_the_rev_changed() {
        let ctx = egui::Context::default();
        let mut st = state();
        st.fresh(&ctx);
        assert!(st.tex.is_some());
        assert_eq!(st.rendered_rev, Some(0));
        st.doc.push(ops::Op::Stroke { pts: vec![[3.0, 3.0]], color: [255, 0, 0, 255], width: 4.0 });
        assert_ne!(st.rendered_rev, Some(st.doc.rev));
        let flat = st.flat(&ctx);
        assert_eq!(st.rendered_rev, Some(st.doc.rev), "flat never returns a stale image");
        assert_eq!(flat.get_pixel(3, 3).0, [255, 0, 0, 255]);
        assert_eq!(st.img_px(), [8, 8]);
        edit(&mut st);
        assert_eq!(st.flat(&ctx).dimensions(), (4, 4), "cropped");
        assert_eq!(st.img_px(), [4, 4]);
    }

    #[test]
    fn should_resend_rules() {
        let v = Vec2::new;
        let t = Some(v(800.0, 500.0));
        let ov = Some(v(1536.0, 864.0));
        let no = Some(false);
        // Compositor shrank it to something else: re-send once.
        assert!(should_resend(false, t, no, v(300.0, 200.0), ov));
        assert!(should_resend(false, t, no, v(300.0, 200.0), None));
        // Already at target (within 20 pt), already re-sent, still fullscreen or unknown, no target yet.
        assert!(!should_resend(false, t, no, v(810.0, 490.0), ov));
        assert!(!should_resend(true, t, no, v(300.0, 200.0), ov));
        assert!(!should_resend(false, t, Some(true), v(300.0, 200.0), ov));
        assert!(!should_resend(false, t, None, v(300.0, 200.0), ov));
        assert!(!should_resend(false, None, no, v(300.0, 200.0), ov));
        // X11: the WM has not acted yet, the window is still the overlay size.
        assert!(!should_resend(false, t, no, v(1540.0, 860.0), ov));
    }

    #[test]
    fn save_to_refuses_to_overwrite_appended_name() {
        let d = tmp("exists");
        let img = RgbaImage::from_pixel(4, 4, Rgba([9, 9, 9, 255]));
        std::fs::write(d.join("notes.png"), b"keep").unwrap();
        let err = save_to(&img, &d.join("notes")).unwrap_err();
        assert_eq!(err, "notes.png already exists. Choose another name.");
        assert_eq!(std::fs::read(d.join("notes.png")).unwrap(), b"keep");
        // An explicit extension is the user's choice and does overwrite.
        save_to(&img, &d.join("notes.png")).unwrap();
        assert_ne!(std::fs::read(d.join("notes.png")).unwrap(), b"keep");
        // No extension, nothing there yet: saved as PNG with the extension added.
        assert_eq!(save_to(&img, &d.join("fresh")).unwrap(), d.join("fresh.png"));
        std::fs::remove_dir_all(&d).unwrap();
    }
}
