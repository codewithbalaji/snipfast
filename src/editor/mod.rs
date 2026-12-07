//! The editor: annotate the snip (pen, highlighter, eraser, shapes, crop, text lines), then Copy, Save or close with a discard prompt.
mod ops;
mod render;
use crate::Mode;
use crate::clip::Clip;
use crate::config::Config;
use crate::export;
use crate::home;
use crate::ocr;
use crate::overlay::to_image_px;
use crate::shot::{MonRect, PxRect, tex_image, tex_limit};
use crate::ui;
use eframe::egui::{
    self, Color32, Event, Id, Key, Modifiers, Pos2, Rect, Sense, Vec2, ViewportCommand as VC,
};
use image::RgbaImage;
use ops::{Doc, HL_ALPHA, Op, ShapeKind};
use std::borrow::Cow;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{self, TryRecvError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, PartialEq, Debug)]
enum Tool {
    Pen,
    Highlighter,
    Eraser,
    Shapes,
    Crop,
    Text,
}

/// Colour and width (base-image px) of a tool. In memory only.
struct Brush {
    rgb: [u8; 3],
    width: f32,
}

/// The lines of one run, or why there are none.
type Found = Result<Vec<ocr::Line>, String>;

/// One text-detection run. Dropping it cancels the run (and on Linux kills tesseract at once).
struct Worker {
    crop: Option<PxRect>,
    /// None once the result was taken (or dropped).
    rx: Option<mpsc::Receiver<Found>>,
    handle: JoinHandle<()>,
    job: Arc<ocr::Job>,
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.job.cancel();
    }
}

/// Text detection state. `done` = the crop it was run for and the result; shown only while the crop still matches.
#[derive(Default)]
struct Ocr {
    worker: Option<Worker>,
    done: Option<(Option<PxRect>, Found)>,
}

impl Ocr {
    /// The detected lines, if they belong to `crop`.
    fn lines(&self, crop: Option<PxRect>) -> Option<&[ocr::Line]> {
        match &self.done {
            Some((c, Ok(l))) if *c == crop => Some(l),
            _ => None,
        }
    }
}

enum Poll {
    Wait,
    Keep(Found),
    Drop,
}

/// What to do with the worker's channel this frame. A cancelled run is always dropped (never kept as the crop's
/// answer, or the crop would not be retried). A result for another crop is dropped. A failure is kept: no retry loop.
fn poll(
    msg: Result<Found, TryRecvError>,
    run_crop: Option<PxRect>,
    crop: Option<PxRect>,
    cancelled: bool,
) -> Poll {
    if cancelled {
        return Poll::Drop;
    }
    let res = match msg {
        Err(TryRecvError::Empty) => return Poll::Wait,
        Err(TryRecvError::Disconnected) => Err("Text detection failed".to_string()),
        Ok(r) => r,
    };
    if run_crop == crop {
        Poll::Keep(res)
    } else {
        Poll::Drop
    }
}

/// Start a run: Text tool open, nothing done for this crop yet, no run still alive.
fn start_due(
    text_tool: bool,
    done_crop: Option<Option<PxRect>>,
    crop: Option<PxRect>,
    busy: bool,
) -> bool {
    text_tool && !busy && done_crop != Some(crop)
}

/// First line whose box contains the base-image point.
fn line_at(lines: &[ocr::Line], px: [f32; 2]) -> Option<usize> {
    lines.iter().position(|l| {
        let r = l.rect;
        px[0] >= r.x as f32
            && px[0] < (r.x + r.w) as f32
            && px[1] >= r.y as f32
            && px[1] < (r.y + r.h) as f32
    })
}

fn lines_word(n: usize) -> String {
    format!("{n} line{}", if n == 1 { "" } else { "s" })
}

/// A text copy replaced the image on the clipboard, so the snip no longer counts as copied (closing asks again).
fn after_text_copy(copied: &mut Option<(u64, bool)>, res: &Result<(), String>) {
    if res.is_ok() {
        *copied = None;
    }
}

/// What the editor asks of the app after a frame.
#[derive(Debug, PartialEq)]
pub enum EditorAction {
    None,
    /// `+ New` went through (flush done, discard prompt passed); the app starts the handoff.
    New,
}

