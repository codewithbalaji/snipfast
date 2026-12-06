//! M1 editor: a preview of the snip with Copy, Save and a discard prompt.
mod ops;
mod render;
use crate::clip::Clip;
use crate::config::Config;
use crate::export;
use eframe::egui::{self, Event, Id, Key, Modifiers, Rect, Vec2, ViewportCommand as VC};
use image::RgbaImage;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, TryRecvError};
use std::time::{Duration, Instant};

pub struct EditorState {
    img: RgbaImage,
    tex: Option<egui::TextureHandle>,
    copied: bool,
    saved: bool,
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

fn close_action(st: &EditorState) -> CloseAction {
    if st.save_rx.is_some() {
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

impl EditorState {
    pub fn new(img: RgbaImage, cfg: &Config, clip: &mut Clip) -> Self {
        let mut st = EditorState {
            img,
            tex: None,
            copied: false,
            saved: false,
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
            st.copy(clip, cfg);
        }
        st
    }

    fn copy(&mut self, clip: &mut Clip, cfg: &Config) {
        match clip.copy(&self.img, cfg.clipboard_history) {
            Ok(()) => {
                self.copied = true;
                self.status = "Copied".into();
            }
            Err(e) => self.status = e,
        }
    }

    /// Unsaved and uncopied work is about to be closed (and the user has not already agreed).
    fn needs_discard_prompt(&self) -> bool {
        !self.copied && !self.saved && !self.discard_confirmed
    }

    pub fn img_px(&self) -> [u32; 2] {
        [self.img.width(), self.img.height()]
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

pub fn ui(st: &mut EditorState, ui: &mut egui::Ui, clip: &mut Clip, cfg: &Config) {
    let ctx = ui.ctx().clone();
    if let Some(e) = clip.take_error() {
        st.copied = false; // the serving thread failed, so the snip is not on the clipboard
        st.status = e;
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

    let (copy_ev, save_key) = ui.input_mut(|i| {
        (i.events.iter().any(|e| matches!(e, Event::Copy)), i.consume_key(Modifiers::COMMAND, Key::S))
    });
    let mut save = save_key;
    egui::Panel::top("editor_bar").show(ui, |ui| {
        ui.horizontal(|ui| {
            if ui.button("Copy").clicked() || copy_ev {
                st.copy(clip, cfg);
            }
            save |= ui.button("Save").clicked();
            ui.label(&st.status);
        });
    });
    egui::CentralPanel::default().show(ui, |ui| {
        let ppp = ctx.pixels_per_point();
        let tex = st
            .tex
            .get_or_insert_with(|| {
                let ci = egui::ColorImage::from_rgba_unmultiplied([st.img.width() as _, st.img.height() as _], st.img.as_raw());
                ctx.load_texture("snip", ci, Default::default())
            })
            .clone();
        let avail = ui.available_rect_before_wrap();
        let nat = Vec2::new(st.img.width() as f32, st.img.height() as f32) / ppp;
        let scale = (avail.width() / nat.x).min(avail.height() / nat.y).min(1.0);
        let uv = Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0));
        ui.painter().image(tex.id(), Rect::from_center_size(avail.center(), nat * scale), uv, egui::Color32::WHITE);
    });

    if save && st.save_rx.is_none() {
        st.save_rx = Some(export::spawn_save_dialog());
    }
    if let Some(rx) = &st.save_rx {
        match rx.try_recv() {
            Ok(Some(p)) => {
                st.save_rx = None;
                match save_to(&st.img, &p) {
                    Ok(done) => {
                        st.saved = true;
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
        match close_action(st) {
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

    #[test]
    fn discard_prompt_rules() {
        let img = RgbaImage::from_pixel(2, 2, Rgba([1, 2, 3, 255]));
        let mut st = EditorState::new(img.clone(), &cfg(false), &mut Clip::default());
        assert!(st.needs_discard_prompt());
        st.discard_confirmed = true;
        assert!(!st.needs_discard_prompt());
        // A copied snip closes silently.
        st.discard_confirmed = false;
        st.copied = true;
        assert!(!st.needs_discard_prompt());
    }

    #[test]
    fn close_action_rules() {
        let img = RgbaImage::from_pixel(2, 2, Rgba([1, 2, 3, 255]));
        let mut st = EditorState::new(img, &cfg(false), &mut Clip::default());
        assert_eq!(close_action(&st), CloseAction::Prompt);
        // R2: Discard sets discard_confirmed, the Close it sends must go through.
        st.discard_confirmed = true;
        assert_eq!(close_action(&st), CloseAction::Allow);
        // A pending save dialog blocks the close whatever else is true.
        st.save_rx = Some(mpsc::channel().1);
        assert_eq!(close_action(&st), CloseAction::Block);
        st.discard_confirmed = false;
        assert_eq!(close_action(&st), CloseAction::Block);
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
