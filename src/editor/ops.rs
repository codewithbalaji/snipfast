//! The editor's document: the base image plus a list of ops (strokes, shapes, erases, crops) with undo and redo.
//! All coordinates are base-image px (uncropped).
use crate::shot::PxRect;
use image::RgbaImage;
use std::time::Instant;

pub const HL_ALPHA: u8 = 110;
const MAX_POINTS: usize = 50_000;
const ELLIPSE_SEGMENTS: usize = 48;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum ShapeKind {
    Rect,
    Ellipse,
    Line,
    Arrow,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Op {
    /// Pen: alpha 255. Highlighter: alpha `HL_ALPHA`.
    Stroke {
        pts: Vec<[f32; 2]>,
        color: [u8; 4],
        width: f32,
    },
    Shape {
        kind: ShapeKind,
        a: [f32; 2],
        b: [f32; 2],
        color: [u8; 4],
        width: f32,
    },
    /// Hides `ops[i]` (i is before this op's own index).
    Erase(usize),
    /// The last active crop wins; an earlier crop is not destroyed, so a larger re-crop can expand.
    Crop(PxRect),
}

pub struct Doc {
    pub base: RgbaImage,
    opaque: bool,
    ops: Vec<Op>,
    /// `ops[..len]` are active; the rest is the redo tail.
    len: usize,
    pub rev: u64,
    pub changed: Instant,
}

impl Doc {
    pub fn new(base: RgbaImage) -> Doc {
        let opaque = base.pixels().all(|p| p.0[3] == 255);
        Doc {
            base,
            opaque,
            ops: Vec::new(),
            len: 0,
            rev: 0,
            changed: Instant::now(),
        }
    }

    /// Every base pixel has alpha 255 (so `render` can skip the premultiply loops).
    pub fn opaque(&self) -> bool {
        self.opaque
    }

    fn bump(&mut self) {
        self.rev += 1;
        self.changed = Instant::now();
    }

    pub fn push(&mut self, op: Op) {
        self.ops.truncate(self.len);
        self.ops.push(op);
        self.len += 1;
        self.bump();
    }

    pub fn undo(&mut self) -> bool {
        let ok = self.can_undo();
        if ok {
            self.len -= 1;
            self.bump();
        }
        ok
    }

    pub fn redo(&mut self) -> bool {
        let ok = self.can_redo();
        if ok {
            self.len += 1;
            self.bump();
        }
        ok
    }

    pub fn can_undo(&self) -> bool {
        self.len > 0
    }

    pub fn can_redo(&self) -> bool {
        self.len < self.ops.len()
    }

    pub fn crop(&self) -> Option<PxRect> {
        self.ops[..self.len]
            .iter()
            .rev()
            .find_map(|o| if let Op::Crop(r) = o { Some(*r) } else { None })
    }

    /// Visible Stroke/Shape ops with their index, in paint order. Skips Erase, Crop and erased ops.
    pub fn drawn(&self) -> impl Iterator<Item = (usize, &Op)> {
        let mut hidden = vec![false; self.len];
        for o in &self.ops[..self.len] {
            if let Op::Erase(i) = o
                && let Some(h) = hidden.get_mut(*i)
            {
                *h = true;
            }
        }
        self.ops[..self.len]
            .iter()
            .enumerate()
            .filter(move |(i, o)| !hidden[*i] && matches!(o, Op::Stroke { .. } | Op::Shape { .. }))
    }

    /// Topmost drawn op whose outline passes within `tol + width / 2` of `p`.
    pub fn hit_test(&self, p: [f32; 2], tol: f32) -> Option<usize> {
        let hit = |op: &Op| {
            let width = match op {
                Op::Stroke { width, .. } | Op::Shape { width, .. } => *width,
                _ => 0.0,
            };
            let reach = tol + width / 2.0;
            outline(op).iter().any(|line| match line.as_slice() {
                [] => false,
                [q] => dist(p, *q) <= reach,
                _ => line.windows(2).any(|w| seg_dist(p, w[0], w[1]) <= reach),
            })
        };
        self.drawn().filter(|(_, o)| hit(o)).map(|(i, _)| i).last()
    }
}

/// Add a point unless it moved less than 1 px from the last one. Capped against runaway drags.
pub fn push_point(pts: &mut Vec<[f32; 2]>, p: [f32; 2]) {
    if pts.len() < MAX_POINTS
        && p.iter().all(|v| v.is_finite())
        && pts.last().is_none_or(|l| dist(*l, p) >= 1.0)
    {
        pts.push(p);
    }
}

/// Tips of the two arrow-head strokes, which start at `b`. Length max(4 * width, 12), +-28 degrees from the shaft.
pub fn arrow_head(a: [f32; 2], b: [f32; 2], width: f32) -> [[f32; 2]; 2] {
    let (dx, dy) = (a[0] - b[0], a[1] - b[1]); // from the tip back along the shaft
    let d = dx.hypot(dy);
    if d == 0.0 {
        return [b, b];
    }
    let len = (4.0 * width).max(12.0);
    let (ux, uy) = (dx / d * len, dy / d * len);
    let rot = |deg: f32| {
        let (s, c) = deg.to_radians().sin_cos();
        [b[0] + ux * c - uy * s, b[1] + ux * s + uy * c]
    };
    [rot(28.0), rot(-28.0)]
}

/// Polylines (base px) that make up the op. Shared by hit-testing and the draft preview.
pub fn outline(op: &Op) -> Vec<Vec<[f32; 2]>> {
    match op {
        Op::Stroke { pts, .. } => vec![pts.clone()],
        Op::Shape {
            kind, a, b, width, ..
        } => {
            let (x0, x1) = (a[0].min(b[0]), a[0].max(b[0]));
            let (y0, y1) = (a[1].min(b[1]), a[1].max(b[1]));
            match kind {
                ShapeKind::Rect => vec![vec![[x0, y0], [x1, y0], [x1, y1], [x0, y1], [x0, y0]]],
                ShapeKind::Ellipse => {
                    let (cx, cy, rx, ry) = (
                        (x0 + x1) / 2.0,
                        (y0 + y1) / 2.0,
                        (x1 - x0) / 2.0,
                        (y1 - y0) / 2.0,
                    );
                    // 48 segments, closed (49 points, first == last), so there is no gap to slip through.
                    let mut pts: Vec<[f32; 2]> = (0..=ELLIPSE_SEGMENTS)
                        .map(|i| {
                            let t = std::f32::consts::TAU * i as f32 / ELLIPSE_SEGMENTS as f32;
                            [cx + rx * t.cos(), cy + ry * t.sin()]
                        })
                        .collect();
                    pts[ELLIPSE_SEGMENTS] = pts[0]; // sin(TAU) is not exactly 0
                    vec![pts]
                }
                ShapeKind::Line => vec![vec![*a, *b]],
                ShapeKind::Arrow => {
                    let [h0, h1] = arrow_head(*a, *b, *width);
                    vec![vec![*a, *b], vec![*b, h0], vec![*b, h1]]
                }
            }
        }
        Op::Erase(_) | Op::Crop(_) => Vec::new(),
    }
}

fn dist(p: [f32; 2], q: [f32; 2]) -> f32 {
    (p[0] - q[0]).hypot(p[1] - q[1])
}

fn seg_dist(p: [f32; 2], a: [f32; 2], b: [f32; 2]) -> f32 {
    let (vx, vy) = (b[0] - a[0], b[1] - a[1]);
    let l2 = vx * vx + vy * vy;
    let t = if l2 == 0.0 {
        0.0
    } else {
        (((p[0] - a[0]) * vx + (p[1] - a[1]) * vy) / l2).clamp(0.0, 1.0)
    };
    dist(p, [a[0] + t * vx, a[1] + t * vy])
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    const RED: [u8; 4] = [255, 0, 0, 255];

    fn doc() -> Doc {
        Doc::new(RgbaImage::from_pixel(100, 80, Rgba([10, 20, 30, 255])))
    }
    fn stroke(pts: &[[f32; 2]], width: f32) -> Op {
        Op::Stroke {
            pts: pts.to_vec(),
            color: RED,
            width,
        }
    }
    fn shape(kind: ShapeKind, a: [f32; 2], b: [f32; 2]) -> Op {
        Op::Shape {
            kind,
            a,
            b,
            color: RED,
            width: 4.0,
        }
    }
    fn crop(x: u32) -> Op {
        Op::Crop(PxRect {
            x,
            y: 0,
            w: 10,
            h: 10,
        })
    }
    fn drawn_idx(d: &Doc) -> Vec<usize> {
        d.drawn().map(|(i, _)| i).collect()
    }

    #[test]
    fn push_undo_redo_bump_rev_and_changed() {
        let mut d = doc();
        assert!(!d.can_undo() && !d.can_redo());
        assert!(!d.undo() && !d.redo());
        assert_eq!(d.rev, 0, "a no-op undo/redo changes nothing");
        let t0 = d.changed;
        d.push(stroke(&[[1.0, 1.0], [5.0, 5.0]], 3.0));
        assert_eq!(d.rev, 1);
        assert!(d.changed >= t0);
        assert!(d.can_undo() && !d.can_redo());
        assert!(d.undo());
        assert_eq!(d.rev, 2);
        assert!(!d.can_undo() && d.can_redo());
        assert_eq!(drawn_idx(&d), Vec::<usize>::new());
        assert!(d.redo());
        assert_eq!(d.rev, 3);
        assert_eq!(drawn_idx(&d), vec![0]);
    }

    #[test]
    fn push_after_undo_drops_the_redo_tail() {
        let mut d = doc();
        d.push(crop(1));
        d.push(crop(2));
        d.undo();
        d.push(crop(3));
        assert!(!d.can_redo());
        assert_eq!(d.crop().unwrap().x, 3);
        d.undo();
        assert_eq!(d.crop().unwrap().x, 1);
    }

    #[test]
    fn opaque_flag_follows_alpha() {
        assert!(doc().opaque());
        let mut img = RgbaImage::from_pixel(4, 4, Rgba([1, 2, 3, 255]));
        img.put_pixel(2, 2, Rgba([0, 0, 0, 0]));
        assert!(!Doc::new(img).opaque());
    }

    #[test]
    fn erase_hides_and_undo_restores() {
        let mut d = doc();
        d.push(stroke(&[[1.0, 1.0], [9.0, 9.0]], 3.0));
        d.push(shape(ShapeKind::Line, [0.0, 0.0], [9.0, 0.0]));
        d.push(Op::Erase(0));
        assert_eq!(drawn_idx(&d), vec![1]);
        d.undo();
        assert_eq!(drawn_idx(&d), vec![0, 1]);
        d.redo();
        assert_eq!(drawn_idx(&d), vec![1]);
    }

    #[test]
    fn drawn_skips_erase_and_crop_ops() {
        let mut d = doc();
        d.push(crop(1));
        d.push(stroke(&[[1.0, 1.0], [9.0, 9.0]], 3.0));
        d.push(Op::Erase(1));
        d.push(Op::Erase(99)); // out-of-range index is ignored, not a panic
        assert!(d.drawn().next().is_none());
    }

    #[test]
    fn crop_last_wins_and_undo_restores_previous() {
        let mut d = doc();
        assert_eq!(d.crop(), None);
        d.push(crop(1));
        d.push(stroke(&[[1.0, 1.0], [9.0, 9.0]], 3.0));
        d.push(crop(2));
        assert_eq!(d.crop().unwrap().x, 2);
        d.undo();
        assert_eq!(d.crop().unwrap().x, 1);
        d.undo();
        d.undo();
        assert_eq!(d.crop(), None);
    }

    #[test]
    fn undone_erase_is_dropped_by_a_new_op_and_indices_stay_valid() {
        let mut d = doc();
        d.push(stroke(&[[0.0, 0.0], [9.0, 0.0]], 2.0)); // 0
        d.push(Op::Erase(0)); // 1
        assert_eq!(drawn_idx(&d), Vec::<usize>::new());
        d.undo();
        d.push(stroke(&[[0.0, 5.0], [9.0, 5.0]], 2.0)); // new index 1; the old Erase is gone
        assert_eq!(drawn_idx(&d), vec![0, 1]);
        assert!(!d.can_redo());
    }

    #[test]
    fn undo_of_crop_after_erase_keeps_erase() {
        let mut d = doc();
        d.push(stroke(&[[0.0, 0.0], [9.0, 0.0]], 2.0));
        d.push(Op::Erase(0));
        d.push(crop(3));
        assert_eq!(d.crop().map(|r| r.x), Some(3));
        d.undo();
        assert!(d.crop().is_none());
        assert_eq!(drawn_idx(&d), Vec::<usize>::new());
    }

    #[test]
    fn hit_test_topmost_first_and_tolerance_plus_half_width() {
        let mut d = doc();
        d.push(stroke(&[[0.0, 10.0], [50.0, 10.0]], 4.0)); // 0
        d.push(stroke(&[[0.0, 10.0], [50.0, 10.0]], 4.0)); // 1, same place, on top
        assert_eq!(d.hit_test([25.0, 10.0], 0.0), Some(1));
        // reach = tol + width/2 = 6 + 2
        assert_eq!(d.hit_test([25.0, 17.9], 6.0), Some(1));
        assert_eq!(d.hit_test([25.0, 18.2], 6.0), None);
        d.push(Op::Erase(1));
        assert_eq!(
            d.hit_test([25.0, 10.0], 0.0),
            Some(0),
            "erased ops are ignored"
        );
        d.push(Op::Erase(0));
        assert_eq!(d.hit_test([25.0, 10.0], 0.0), None);
    }

    #[test]
    fn hit_test_rect_hits_the_edge_not_the_interior() {
        let mut d = doc();
        d.push(shape(ShapeKind::Rect, [60.0, 60.0], [10.0, 10.0])); // reversed corners
        assert_eq!(d.hit_test([10.0, 30.0], 3.0), Some(0));
        assert_eq!(d.hit_test([35.0, 35.0], 3.0), None);
    }

    #[test]
    fn hit_test_single_point_stroke() {
        let mut d = doc();
        d.push(stroke(&[[20.0, 20.0]], 6.0));
        assert_eq!(d.hit_test([22.0, 20.0], 0.0), Some(0));
        assert_eq!(d.hit_test([30.0, 20.0], 0.0), None);
    }

    #[test]
    fn arrow_head_is_symmetric_with_the_right_length() {
        let (a, b) = ([0.0, 0.0], [100.0, 0.0]);
        let [h0, h1] = arrow_head(a, b, 2.0); // 4 * 2 < 12 -> 12
        assert!((dist(h0, b) - 12.0).abs() < 1e-3 && (dist(h1, b) - 12.0).abs() < 1e-3);
        assert!(
            (h0[0] - h1[0]).abs() < 1e-3 && (h0[1] + h1[1]).abs() < 1e-3,
            "mirror image about the shaft"
        );
        assert!(h0[0] < b[0], "heads point back along the shaft");
        let angle = ((h0[1] - b[1]).abs() / dist(h0, b)).asin().to_degrees();
        assert!((angle - 28.0).abs() < 0.1);
        let [h0, _] = arrow_head(a, b, 10.0);
        assert!(
            (dist(h0, b) - 40.0).abs() < 1e-3,
            "4 * width once it is above 12"
        );
        assert_eq!(
            arrow_head(b, b, 4.0),
            [b, b],
            "zero length does not produce NaN"
        );
    }

    #[test]
    fn outline_point_counts() {
        let n = |op: &Op| outline(op).iter().map(Vec::len).collect::<Vec<_>>();
        assert_eq!(
            n(&stroke(&[[0.0, 0.0], [1.0, 1.0], [2.0, 2.0]], 1.0)),
            vec![3]
        );
        assert_eq!(n(&shape(ShapeKind::Rect, [0.0, 0.0], [5.0, 5.0])), vec![5]);
        assert_eq!(
            n(&shape(ShapeKind::Ellipse, [0.0, 0.0], [5.0, 5.0])),
            vec![ELLIPSE_SEGMENTS + 1]
        );
        assert_eq!(n(&shape(ShapeKind::Line, [0.0, 0.0], [5.0, 5.0])), vec![2]);
        assert_eq!(
            n(&shape(ShapeKind::Arrow, [0.0, 0.0], [5.0, 5.0])),
            vec![2, 2, 2]
        );
        assert!(outline(&Op::Erase(0)).is_empty() && outline(&crop(0)).is_empty());
        let ell = &outline(&shape(ShapeKind::Ellipse, [0.0, 0.0], [10.0, 6.0]))[0];
        assert_eq!(ell.first(), ell.last(), "closed");
    }

    #[test]
    fn push_point_thins_and_caps() {
        let mut pts = Vec::new();
        push_point(&mut pts, [0.0, 0.0]);
        push_point(&mut pts, [0.5, 0.5]); // 0.7 px: skipped
        push_point(&mut pts, [f32::NAN, 0.0]);
        push_point(&mut pts, [1.0, 0.0]);
        assert_eq!(pts, vec![[0.0, 0.0], [1.0, 0.0]]);
        for i in 0..2 * MAX_POINTS {
            push_point(&mut pts, [i as f32 * 2.0, 5.0]);
        }
        assert_eq!(pts.len(), MAX_POINTS);
    }
}