pub struct EditorState {
    /// The `+ New` dropdowns (start as the args of this snip).
    pub mode: Mode,
    pub delay: u32,
    /// The discard prompt was raised by New, not by Close.
    new_after_discard: bool,
    tool: Tool,
    /// The tool to return to when crop mode ends.
    prev_tool: Tool,
    /// Rectangle being chosen in crop mode (starts as the current crop). Not an op until Apply.
    crop_draft: Option<PxRect>,
    pen: Brush,
    hl: Brush,
    shape: Brush,
    shape_kind: ShapeKind,
    /// The stroke or shape being dragged; becomes an op on release.
    draft: Option<Op>,
    doc: Doc,
    /// `render(&doc)` at `rendered_rev`; the only source of pixels (see `fresh`). None at rev 0: that is `doc.base`.
    rendered: Option<RgbaImage>,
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
    /// The About dialog is open.
    about: bool,
    ocr: Ocr,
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
fn should_resend(
    resent: bool,
    target: Option<Vec2>,
    fullscreen: Option<bool>,
    size: Vec2,
    overlay: Option<Vec2>,
) -> bool {
    let differs = |a: Vec2| (size.x - a.x).abs() > 20.0 || (size.y - a.y).abs() > 20.0;
    let (false, Some(t), Some(false)) = (resent, target, fullscreen) else {
        return false;
    };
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
fn flush_copy(
    auto: bool,
    hist: bool,
    rev: u64,
    copied: Option<(u64, bool)>,
    owns: bool,
) -> Option<bool> {
    if !auto || !owns {
        return None;
    }
    match copied {
        Some((r, h)) if r == rev => (hist && !h).then_some(true),
        _ => Some(hist),
    }
}

impl EditorState {
    pub fn new(img: RgbaImage, cfg: &Config, clip: &mut Clip, mode: Mode, delay: u32) -> Self {
        let mut st = EditorState {
            mode,
            delay,
            new_after_discard: false,
            tool: Tool::Pen,
            prev_tool: Tool::Pen,
            crop_draft: None,
            pen: Brush {
                rgb: [255, 0, 0],
                width: 4.0,
            },
            hl: Brush {
                rgb: [255, 235, 0],
                width: 18.0,
            },
            shape: Brush {
                rgb: [255, 0, 0],
                width: 4.0,
            },
            shape_kind: ShapeKind::Rect,
            draft: None,
            rendered: None,
            rendered_rev: Some(0),
            doc: Doc::new(img),
            tex: None,
            copied: None,
            copy_tried_rev: None,
            saved_rev: None,
            discard_confirmed: false,
            confirm_close: false,
            status: cfg.warning.clone().unwrap_or_default(),
            about: false,
            ocr: Ocr::default(),
            save_rx: None,
            target: None,
            resent: false,
            overlay: None,
            started: None,
        };
        if cfg.auto_copy {
            // First auto-copy (M1): the unedited base (rev 0), with the user's history setting.
            let res = clip.copy(Cow::Borrowed(&st.doc.base), cfg.clipboard_history, false);
            st.note_copy(res, cfg.clipboard_history, false);
        }
        st
    }

    /// Render and upload when the doc changed since the last render (or there is no texture yet).
    /// Every pixel consumer (canvas, copy, save, idle copy, flush) goes through here, so none sees a stale image.
    fn fresh(&mut self, ctx: &egui::Context) {
        let stale = self.rendered_rev != Some(self.doc.rev);
        if stale {
            self.rendered = Some(render::render(&self.doc));
            self.rendered_rev = Some(self.doc.rev);
        }
        if stale || self.tex.is_none() {
            let img = self.rendered.as_ref().unwrap_or(&self.doc.base); // None = rev 0 = the base
            let limit = tex_limit(ctx.input(|i| i.max_texture_side));
            let ci = tex_image(img, None, limit); // display only, the image is not resized
            match &mut self.tex {
                Some(t) => t.set(ci, Default::default()),
                None => self.tex = Some(ctx.load_texture("snipfast", ci, Default::default())),
            }
        }
    }

    /// The image to copy or save: the current rev, cropped. Borrowed (no copy) when there is no crop.
    fn flat(&mut self, ctx: &egui::Context) -> Cow<'_, RgbaImage> {
        self.fresh(ctx);
        render::flatten(&self.doc, self.rendered.as_ref().unwrap_or(&self.doc.base))
    }

    /// Copy the current rev (see `flat`) to the clipboard. `auto`: idle and flush copies, which on Windows only
    /// replace our own last copy.
    fn copy_current(&mut self, ctx: &egui::Context, clip: &mut Clip, history: bool, auto: bool) {
        let res = clip.copy(self.flat(ctx), history, auto);
        self.note_copy(res, history, auto);
    }

    /// Record the result of a copy of the current rev (the rev actually copied). A silent automatic copy does not
    /// replace the text-detection result in the Text tool's status line.
    fn note_copy(&mut self, res: Result<(), String>, history: bool, auto: bool) {
        let rev = self.doc.rev;
        self.copy_tried_rev = Some(rev);
        match res {
            Ok(()) => {
                self.copied = Some((rev, history));
                let summary = self
                    .text_summary()
                    .filter(|_| auto && self.tool == Tool::Text);
                self.status = summary.unwrap_or_else(|| "Copied".into());
            }
            Err(e) => self.status = e,
        }
    }

    /// Close and New: the final state goes to the clipboard before the discard prompt is considered.
    fn flush(&mut self, ctx: &egui::Context, clip: &mut Clip, cfg: &Config) {
        let owns = clip.owns();
        if let Some(history) = flush_copy(
            cfg.auto_copy,
            cfg.clipboard_history,
            self.doc.rev,
            self.copied,
            owns,
        ) {
            self.copy_current(ctx, clip, history, true);
        }
    }

    /// Unsaved and uncopied work is about to be closed (and the user has not already agreed).
    fn needs_discard_prompt(&self) -> bool {
        let rev = Some(self.doc.rev);
        !self.discard_confirmed && self.copied.map(|c| c.0) != rev && self.saved_rev != rev
    }

    /// Status line for the detection result of the current crop (counts and errors only, never the text).
    fn text_summary(&self) -> Option<String> {
        match &self.ocr.done {
            Some((c, r)) if *c == self.doc.crop() => Some(match r {
                Err(e) => e.clone(),
                Ok(l) if l.is_empty() => "No text found".into(),
                Ok(l) => format!("Found {}", lines_word(l.len())),
            }),
            _ => None,
        }
    }

    fn set_text_done(&mut self, crop: Option<PxRect>, res: Found) {
        self.ocr.done = Some((crop, res));
        if self.tool == Tool::Text
            && let Some(s) = self.text_summary()
        {
            self.status = s;
        }
    }

    /// Every frame, in any tool: collect the result, cancel a stale run, start the run the Text tool is owed.
    fn text_frame(&mut self, ctx: &egui::Context) {
        let crop = self.doc.crop();
        if let Some(w) = &mut self.ocr.worker
            && let Some(rx) = &w.rx
        {
            match poll(rx.try_recv(), w.crop, crop, w.job.is_cancelled()) {
                Poll::Wait => {}
                Poll::Keep(res) => {
                    w.rx = None;
                    let c = w.crop;
                    self.set_text_done(c, res);
                }
                Poll::Drop => w.rx = None,
            }
        }
        if let Some(w) = &self.ocr.worker {
            if w.crop != crop {
                w.job.cancel();
            }
            if w.rx.is_none() && w.handle.is_finished() {
                self.ocr.worker = None;
            } else {
                ctx.request_repaint_after(Duration::from_millis(100));
            }
        }
        let done = self.ocr.done.as_ref().map(|d| d.0);
        if !start_due(
            self.tool == Tool::Text,
            done,
            crop,
            self.ocr.worker.is_some(),
        ) {
            return;
        }
        let area = crop.unwrap_or(PxRect {
            x: 0,
            y: 0,
            w: self.doc.base.width(),
            h: self.doc.base.height(),
        });
        if ocr::too_big(area.w, area.h) {
            self.set_text_done(crop, Err(ocr::TOO_BIG.into())); // checked before cutting a copy
            return;
        }
        let cut =
            image::imageops::crop_imm(&self.doc.base, area.x, area.y, area.w, area.h).to_image();
        let (tx, rx) = mpsc::channel();
        let job = Arc::new(ocr::Job::default());
        let j = job.clone();
        let handle = std::thread::spawn(move || {
            let _ = tx.send(ocr::recognize(&cut, [area.x, area.y], &j));
        });
        self.ocr.worker = Some(Worker {
            crop,
            rx: Some(rx),
            handle,
            job,
        });
        ctx.request_repaint_after(Duration::from_millis(100));
    }

    /// Put OCR text on the clipboard. Only counts go in the status (S15).
    fn copy_text(&mut self, clip: &mut Clip, cfg: &Config, text: String, done: String) {
        let res = clip.copy_text(text, cfg.clipboard_history);
        after_text_copy(&mut self.copied, &res);
        self.status = res.map_or_else(|e| e, |()| done);
    }

    /// Size of the picture shown (the crop, else the whole base), in px.
    pub fn img_px(&self) -> [u32; 2] {
        self.doc.crop().map_or_else(
            || [self.doc.base.width(), self.doc.base.height()],
            |c| [c.w, c.h],
        )
    }
}

/// The toolbar's three groups at their fixed widths (pt): New, toggle and two dropdowns; the tools; save, copy, more.
const STATUS_H: f32 = 24.0;
const LEFT_W: f32 = 38.0 + 16.0 + 77.0 + 16.0 + 48.0 + 8.0 + 48.0;
const CENTRE_W: f32 = 346.0;
const RIGHT_W: f32 = 135.0;
/// Narrowest window that still shows the whole toolbar on one row.
const EDITOR_BAR_MIN_W: f32 = 2.0 * ui::PAD_X + LEFT_W + CENTRE_W + RIGHT_W + 2.0 * ui::GAP;

/// Window size in points: the image at 1 physical px = 1 px plus the toolbar, the status line and the canvas
/// padding, within 80% of the monitor. The toolbar width is the minimum unless the monitor is too small for it.
pub fn editor_size(img_px: [u32; 2], ppp: f32, mon_pt: Option<Vec2>) -> Vec2 {
    let pad = ui::CANVAS_PAD * 2.0;
    let want = Vec2::new(img_px[0] as f32, img_px[1] as f32) / ppp
        + Vec2::new(pad, ui::BAR_H + STATUS_H + pad);
    let min_w = mon_pt.map_or(EDITOR_BAR_MIN_W, |m| EDITOR_BAR_MIN_W.min(m.x * 0.8));
    let min = Vec2::new(min_w, 320.0);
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

/// Apply in crop mode: the rectangle to push as a `Crop` op, or None when there is nothing new
/// (no drag, or the draft equals the crop that is already active).
fn crop_to_apply(draft: Option<PxRect>, current: Option<PxRect>) -> Option<PxRect> {
    draft.filter(|d| Some(*d) != current)
}

/// Inverse of `to_image_px`: image px -> screen point, for the picture shown in `shown` (the part `area` of the base).
fn to_screen(px: [f32; 2], shown: Rect, area: PxRect) -> Pos2 {
    egui::pos2(
        shown.min.x + (px[0] - area.x as f32) * shown.width() / area.w as f32,
        shown.min.y + (px[1] - area.y as f32) * shown.height() / area.h as f32,
    )
}

/// Drag input on the picture: pen and highlighter strokes, shapes, eraser. Ops are in base px.
fn canvas_input(
    st: &mut EditorState,
    ui: &egui::Ui,
    resp: &egui::Response,
    shown: Rect,
    area: PxRect,
) {
    let mon = MonRect {
        x: area.x,
        y: area.y,
        w: area.w,
        h: area.h,
    };
    // Clamped to the visible part, so ink and the eraser never reach the hidden rest of the base.
    let to_px = |p: Pos2| {
        let q = to_image_px(p, shown, &mon);
        [
            q[0].clamp(area.x as f32, (area.x + area.w) as f32),
            q[1].clamp(area.y as f32, (area.y + area.h) as f32),
        ]
    };
    // A drag-only widget starts dragging on press (no 6 pt threshold), so a plain click draws a dot.
    // The stroke starts where the press was.
    let origin = || {
        ui.input(|i| i.pointer.press_origin())
            .or(resp.interact_pointer_pos())
            .map(to_px)
    };
    let pos = resp.interact_pointer_pos().map(to_px);
    let rgba = |b: &Brush, a: u8| [b.rgb[0], b.rgb[1], b.rgb[2], a];
    match st.tool {
        Tool::Pen | Tool::Highlighter => {
            let (brush, alpha) = if st.tool == Tool::Pen {
                (&st.pen, 255)
            } else {
                (&st.hl, HL_ALPHA)
            };
            if resp.drag_started()
                && let Some(o) = origin()
            {
                st.draft = Some(Op::Stroke {
                    pts: vec![o],
                    color: rgba(brush, alpha),
                    width: brush.width,
                });
            }
            if resp.dragged()
                && let (Some(Op::Stroke { pts, .. }), Some(p)) = (&mut st.draft, pos)
            {
                ops::push_point(pts, p);
            }
        }
        Tool::Shapes => {
            if resp.drag_started()
                && let Some(o) = origin()
            {
                let b = &st.shape;
                st.draft = Some(Op::Shape {
                    kind: st.shape_kind,
                    a: o,
                    b: o,
                    color: rgba(b, 255),
                    width: b.width,
                });
            }
            if resp.dragged()
                && let (Some(Op::Shape { b, .. }), Some(p)) = (&mut st.draft, pos)
            {
                *b = p;
            }
        }
        Tool::Crop => {
            // `area` is the whole image here. Every frame of the drag is anchor (press) to pointer.
            if (resp.drag_started() || resp.dragged())
                && let (Some(a), Some(b)) = (origin(), pos)
            {
                st.crop_draft = crate::shot::rect_from_drag(a, b, &mon).or(st.crop_draft);
            }
        }
        Tool::Text => {} // handled by `text_canvas`
        Tool::Eraser => {
            if (resp.drag_started() || resp.dragged())
                && let Some(p) = pos
            {
                let tol = 6.0 * area.w as f32 / shown.width(); // 6 pt in image px
                if let Some(i) = st.doc.hit_test(p, tol) {
                    st.doc.push(Op::Erase(i));
                }
            }
        }
    }
    if resp.drag_stopped()
        && let Some(op) = st.draft.take()
    {
        let keep = match &op {
            Op::Shape { a, b, .. } => (a[0] - b[0]).hypot(a[1] - b[1]) >= 2.0,
            _ => true,
        };
        if keep {
            st.doc.push(op);
        }
    }
}

/// Text tool: a box around every detected line (the text itself is never drawn), a click copies that line.
fn text_canvas(
    st: &mut EditorState,
    ui: &egui::Ui,
    resp: &egui::Response,
    shown: Rect,
    area: PxRect,
    copy: Option<(&mut Clip, &Config)>, // None while handing off: no copies after the last flush
) {
    let Some(lines) = st.ocr.lines(st.doc.crop()) else {
        return;
    };
    let mon = MonRect {
        x: area.x,
        y: area.y,
        w: area.w,
        h: area.h,
    };
    let at = |p: Option<Pos2>| p.and_then(|p| line_at(lines, to_image_px(p, shown, &mon)));
    let hover = at(resp.hover_pos());
    let blue = egui::Color32::from_rgb(70, 150, 255);
    let painter = ui.painter_at(shown);
    for (i, l) in lines.iter().enumerate() {
        let r = l.rect;
        let rect = Rect::from_min_max(
            to_screen([r.x as f32, r.y as f32], shown, area),
            to_screen([(r.x + r.w) as f32, (r.y + r.h) as f32], shown, area),
        );
        if hover == Some(i) {
            painter.rect_filled(
                rect,
                0.0,
                egui::Color32::from_rgba_unmultiplied(70, 150, 255, 70),
            );
        }
        painter.rect_stroke(
            rect,
            0.0,
            egui::Stroke::new(1.5, blue),
            egui::StrokeKind::Inside,
        );
    }
    if hover.is_some() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    if resp.clicked()
        && let Some((clip, cfg)) = copy
        && let Some(i) = at(resp.interact_pointer_pos())
    {
        let text = lines[i].text.clone();
        st.copy_text(clip, cfg, text, "Copied line".into());
    }
}

/// The in-progress draft, drawn with the egui painter from the same outlines hit-testing uses.
fn paint_draft(painter: &egui::Painter, draft: &Op, shown: Rect, area: PxRect) {
    let (Op::Stroke {
        color: c, width, ..
    }
    | Op::Shape {
        color: c, width, ..
    }) = draft
    else {
        return;
    };
    let col = egui::Color32::from_rgba_unmultiplied(c[0], c[1], c[2], c[3]);
    let w = width * shown.width() / area.w as f32;
    for line in ops::outline(draft) {
        let pts: Vec<Pos2> = line.iter().map(|p| to_screen(*p, shown, area)).collect();
        match pts.as_slice() {
            [] => {}
            [p] => {
                painter.circle_filled(*p, w / 2.0, col);
            }
            _ => {
                painter.add(egui::Shape::line(pts, egui::Stroke::new(w, col)));
            }
        }
    }
}

/// Dim everything outside the chosen crop rectangle and outline it.
fn paint_crop(painter: &egui::Painter, r: PxRect, shown: Rect, area: PxRect) {
    let sel = Rect::from_min_max(
        to_screen([r.x as f32, r.y as f32], shown, area),
        to_screen([(r.x + r.w) as f32, (r.y + r.h) as f32], shown, area),
    );
    let dim = egui::Color32::from_black_alpha(150);
    for part in [
        Rect::from_min_max(shown.min, egui::pos2(shown.max.x, sel.min.y)),
        Rect::from_min_max(egui::pos2(shown.min.x, sel.max.y), shown.max),
        Rect::from_min_max(
            egui::pos2(shown.min.x, sel.min.y),
            egui::pos2(sel.min.x, sel.max.y),
        ),
        Rect::from_min_max(
            egui::pos2(sel.max.x, sel.min.y),
            egui::pos2(shown.max.x, sel.max.y),
        ),
    ] {
        painter.rect_filled(part, 0.0, dim);
    }
    painter.rect_stroke(
        sel,
        0.0,
        egui::Stroke::new(1.5, egui::Color32::WHITE),
        egui::StrokeKind::Inside,
    );
}

/// Pure save step: pick the format from the extension, refuse to overwrite a file we only named by appending ".png" (S8).
fn save_to(img: &RgbaImage, chosen: &Path) -> Result<PathBuf, String> {
    let (fmt, path, appended) = export::format_for(chosen);
    if appended && path.symlink_metadata().is_ok() {
        let name = path.file_name().map_or_else(
            || path.display().to_string(),
            |n| n.to_string_lossy().into_owned(),
        );
        return Err(format!("{name} already exists. Choose another name."));
    }
    export::save_atomic(&path, &export::encode(img, fmt)?)?;
    Ok(path)
}

/// "Copy all text" in a pill at the bottom of the picture, while the Text tool is open.
fn text_bar(
    st: &mut EditorState,
    ctx: &egui::Context,
    clip: &mut Clip,
    cfg: &Config,
    shown: Rect,
    handing_off: bool,
) {
    let all = st
        .ocr
        .lines(st.doc.crop())
        .filter(|l| !l.is_empty())
        .map(|l| {
            (
                l.iter()
                    .map(|l| l.text.as_str())
                    .collect::<Vec<_>>()
                    .join("\n"),
                l.len(),
            )
        });
    let mut copy = false;
    egui::Area::new(Id::unique("text_bar"))
        .order(egui::Order::Foreground)
        .pivot(egui::Align2::CENTER_BOTTOM)
        .fixed_pos(egui::pos2(shown.center().x, shown.bottom() - 16.0))
        .show(ctx, |ui| {
            ui::pill(ui, |ui| {
                ui.add_enabled_ui(all.is_some() && !handing_off, |ui| {
                    copy = ui::icon_text_button(
                        ui,
                        ui::COPY,
                        None,
                        "Copy all text",
                        "Copy all the detected text",
                    )
                    .clicked();
                });
            });
        });
    if copy && let Some((text, n)) = all {
        st.copy_text(
            clip,
            cfg,
            text,
            format!("Copied all text ({})", lines_word(n)),
        );
    }
}

/// What the toolbar buttons asked for this frame.
struct Bar {
    new: bool,
    save: bool,
    undo: bool,
    redo: bool,
    apply: bool,
    cancel: bool,
    copy: bool,
}

fn rgb32(c: [u8; 3]) -> Color32 {
    Color32::from_rgb(c[0], c[1], c[2])
}

/// Space in a horizontal row so that the next widget starts at `x`.
fn skip_to(ui: &mut egui::Ui, x: f32) {
    let amount = x - ui.cursor().min.x - ui.spacing().item_spacing.x;
    if amount > 0.0 {
        ui.add_space(amount);
    }
}

/// Clicking the active Text tool after a failed run (no OCR language, a planted DLL) runs it again; a successful
/// result stays (one run per crop).
fn retry_failed_text(st: &mut EditorState) {
    if st.ocr.worker.is_none() && matches!(&st.ocr.done, Some((c, Err(_))) if *c == st.doc.crop()) {
        st.ocr.done = None;
    }
}

/// Another tool was picked: leave any stroke, crop draft and so on behind.
fn tool_changed(st: &mut EditorState, before: Tool) {
    if st.tool != before {
        st.draft = None;
        st.crop_draft = None; // picking another tool leaves crop mode without an op
        if let (Tool::Text, Some(s)) = (st.tool, st.text_summary()) {
            st.status = s;
        }
    }
}

fn bar_left(st: &mut EditorState, ui: &mut egui::Ui, bar: &mut Bar, can_new: bool, cfg: &Config) {
    ui.add_enabled_ui(can_new, |ui| {
        bar.new |= home::new_controls(
            ui,
            &mut st.mode,
            &mut st.delay,
            crate::window_allowed(cfg),
            false,
        );
    });
}

/// Colour picker and width for the tool whose flyout is open (shapes also pick the kind).
fn flyout(st: &mut EditorState, ui: &mut egui::Ui, tool: Tool) {
    if tool == Tool::Shapes {
        ui.horizontal(|ui| {
            for (k, ic, tip) in [
                (ShapeKind::Rect, ui::RECT, "Rectangle"),
                (ShapeKind::Ellipse, ui::ELLIPSE, "Ellipse"),
                (ShapeKind::Line, ui::LINE, "Line"),
                (ShapeKind::Arrow, ui::ARROW, "Arrow"),
            ] {
                if ui::tool_button(ui, ic, None, st.shape_kind == k, false, tip).clicked() {
                    st.shape_kind = k;
                }
            }
        });
        ui.add_space(6.0);
    }
    let b = match tool {
        Tool::Pen => &mut st.pen,
        Tool::Highlighter => &mut st.hl,
        _ => &mut st.shape,
    };
    let mut c = rgb32(b.rgb);
    if egui::color_picker::color_picker_color32(ui, &mut c, egui::color_picker::Alpha::Opaque) {
        b.rgb = [c.r(), c.g(), c.b()];
    }
    ui.add(egui::Slider::new(&mut b.width, 1.0..=40.0).suffix(" px"));
}

fn bar_centre(st: &mut EditorState, ui: &mut egui::Ui, bar: &mut Bar) {
    ui.spacing_mut().item_spacing.x = 4.0;
    let before = st.tool;
    let tools = [
        (
            Tool::Pen,
            ui::PEN,
            Some((ui::PEN_FILLED, rgb32(st.pen.rgb))),
            "Pen",
            true,
        ),
        (
            Tool::Highlighter,
            ui::HIGHLIGHTER,
            Some((ui::HIGHLIGHTER_FILLED, rgb32(st.hl.rgb))),
            "Highlighter",
            true,
        ),
        (Tool::Eraser, ui::ERASER, None, "Eraser", false),
        (Tool::Shapes, ui::SHAPES, None, "Shapes", true),
    ];
    for (t, ic, ink, tip, has_flyout) in tools {
        let selected = st.tool == t;
        let r = ui::tool_button(ui, ic, ink, selected, has_flyout, tip);
        if r.clicked() && !selected {
            st.tool = t;
        }
        if has_flyout && st.tool == t {
            // A second click on the selected tool opens or closes its flyout.
            let toggle = (r.clicked() && selected).then_some(egui::SetOpenCommand::Toggle);
            egui::Popup::from_response(&r)
                .open_memory(toggle)
                .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
                .show(|ui| flyout(st, ui, t));
        }
    }
    tool_changed(st, before);
    ui::separator(ui);
    let crop = st.tool == Tool::Crop;
    if ui::tool_button(ui, ui::CROP, None, crop, false, "Crop").clicked() && !crop {
        (st.prev_tool, st.tool, st.draft) = (st.tool, Tool::Crop, None);
        st.crop_draft = st.doc.crop();
    }
    if crop {
        bar.apply |= ui::icon_button(ui, ui::CHECKMARK, "Apply (Enter)").clicked();
        bar.cancel |= ui::icon_button(ui, ui::DISMISS, "Cancel (Esc)").clicked();
        return; // text, undo and redo are off in crop mode
    }
    let text = st.tool == Tool::Text;
    let clicked =
        ui::tool_button(ui, ui::TEXT_ACTIONS, None, text, false, "Text actions").clicked();
    if clicked && !text {
        st.tool = Tool::Text;
        tool_changed(st, Tool::Crop); // any change: clears the draft and shows the text summary
    } else if clicked {
        retry_failed_text(st);
    }
    ui::separator(ui);
    ui.add_enabled_ui(st.doc.can_undo(), |ui| {
        bar.undo |= ui::icon_button(ui, ui::UNDO, "Undo (Ctrl+Z)").clicked();
    });
    ui.add_enabled_ui(st.doc.can_redo(), |ui| {
        bar.redo |= ui::icon_button(ui, ui::REDO, "Redo (Ctrl+Y)").clicked();
    });
}

fn bar_right(st: &mut EditorState, ui: &mut egui::Ui, bar: &mut Bar) {
    ui.spacing_mut().item_spacing.x = 4.0;
    bar.save |= ui::icon_button(ui, ui::SAVE, "Save (Ctrl+S)").clicked();
    bar.copy |= ui::icon_button(ui, ui::COPY, "Copy (Ctrl+C)").clicked();
    ui::separator(ui);
    ui::icon_menu_button(ui, ui::MORE, "More", |ui| {
        if ui::menu_item(ui, Some(ui::ABOUT), "About", false).clicked() {
            st.about = true;
        }
    });
}

/// `handing_off`: New was pressed and the window is about to close. Shortcuts and Copy are ignored then.
pub fn ui(
    st: &mut EditorState,
    ui: &mut egui::Ui,
    clip: &mut Clip,
    cfg: &Config,
    handing_off: bool,
) -> EditorAction {
    let ctx = ui.ctx().clone();
    let mut action = EditorAction::None;
    if let Some(e) = clip.take_error() {
        st.copied = None; // the serving thread failed, so the snip is not on the clipboard
        st.status = e;
    }
    let owns = clip.owns();
    if idle_copy_due(
        cfg.auto_copy,
        owns,
        st.copy_tried_rev,
        st.doc.rev,
        st.doc.changed.elapsed(),
    ) {
        st.copy_current(&ctx, clip, false, true); // idle copies never ask to be kept in clipboard history
    } else if cfg.auto_copy && owns && st.copy_tried_rev != Some(st.doc.rev) {
        ctx.request_repaint_after(Duration::from_millis(250)); // wake up for the idle re-copy
    }
    if st.target.is_none() {
        // `--mode full` starts here without a morph. A new window may not know its monitor on frame 1:
        // wait for it (up to 1 s), then fit with the 900x600 ceiling.
        let started = *st.started.get_or_insert_with(Instant::now);
        if ctx.input(|i| i.viewport().monitor_size.is_some())
            || started.elapsed() > Duration::from_secs(1)
        {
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
        ui.input_mut(|i| {
            (
                i.events.iter().any(|e| matches!(e, Event::Copy)),
                i.consume_key(Modifiers::COMMAND, Key::S),
            )
        })
    } else {
        (false, false)
    };
    let save = save_key;
    let (mut undo, mut redo, mut apply, mut cancel, mut new) = (false, false, false, false, false);
    let can_new = st.save_rx.is_none() && !handing_off && !st.confirm_close; // a pending save would be dropped
    if keys && can_new {
        new = ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::N));
    }
    if keys && st.tool == Tool::Crop {
        (apply, cancel) = ui.input_mut(|i| {
            (
                i.consume_key(Modifiers::NONE, Key::Enter),
                i.consume_key(Modifiers::NONE, Key::Escape),
            )
        });
    }
    if keys && st.draft.is_none() && st.tool != Tool::Crop {
        // Shift variant first: consume_key ignores extra Shift, so Ctrl+Z would also match Ctrl+Shift+Z.
        let (r1, u, r2) = ui.input_mut(|i| {
            (
                i.consume_key(Modifiers::COMMAND | Modifiers::SHIFT, Key::Z),
                i.consume_key(Modifiers::COMMAND, Key::Z),
                i.consume_key(Modifiers::COMMAND, Key::Y),
            )
        });
        (undo, redo) = (u, r1 || r2);
    }
    // Left, centre and right groups sit at fixed x positions, so nothing moves when crop mode swaps buttons.
    let row_w = ui.available_width() - 2.0 * ui::PAD_X;
    let start = ui::bar_layout(row_w, LEFT_W, CENTRE_W, RIGHT_W);
    let panel = egui::Panel::top("editor_bar").frame(ui::bar_frame(ui.visuals()));
    let panel = match start {
        Some(_) => panel.exact_size(ui::BAR_H),
        None => panel.min_size(ui::BAR_H), // too narrow: the row wraps and may grow
    };
    let mut bar = Bar {
        new,
        save,
        undo,
        redo,
        apply,
        cancel,
        copy: copy_ev,
    };
    panel.show(ui, |ui| {
        if let Some(start) = start {
            ui.horizontal_centered(|ui| {
                let x0 = ui.cursor().min.x;
                bar_left(st, ui, &mut bar, can_new, cfg);
                skip_to(ui, x0 + start);
                bar_centre(st, ui, &mut bar);
                skip_to(ui, x0 + row_w - RIGHT_W);
                bar_right(st, ui, &mut bar);
            });
        } else {
            ui.horizontal_wrapped(|ui| {
                bar_left(st, ui, &mut bar, can_new, cfg);
                bar_centre(st, ui, &mut bar);
                bar_right(st, ui, &mut bar);
            });
        }
    });
    let Bar {
        new,
        save,
        undo,
        redo,
        apply,
        cancel,
        copy,
    } = bar;
    if copy {
        st.copy_current(&ctx, clip, cfg.clipboard_history, false);
    }
    if st.tool == Tool::Crop && (apply || cancel) {
        if apply && let Some(r) = crop_to_apply(st.crop_draft, st.doc.crop()) {
            st.doc.push(Op::Crop(r));
        }
        (st.tool, st.crop_draft) = (st.prev_tool, None);
    } else if st.tool != Tool::Crop && undo {
        st.doc.undo();
    } else if st.tool != Tool::Crop && redo {
        st.doc.redo();
    }
    st.text_frame(&ctx);
    if new && can_new {
        st.flush(&ctx, clip, cfg); // before the prompt check, as for Close
        if st.needs_discard_prompt() {
            (st.confirm_close, st.new_after_discard) = (true, true);
        } else {
            action = EditorAction::New;
        }
    }
    let p = ui::pal(ui.visuals());
    egui::Panel::bottom("editor_status")
        .frame(
            egui::Frame::new()
                .fill(p.bar)
                .inner_margin(egui::Margin::symmetric(ui::PAD_X as i8, 4)),
        )
        .exact_size(STATUS_H)
        .show(ui, |ui| {
            let crop = st.doc.crop();
            let owed = st.tool == Tool::Text && st.ocr.done.as_ref().map(|d| d.0) != Some(crop);
            if owed {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(
                        egui::RichText::new("Finding text\u{2026}")
                            .size(12.0)
                            .color(p.text_dim),
                    );
                });
            } else {
                ui.label(egui::RichText::new(&st.status).size(12.0).color(p.text_dim));
            }
        });
    egui::CentralPanel::default()
        .frame(ui::canvas_frame(ui.visuals()).inner_margin(ui::CANVAS_PAD))
        .show(ui, |ui| {
            st.fresh(&ctx);
            let Some(tex) = st.tex.clone() else { return };
            let ppp = ctx.pixels_per_point();
            let [bw, bh] = [st.doc.base.width() as f32, st.doc.base.height() as f32];
            let full = PxRect {
                x: 0,
                y: 0,
                w: st.doc.base.width(),
                h: st.doc.base.height(),
            };
            // Crop mode shows the whole image so the rectangle can be redrawn; otherwise only the active crop.
            let area = if st.tool == Tool::Crop {
                full
            } else {
                st.doc.crop().unwrap_or(full)
            };
            let (cx, cy, cw, ch) = (area.x as f32, area.y as f32, area.w as f32, area.h as f32);
            let uv = Rect::from_min_max(
                egui::pos2(cx / bw, cy / bh),
                egui::pos2((cx + cw) / bw, (cy + ch) / bh),
            );
            let avail = ui.available_rect_before_wrap();
            let nat = Vec2::new(cw, ch) / ppp;
            let scale = (avail.width() / nat.x).min(avail.height() / nat.y).min(1.0);
            let shown = Rect::from_center_size(avail.center(), nat * scale);
            ui.painter()
                .image(tex.id(), shown, uv, egui::Color32::WHITE);
            let sense = if st.tool == Tool::Text {
                Sense::click()
            } else {
                Sense::drag()
            };
            let resp = ui.interact(shown, Id::unique("snip_canvas"), sense);
            canvas_input(st, ui, &resp, shown, area);
            if st.tool == Tool::Text {
                text_bar(st, &ctx, clip, cfg, shown, handing_off);
                text_canvas(
                    st,
                    ui,
                    &resp,
                    shown,
                    area,
                    (!handing_off).then_some((clip, cfg)),
                );
            }
            if let Some(d) = &st.draft {
                paint_draft(&ui.painter_at(shown), d, shown, area);
            }
            if st.tool == Tool::Crop
                && let Some(r) = st.crop_draft
            {
                paint_crop(&ui.painter_at(shown), r, shown, area);
            }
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
                (st.confirm_close, st.new_after_discard) = (true, false); // the X, not New, raised this prompt
            }
            CloseAction::Block => {
                ctx.send_viewport_cmd(VC::CancelClose);
                st.status = "Finish or cancel the save dialog first".into();
            }
        }
    }
    crate::about::show(&ctx, &mut st.about, &cfg.hotkey);
    if st.confirm_close {
        let p = ui::pal(&ctx.global_style().visuals);
        let r = egui::Modal::new(Id::unique("discard"))
            .frame(crate::about::modal_frame(&ctx, p))
            .show(&ctx, |ui| {
                ui.set_width(320.0);
                ui.spacing_mut().item_spacing = egui::vec2(8.0, 8.0);
                crate::about::semibold(ui, "Discard this snip?", p);
                ui.label(egui::RichText::new("It was not copied or saved.").color(p.text_dim));
                ui.add_space(12.0);
                // right_to_left: the first button added sits at the right edge
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui::icon_text_button(
                        ui,
                        ui::ERASER,
                        Some(p.accent),
                        "Discard",
                        "Discard the snip",
                    )
                    .clicked()
                    {
                        st.discard_confirmed = true;
                        if st.new_after_discard {
                            (st.confirm_close, st.new_after_discard) = (false, false);
                            action = EditorAction::New;
                        } else {
                            ctx.send_viewport_cmd(VC::Close);
                        }
                    }
                    if ui::icon_text_button(ui, ui::DISMISS, None, "Cancel", "Keep the snip (Esc)")
                        .clicked()
                    {
                        (st.confirm_close, st.new_after_discard) = (false, false);
                    }
                });
            });
        if r.should_close() {
            (st.confirm_close, st.new_after_discard) = (false, false);
        }
    }
    action
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    fn cfg(auto_copy: bool) -> Config {
        Config {
            auto_copy,
            ..Config::default()
        }
    }

    fn tmp(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("snipfast-editor-{}-{tag}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn editor_size_fits_image_and_clamps() {
        let mon = Some(Vec2::new(1536.0, 864.0));
        let (pad_x, pad_y) = (48.0, ui::BAR_H + STATUS_H + 48.0);
        // 500x375 px at 1.25 = 400x300 pt + bars and padding; the toolbar width is the floor.
        assert_eq!(
            editor_size([500, 375], 1.25, mon),
            Vec2::new(EDITOR_BAR_MIN_W, 300.0 + pad_y)
        );
        // Wider than the toolbar: the image decides.
        assert_eq!(
            editor_size([1000, 375], 1.0, mon),
            Vec2::new(1000.0 + pad_x, 375.0 + pad_y)
        );
        // Big image: 80% of the monitor.
        assert_eq!(
            editor_size([1920, 1080], 1.25, mon),
            Vec2::new(1536.0 * 0.8, 864.0 * 0.8)
        );
        // Tiny image: the toolbar width and the minimum height.
        assert_eq!(
            editor_size([10, 10], 1.0, mon),
            Vec2::new(EDITOR_BAR_MIN_W, 320.0)
        );
        // Unknown monitor: fixed ceiling.
        assert_eq!(
            editor_size([4000, 4000], 1.0, None),
            Vec2::new(900.0, 600.0)
        );
    }

    #[test]
    fn editor_size_on_a_small_monitor_is_80_percent_wide_at_most() {
        let mon = Some(Vec2::new(800.0, 600.0));
        let s = editor_size([10, 10], 1.0, mon);
        assert_eq!(
            s.x, 640.0,
            "the toolbar wraps instead of overflowing the screen"
        );
        const { assert!(EDITOR_BAR_MIN_W > 640.0) };
        assert_eq!(editor_size([4000, 4000], 1.0, mon), Vec2::new(640.0, 480.0));
    }

    fn state() -> EditorState {
        let img = RgbaImage::from_pixel(8, 8, Rgba([1, 2, 3, 255]));
        EditorState::new(img, &cfg(false), &mut Clip::default(), Mode::Rect, 0) // auto_copy off: never touches the clipboard
    }
    fn edit(st: &mut EditorState) {
        st.doc.push(ops::Op::Crop(crate::shot::PxRect {
            x: 0,
            y: 0,
            w: 4,
            h: 4,
        }));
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
        assert_eq!(
            close_action(&st, true),
            CloseAction::Allow,
            "prompt due, still allowed"
        );
        st.save_rx = Some(mpsc::channel().1);
        assert_eq!(
            close_action(&st, true),
            CloseAction::Allow,
            "handoff beats a pending save"
        );
        assert_eq!(close_action(&st, false), CloseAction::Block);
    }

    #[test]
    fn idle_copy_due_rules() {
        let (s0, s1, s2) = (
            Duration::ZERO,
            Duration::from_secs(1),
            Duration::from_secs(2),
        );
        assert!(idle_copy_due(true, true, None, 1, s1));
        assert!(idle_copy_due(true, true, Some(0), 1, s2));
        assert!(!idle_copy_due(false, true, None, 1, s2), "auto_copy off");
        assert!(
            !idle_copy_due(true, false, None, 1, s2),
            "clipboard no longer ours"
        );
        assert!(
            !idle_copy_due(true, true, Some(1), 1, s2),
            "already tried (or failed): no retry loop"
        );
        assert!(!idle_copy_due(true, true, None, 1, s0), "still editing");
        assert!(!idle_copy_due(
            true,
            true,
            None,
            1,
            Duration::from_millis(999)
        ));
    }

    #[test]
    fn flush_copy_rules() {
        // auto_copy off, or not our clipboard: never.
        assert_eq!(flush_copy(false, true, 3, None, true), None);
        assert_eq!(flush_copy(true, true, 3, None, false), None);
        assert_eq!(flush_copy(true, true, 3, Some((2, true)), false), None);
        // Current rev not copied yet: copy with the user's history setting.
        assert_eq!(flush_copy(true, true, 3, Some((2, true)), true), Some(true));
        assert_eq!(
            flush_copy(true, false, 3, Some((2, false)), true),
            Some(false)
        );
        assert_eq!(
            flush_copy(true, false, 3, None, true),
            Some(false),
            "failed copy: try again at close"
        );
        // Idle copy of this rev (history excluded) + history wanted: one more copy with history.
        assert_eq!(
            flush_copy(true, true, 3, Some((3, false)), true),
            Some(true)
        );
        assert_eq!(
            flush_copy(true, false, 3, Some((3, false)), true),
            None,
            "history not wanted"
        );
        // Already copied with history.
        assert_eq!(flush_copy(true, true, 3, Some((3, true)), true), None);
    }

    #[test]
    fn rev1_a_flushed_stroke_closes_without_a_prompt() {
        let mut st = state();
        edit(&mut st);
        assert_eq!(
            close_action(&st, false),
            CloseAction::Prompt,
            "before the flush"
        );
        let hist = flush_copy(true, true, st.doc.rev, st.copied, true)
            .expect("the new rev is owed a copy");
        st.copied = Some((st.doc.rev, hist)); // what start_copy records (no real clipboard in tests)
        assert_eq!(close_action(&st, false), CloseAction::Allow);
    }

    /// One headless frame of `ui` (auto_copy off: the clipboard is never touched). Never inject `Event::Copy` here.
    fn frame(st: &mut EditorState, events: Vec<Event>, close: bool, handing_off: bool) {
        let ctx = egui::Context::default();
        ui::install(&ctx);
        let mut raw = egui::RawInput {
            events,
            ..Default::default()
        };
        if close {
            let info = egui::ViewportInfo {
                events: vec![egui::ViewportEvent::Close],
                ..Default::default()
            };
            raw.viewports.insert(egui::ViewportId::ROOT, info);
        }
        let (mut clip, cfg) = (Clip::default(), cfg(false));
        let out = ctx.run_ui(raw, |u| {
            ui(st, u, &mut clip, &cfg, handing_off);
        });
        out.drop_without_applying_deltas();
    }
    fn ctrl_z() -> Vec<Event> {
        vec![Event::Key {
            key: Key::Z,
            physical_key: Some(Key::Z),
            pressed: true,
            repeat: false,
            modifiers: Modifiers::COMMAND,
        }]
    }

    #[test]
    fn shortcuts_are_ignored_while_handing_off() {
        let mut st = state();
        edit(&mut st);
        let rev = st.doc.rev;
        frame(&mut st, ctrl_z(), false, true);
        assert_eq!(st.doc.rev, rev, "Ctrl+Z during a handoff changes nothing");
        frame(&mut st, ctrl_z(), false, false);
        assert_ne!(st.doc.rev, rev, "the same key outside a handoff does undo");
    }

    #[test]
    fn closing_while_the_new_prompt_is_open_makes_discard_a_close() {
        let mut st = state();
        (st.confirm_close, st.new_after_discard) = (true, true); // the prompt from + New
        frame(&mut st, vec![], true, false);
        assert!(
            st.confirm_close && !st.new_after_discard,
            "Discard now closes the window, it does not start a snip"
        );
    }

    #[test]
    fn fresh_renders_only_when_the_rev_changed() {
        let ctx = egui::Context::default();
        let mut st = state();
        st.fresh(&ctx);
        assert!(st.tex.is_some());
        assert_eq!(st.rendered_rev, Some(0));
        assert!(
            st.rendered.is_none(),
            "rev 0 keeps no second copy of the base"
        );
        assert!(
            matches!(st.flat(&ctx), Cow::Borrowed(_)),
            "no crop: no copy"
        );
        let base = st.doc.base.clone();
        assert!(*st.flat(&ctx) == base);
        st.doc.push(ops::Op::Stroke {
            pts: vec![[3.0, 3.0]],
            color: [255, 0, 0, 255],
            width: 4.0,
        });
        assert_ne!(st.rendered_rev, Some(st.doc.rev));
        let px = st.flat(&ctx).get_pixel(3, 3).0;
        assert_eq!(
            st.rendered_rev,
            Some(st.doc.rev),
            "flat never returns a stale image"
        );
        assert_eq!(px, [255, 0, 0, 255]);
        assert_eq!(st.img_px(), [8, 8]);
        assert!(st.doc.undo());
        assert_eq!(
            st.flat(&ctx).get_pixel(3, 3).0,
            [1, 2, 3, 255],
            "undone to no ops: re-rendered"
        );
        assert_eq!(st.rendered_rev, Some(st.doc.rev));
        edit(&mut st);
        assert_eq!(st.flat(&ctx).dimensions(), (4, 4), "cropped");
        assert_eq!(st.img_px(), [4, 4]);
    }

    #[test]
    fn texture_is_downscaled_for_display_only_above_the_gpu_limit() {
        let ctx = egui::Context::default();
        let raw = egui::RawInput {
            max_texture_side: Some(1024),
            ..Default::default()
        };
        ctx.run_ui(raw, |_| {}).drop_without_applying_deltas();
        let img = RgbaImage::from_pixel(1100, 1100, Rgba([1, 2, 3, 255])); // egui's font atlas needs a limit of at least 1024
        let mut st = EditorState::new(img, &cfg(false), &mut Clip::default(), Mode::Rect, 0);
        st.fresh(&ctx);
        assert_eq!(
            st.tex.as_ref().unwrap().resolution(),
            [1024, 1024],
            "display copy"
        );
        assert_eq!(
            st.flat(&ctx).dimensions(),
            (1100, 1100),
            "copy and save keep every pixel"
        );
        assert_eq!(st.img_px(), [1100, 1100]);
    }

    fn line(x: u32, y: u32, w: u32, h: u32) -> ocr::Line {
        ocr::Line {
            text: "t".into(),
            rect: PxRect { x, y, w, h },
        }
    }

    fn rect(x: u32) -> Option<PxRect> {
        Some(PxRect {
            x,
            y: 0,
            w: 5,
            h: 5,
        })
    }

    #[test]
    fn poll_rules() {
        let (a, b) = (rect(1), rect(2));
        let ok = || Ok(Ok(vec![line(0, 0, 1, 1)]));
        assert!(matches!(
            poll(Err(TryRecvError::Empty), a, a, false),
            Poll::Wait
        ));
        assert!(matches!(poll(ok(), a, a, false), Poll::Keep(Ok(l)) if l.len() == 1));
        assert!(
            matches!(poll(ok(), a, b, false), Poll::Drop),
            "result for another crop"
        );
        // A failure for this crop is kept, so it is not retried; for another crop it is dropped.
        assert!(matches!(
            poll(Ok(Err("x".into())), a, a, false),
            Poll::Keep(Err(_))
        ));
        assert!(matches!(poll(Ok(Err("x".into())), a, b, false), Poll::Drop));
        assert!(matches!(
            poll(Err(TryRecvError::Disconnected), a, a, false),
            Poll::Keep(Err(_))
        ));
        assert!(matches!(
            poll(Err(TryRecvError::Disconnected), a, b, false),
            Poll::Drop
        ));
        // Cancelled runs never become the answer, even if the crop matches again (undo).
        let cancelled = Ok(Err("Text detection cancelled".into()));
        assert!(
            matches!(poll(cancelled, a, a, true), Poll::Drop),
            "cancelled, same crop"
        );
        assert!(
            matches!(poll(ok(), a, b, true), Poll::Drop),
            "cancelled, stale crop"
        );
        assert!(matches!(
            poll(Err(TryRecvError::Empty), a, a, true),
            Poll::Drop
        ));
    }

    #[test]
    fn start_due_rules() {
        let (a, b) = (rect(1), rect(2));
        assert!(start_due(true, None, a, false), "nothing done yet");
        assert!(start_due(true, Some(b), a, false), "done for another crop");
        assert!(
            start_due(true, Some(None), a, false),
            "done for the full image, crop now set"
        );
        assert!(
            !start_due(true, Some(a), a, false),
            "done for this crop (a failure too)"
        );
        assert!(!start_due(true, None, a, true), "one run at a time");
        assert!(!start_due(false, None, a, false), "only in the Text tool");
        assert!(start_due(true, None, None, false));
    }

    #[test]
    fn lines_word_pluralises() {
        assert_eq!(
            (lines_word(1), lines_word(2)),
            ("1 line".into(), "2 lines".into())
        );
    }

    #[test]
    fn line_at_hits_and_misses() {
        let lines = [line(10, 10, 20, 5), line(10, 30, 20, 5)];
        assert_eq!(line_at(&lines, [10.0, 10.0]), Some(0));
        assert_eq!(line_at(&lines, [29.9, 14.9]), Some(0));
        assert_eq!(line_at(&lines, [30.0, 12.0]), None, "right edge is outside");
        assert_eq!(
            line_at(&lines, [15.0, 15.0]),
            None,
            "bottom edge is outside"
        );
        assert_eq!(line_at(&lines, [15.0, 32.0]), Some(1));
        assert_eq!(line_at(&lines, [0.0, 0.0]), None);
        assert_eq!(line_at(&[], [1.0, 1.0]), None);
    }

    #[test]
    fn after_text_copy_brings_back_the_prompt() {
        let mut st = state();
        st.copied = Some((st.doc.rev, true));
        assert!(!st.needs_discard_prompt());
        after_text_copy(&mut st.copied, &Err("no display".into()));
        assert!(
            !st.needs_discard_prompt(),
            "a failed text copy changes nothing"
        );
        after_text_copy(&mut st.copied, &Ok(()));
        assert!(
            st.needs_discard_prompt(),
            "the image is no longer on the clipboard"
        );
    }

    #[test]
    fn text_tool_runs_once_per_crop_and_keeps_the_result() {
        // 8x8 is under the OCR minimum: no engine is started.
        let mut st = state();
        st.tool = Tool::Text;
        let wait = |st: &mut EditorState| {
            for _ in 0..200 {
                frame(st, vec![], false, false);
                if st.ocr.worker.is_none() {
                    return;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            panic!("the worker never finished");
        };
        let done_for = |st: &EditorState| st.ocr.done.as_ref().map(|d| d.0);
        wait(&mut st);
        assert_eq!(done_for(&st), Some(None));
        assert!(st.ocr.lines(None).is_some_and(|l| l.is_empty()));
        assert_eq!(st.status, "No text found");
        // Cropping makes the result stale; the next frames run again for the new crop.
        edit(&mut st);
        assert!(st.ocr.lines(st.doc.crop()).is_none());
        wait(&mut st);
        assert_eq!(done_for(&st), Some(st.doc.crop()));
        // Undo back to the full image: that result was replaced, so it runs again (once).
        st.doc.undo();
        wait(&mut st);
        assert_eq!(done_for(&st), Some(None));
    }

    #[test]
    fn clicking_text_again_retries_only_a_failed_run() {
        let mut st = state();
        st.tool = Tool::Text;
        let wait = |st: &mut EditorState| {
            for _ in 0..200 {
                frame(st, vec![], false, false);
                if st.ocr.worker.is_none() {
                    return;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            panic!("the worker never finished");
        };
        wait(&mut st);
        retry_failed_text(&mut st);
        assert!(st.ocr.done.is_some(), "a successful result stays");
        st.ocr.done = Some((None, Err("failed".into())));
        retry_failed_text(&mut st);
        assert!(st.ocr.done.is_none(), "a failed result is cleared");
        wait(&mut st);
        assert!(
            st.ocr.done.as_ref().is_some_and(|d| d.1.is_ok()),
            "and runs again"
        );
    }

    #[test]
    fn auto_copy_keeps_the_text_summary_but_a_manual_copy_does_not() {
        let mut st = state();
        st.tool = Tool::Text;
        st.ocr.done = Some((st.doc.crop(), Ok(vec![])));
        st.note_copy(Ok(()), false, true);
        assert_eq!(st.status, "No text found");
        st.note_copy(Ok(()), false, false);
        assert_eq!(st.status, "Copied");
    }

    #[test]
    fn to_screen_inverts_to_image_px_with_a_crop_offset() {
        let area = PxRect {
            x: 30,
            y: 20,
            w: 200,
            h: 100,
        };
        let mon = MonRect {
            x: area.x,
            y: area.y,
            w: area.w,
            h: area.h,
        };
        let shown = Rect::from_min_size(egui::pos2(50.0, 40.0), Vec2::new(100.0, 50.0)); // half size
        for p in [
            egui::pos2(50.0, 40.0),
            egui::pos2(75.5, 61.25),
            egui::pos2(150.0, 90.0),
        ] {
            let px = to_image_px(p, shown, &mon);
            let back = to_screen(px, shown, area);
            assert!((back - p).length() < 1e-3, "{p:?} -> {px:?} -> {back:?}");
        }
        assert_eq!(
            to_image_px(egui::pos2(50.0, 40.0), shown, &mon),
            [30.0, 20.0]
        );
        assert_eq!(
            to_screen([230.0, 120.0], shown, area),
            egui::pos2(150.0, 90.0)
        );
    }

    #[test]
    fn crop_to_apply_ignores_no_op_applies() {
        let r = |x| PxRect {
            x,
            y: 0,
            w: 5,
            h: 5,
        };
        assert_eq!(crop_to_apply(None, None), None, "Apply without a drag");
        assert_eq!(crop_to_apply(None, Some(r(1))), None);
        assert_eq!(
            crop_to_apply(Some(r(1)), Some(r(1))),
            None,
            "same as the active crop"
        );
        assert_eq!(crop_to_apply(Some(r(2)), Some(r(1))), Some(r(2)));
        assert_eq!(crop_to_apply(Some(r(2)), None), Some(r(2)));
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
        assert_eq!(
            save_to(&img, &d.join("fresh")).unwrap(),
            d.join("fresh.png")
        );
        std::fs::remove_dir_all(&d).unwrap();
    }
}
