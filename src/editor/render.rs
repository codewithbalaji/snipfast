//! One tiny-skia render of the document, used by the editor view and (cropped) by copy, save and auto-copy,
//! so what is saved is what is shown.
use super::ops::{Doc, Op, ShapeKind, outline};
use image::{RgbaImage, imageops};
use std::borrow::Cow;
use tiny_skia::{LineCap, LineJoin, Paint, PathBuilder, Pixmap, Rect, Stroke, Transform};

/// Full-size image (not cropped): the base plus every visible op.
pub fn render(doc: &Doc) -> RgbaImage {
    let (w, h) = doc.base.dimensions();
    let mut data = doc.base.as_raw().clone();
    if !doc.opaque() {
        for px in data.as_chunks_mut::<4>().0 {
            let a = px[3] as u32;
            px[..3]
                .iter_mut()
                .for_each(|c| *c = ((*c as u32 * a + 127) / 255) as u8);
        }
    }
    // None only for a zero-sized image, which `cut` never produces.
    let Some(mut pm) = tiny_skia::IntSize::from_wh(w, h).and_then(|s| Pixmap::from_vec(data, s))
    else {
        return doc.base.clone();
    };
    for (_, op) in doc.drawn() {
        draw(&mut pm, op);
    }
    let mut data = pm.take();
    if !doc.opaque() {
        for px in data.as_chunks_mut::<4>().0 {
            let a = px[3] as u32;
            if a == 0 {
                *px = [0, 0, 0, 0]; // explicit, so hidden colour never survives (privacy)
            } else {
                px[..3]
                    .iter_mut()
                    .for_each(|c| *c = ((*c as u32 * 255 + a / 2) / a).min(255) as u8);
            }
        }
    }
    RgbaImage::from_raw(w, h, data).unwrap_or_else(|| doc.base.clone())
}

fn draw(pm: &mut Pixmap, op: &Op) {
    let (Op::Stroke { color, width, .. } | Op::Shape { color, width, .. }) = op else {
        return;
    };
    let mut paint = Paint::default();
    paint.set_color_rgba8(color[0], color[1], color[2], color[3]);
    paint.anti_alias = true;
    let mut stroke = Stroke {
        width: *width,
        line_cap: LineCap::Round,
        line_join: LineJoin::Round,
        ..Stroke::default()
    };

    let mut pb = PathBuilder::new();
    match op {
        Op::Shape {
            kind: ShapeKind::Rect,
            ..
        } => {
            stroke.line_join = LineJoin::Miter;
            for line in outline(op) {
                add_polyline(&mut pb, &line);
                pb.close();
            }
        }
        Op::Shape {
            kind: ShapeKind::Ellipse,
            a,
            b,
            ..
        } => {
            let r = Rect::from_ltrb(
                a[0].min(b[0]),
                a[1].min(b[1]),
                a[0].max(b[0]),
                a[1].max(b[1]),
            );
            let Some(r) = r else { return }; // zero size
            pb.push_oval(r);
        }
        // Stroke, Line, Arrow (shaft + two head segments in one path). A one-point stroke is a zero-length round-cap line, which is a dot.
        _ => outline(op)
            .iter()
            .for_each(|line| add_polyline(&mut pb, line)),
    }
    if let Some(path) = pb.finish() {
        pm.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
    }
}

fn add_polyline(pb: &mut PathBuilder, pts: &[[f32; 2]]) {
    let Some((first, rest)) = pts.split_first() else {
        return;
    };
    pb.move_to(first[0], first[1]);
    if rest.is_empty() {
        pb.line_to(first[0], first[1]);
    }
    for p in rest {
        pb.line_to(p[0], p[1]);
    }
}

/// `rendered` cropped to the doc's last active crop (clamped to the image), or `rendered` itself (borrowed, no copy).
/// A crop fully outside the image (cannot happen today) gives a 1x1 transparent image, never the uncropped one.
pub fn flatten<'a>(doc: &Doc, rendered: &'a RgbaImage) -> Cow<'a, RgbaImage> {
    let (iw, ih) = rendered.dimensions();
    let Some(c) = doc.crop() else {
        return Cow::Borrowed(rendered);
    };
    let (x1, y1) = ((c.x + c.w).min(iw), (c.y + c.h).min(ih));
    debug_assert!(c.x < x1 && c.y < y1, "crop outside the image");
    if c.x >= x1 || c.y >= y1 {
        return Cow::Owned(RgbaImage::new(1, 1));
    }
    Cow::Owned(imageops::crop_imm(rendered, c.x, c.y, x1 - c.x, y1 - c.y).to_image())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor::ops::HL_ALPHA;
    use crate::export::{self, Format};
    use crate::shot::PxRect;
    use image::Rgba;

    const RED: [u8; 4] = [255, 0, 0, 255];
    const BASE: [u8; 4] = [10, 20, 30, 255];

    fn opaque_doc() -> Doc {
        Doc::new(RgbaImage::from_pixel(100, 80, Rgba(BASE)))
    }
    /// Left half opaque, right half cut away (all four channels zero), like a freeform snip.
    fn free_doc() -> Doc {
        Doc::new(RgbaImage::from_fn(100, 80, |x, _| {
            if x < 50 {
                Rgba(BASE)
            } else {
                Rgba([0, 0, 0, 0])
            }
        }))
    }
    fn line(y: f32, x0: f32, x1: f32, color: [u8; 4], width: f32) -> Op {
        Op::Stroke {
            pts: vec![[x0, y], [x1, y]],
            color,
            width,
        }
    }
    fn px(img: &RgbaImage, x: u32, y: u32) -> [u8; 4] {
        img.get_pixel(x, y).0
    }

    #[test]
    fn no_ops_is_the_base() {
        let d = opaque_doc();
        assert_eq!(render(&d), d.base);
    }

    #[test]
    fn pen_centre_pixel_is_the_colour() {
        let mut d = opaque_doc();
        d.push(line(20.0, 10.0, 60.0, RED, 6.0));
        let img = render(&d);
        assert_eq!(px(&img, 30, 20), RED);
        assert_eq!(px(&img, 30, 40), BASE, "far from the stroke");
    }

    #[test]
    fn highlighter_mixes_with_the_base() {
        let mut d = opaque_doc();
        let yellow = [255, 230, 0, HL_ALPHA];
        d.push(line(20.0, 10.0, 60.0, yellow, 10.0));
        let got = px(&render(&d), 30, 20);
        for i in 0..3 {
            let want =
                BASE[i] as f32 + (yellow[i] as f32 - BASE[i] as f32) * HL_ALPHA as f32 / 255.0;
            assert!(
                (got[i] as f32 - want).abs() <= 2.0,
                "channel {i}: {} vs {want}",
                got[i]
            );
        }
        assert_eq!(got[3], 255);
    }

    #[test]
    fn highlighter_overlap_inside_one_stroke_is_not_darker() {
        let mut d = opaque_doc();
        let yellow = [255, 230, 0, HL_ALPHA];
        // The stroke crosses itself at (30, 20).
        d.push(Op::Stroke {
            pts: vec![
                [10.0, 20.0],
                [50.0, 20.0],
                [50.0, 30.0],
                [30.0, 30.0],
                [30.0, 10.0],
            ],
            color: yellow,
            width: 8.0,
        });
        let img = render(&d);
        assert_eq!(px(&img, 30, 20), px(&img, 20, 20));
    }

    #[test]
    fn erased_op_is_not_drawn() {
        let mut d = opaque_doc();
        d.push(line(20.0, 10.0, 60.0, RED, 6.0));
        d.push(Op::Erase(0));
        assert_eq!(render(&d), d.base);
        d.undo();
        assert_ne!(render(&d), d.base);
    }

    #[test]
    fn one_point_stroke_draws_a_dot() {
        let mut d = opaque_doc();
        d.push(Op::Stroke {
            pts: vec![[50.0, 40.0]],
            color: RED,
            width: 10.0,
        });
        let img = render(&d);
        assert_eq!(px(&img, 50, 40), RED);
        assert_eq!(px(&img, 50, 47), BASE, "outside the radius");
    }

    #[test]
    fn shape_with_reversed_corners_matches_the_forward_one() {
        for kind in [ShapeKind::Rect, ShapeKind::Ellipse, ShapeKind::Line] {
            let mk = |a, b| {
                let mut d = opaque_doc();
                d.push(Op::Shape {
                    kind,
                    a,
                    b,
                    color: RED,
                    width: 4.0,
                });
                render(&d)
            };
            let fwd = mk([10.0, 10.0], [70.0, 50.0]);
            if kind != ShapeKind::Line {
                assert_eq!(fwd, mk([70.0, 50.0], [10.0, 10.0]), "{kind:?}");
            }
            assert_ne!(fwd, opaque_doc().base, "{kind:?} drew something");
        }
    }

    #[test]
    fn rect_and_arrow_pixels() {
        let mut d = opaque_doc();
        d.push(Op::Shape {
            kind: ShapeKind::Rect,
            a: [10.0, 10.0],
            b: [70.0, 50.0],
            color: RED,
            width: 4.0,
        });
        d.push(Op::Shape {
            kind: ShapeKind::Arrow,
            a: [10.0, 70.0],
            b: [90.0, 70.0],
            color: RED,
            width: 4.0,
        });
        let img = render(&d);
        assert_eq!(px(&img, 40, 10), RED, "top edge");
        assert_eq!(px(&img, 40, 30), BASE, "interior is not filled");
        assert_eq!(px(&img, 40, 70), RED, "arrow shaft");
        assert_eq!(px(&img, 84, 66), RED, "arrow head, back from the tip");
    }

    #[test]
    fn zero_size_ellipse_and_empty_stroke_do_not_panic() {
        let mut d = opaque_doc();
        d.push(Op::Shape {
            kind: ShapeKind::Ellipse,
            a: [5.0, 5.0],
            b: [5.0, 5.0],
            color: RED,
            width: 4.0,
        });
        d.push(Op::Stroke {
            pts: vec![],
            color: RED,
            width: 4.0,
        });
        render(&d);
    }

    #[test]
    fn freeform_zero_pixel_next_to_a_stroke_stays_zero() {
        let mut d = free_doc();
        d.push(line(20.0, 10.0, 40.0, RED, 4.0)); // ends 10 px before the cut-away half
        let img = render(&d);
        assert_eq!(px(&img, 60, 20), [0, 0, 0, 0]);
        assert_eq!(px(&img, 80, 5), [0, 0, 0, 0]);
        assert_eq!(px(&img, 20, 20), RED);
        assert_eq!(px(&img, 20, 50), BASE);
    }

    #[test]
    fn freeform_zero_comes_back_after_the_ink_is_erased() {
        let mut d = free_doc();
        // Ink across the cut-away region, then erased.
        d.push(line(20.0, 10.0, 90.0, RED, 8.0));
        let inked = render(&d);
        assert_eq!(px(&inked, 70, 20), RED);
        d.push(Op::Erase(0));
        let img = render(&d);
        assert_eq!(
            px(&img, 70, 20),
            [0, 0, 0, 0],
            "a == 0 -> all four channels zero again"
        );
        assert_eq!(img, d.base);
    }

    #[test]
    fn freeform_zero_survives_flatten_and_png() {
        let mut d = free_doc();
        d.push(line(20.0, 10.0, 90.0, RED, 8.0));
        d.push(Op::Erase(0));
        d.push(line(60.0, 10.0, 40.0, RED, 4.0));
        d.push(Op::Crop(PxRect {
            x: 30,
            y: 10,
            w: 60,
            h: 60,
        }));
        let flat = flatten(&d, &render(&d)).into_owned();
        let bytes = export::encode(&flat, Format::Png).unwrap();
        let back = image::load_from_memory(&bytes).unwrap().to_rgba8();
        assert_eq!(back.dimensions(), (60, 60));
        assert_eq!(
            px(&back, 50, 10),
            [0, 0, 0, 0],
            "cut-away pixel, still all zero after encode and decode"
        );
        assert_eq!(px(&back, 5, 50), RED);
        assert_eq!(back, flat);
    }

    #[test]
    fn partial_alpha_round_trips() {
        let mut img = RgbaImage::from_pixel(10, 10, Rgba(BASE));
        img.put_pixel(3, 3, Rgba([200, 100, 50, 128]));
        let d = Doc::new(img);
        let got = px(&render(&d), 3, 3);
        for (g, w) in got.iter().zip([200u8, 100, 50, 128]) {
            assert!((*g as i32 - w as i32).abs() <= 1, "{got:?}");
        }
    }

    #[test]
    fn flatten_is_the_crop_of_the_render() {
        let mut d = opaque_doc();
        d.push(line(20.0, 10.0, 60.0, RED, 6.0));
        let rendered = render(&d);
        let whole = flatten(&d, &rendered);
        assert!(matches!(whole, Cow::Borrowed(_)), "no crop: no copy");
        assert_eq!(*whole, rendered);
        d.push(Op::Crop(PxRect {
            x: 20,
            y: 15,
            w: 30,
            h: 20,
        }));
        let flat = flatten(&d, &rendered);
        assert_eq!(flat.dimensions(), (30, 20));
        assert_eq!(flat.get_pixel(0, 0), rendered.get_pixel(20, 15));
        assert_eq!(px(&flat, 10, 5), RED);
        let back = image::load_from_memory(&export::encode(&flat, Format::Png).unwrap())
            .unwrap()
            .to_rgba8();
        assert_eq!(back, *flat);
    }

    #[test]
    fn flatten_clamps_a_crop_past_the_edge() {
        let mut d = opaque_doc();
        d.push(Op::Crop(PxRect {
            x: 90,
            y: 70,
            w: 50,
            h: 50,
        }));
        assert_eq!(flatten(&d, &render(&d)).dimensions(), (10, 10));
    }

    /// Debug builds assert; release builds must not fall back to the uncropped image (privacy).
    #[test]
    #[cfg_attr(debug_assertions, should_panic(expected = "crop outside the image"))]
    fn flatten_never_returns_the_uncropped_image_for_an_outside_crop() {
        let mut d = opaque_doc();
        d.push(Op::Crop(PxRect {
            x: 200,
            y: 0,
            w: 5,
            h: 5,
        }));
        assert_eq!(
            flatten(&d, &render(&d)).as_raw(),
            &[0, 0, 0, 0],
            "1x1 transparent"
        );
    }

    /// Run with `cargo test --release render_timing -- --ignored --nocapture` (both cases below).
    #[test]
    #[ignore]
    fn render_timing() {
        let base = RgbaImage::from_fn(1920, 1080, |x, y| {
            Rgba([(x % 256) as u8, (y % 256) as u8, 90, 255])
        });
        let mut d = Doc::new(base);
        for i in 0..50 {
            let pts = (0..200)
                .map(|j| {
                    [
                        (i * 30 + j * 7) as f32 % 1900.0,
                        (j * 5 + i * 11) as f32 % 1060.0,
                    ]
                })
                .collect();
            d.push(Op::Stroke {
                pts,
                color: RED,
                width: 4.0,
            });
        }
        let t = std::time::Instant::now();
        let img = render(&d);
        let ms = t.elapsed().as_secs_f64() * 1000.0;
        eprintln!("render_timing: 1920x1080, 50 strokes x 200 points: {ms:.1} ms");
        assert_eq!(img.dimensions(), (1920, 1080));
    }

    /// A realistic 4K session: about 10 strokes of about 50 points each.
    #[test]
    #[ignore]
    fn render_timing_4k() {
        let base = RgbaImage::from_fn(3840, 2160, |x, y| {
            Rgba([(x % 256) as u8, (y % 256) as u8, 90, 255])
        });
        let mut d = Doc::new(base);
        for i in 0..10 {
            let pts = (0..50)
                .map(|j| {
                    [
                        (i * 300 + j * 40) as f32 % 3800.0,
                        (j * 25 + i * 90) as f32 % 2100.0,
                    ]
                })
                .collect();
            d.push(Op::Stroke {
                pts,
                color: RED,
                width: 4.0,
            });
        }
        let t = std::time::Instant::now();
        let img = render(&d);
        let ms = t.elapsed().as_secs_f64() * 1000.0;
        eprintln!("render_timing_4k: 3840x2160, 10 strokes x 50 points: {ms:.1} ms");
        assert_eq!(img.dimensions(), (3840, 2160));
    }
}
