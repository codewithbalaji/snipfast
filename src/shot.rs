use eframe::egui;
use image::{RgbaImage, imageops};
use tiny_skia::{FillRule, Mask, PathBuilder, Transform};

/// Whole desktop, physical pixels. Image origin = top-left of the virtual desktop (normalised to 0,0).
pub struct Shot {
    pub image: RgbaImage,
    /// Index i = winit monitor i (platform code builds this in winit's enumeration order).
    pub monitors: Vec<MonRect>,
    /// Wayland only: each monitor's compositor-logical [w, h] in points (xdg-output), same order as `monitors`.
    pub logical: Option<Vec<[i32; 2]>>,
    /// Pickable windows in image px, front-most first. None = this platform cannot list windows (Wayland).
    pub windows: Option<Vec<PxRect>>,
    /// Desktop position of the image's top-left corner (the stitch's origin on Windows, where a monitor can lie left of
    /// or above the primary). (0, 0) on Linux. A recording needs it to find the monitor and place its windows.
    pub origin: (i32, i32),
}

/// Largest texture side we ever upload. egui_glow panics above GL_MAX_TEXTURE_SIZE (driver value, 8192 on older
/// GPUs, 16384+ on current ones), so uploads use `tex_limit` (the real value, capped here) and downscale above it.
pub const MAX_TEX: u32 = 8192;

/// Side limit for one uploaded texture: the GPU's real limit (egui `max_texture_side`), at most MAX_TEX, at least 1.
pub fn tex_limit(gpu: usize) -> u32 {
    gpu.clamp(1, MAX_TEX as usize) as u32
}

/// Size to show a `w` x `h` image at when a texture side may not exceed `limit` (aspect kept, long side = limit).
/// None = it fits as is. Display only: the image itself is never resized.
pub fn display_size(w: u32, h: u32, limit: u32) -> Option<(u32, u32)> {
    let big = w.max(h);
    (big > limit).then(|| {
        let k = limit as f32 / big as f32;
        (
            ((w as f32 * k) as u32).max(1),
            ((h as f32 * k) as u32).max(1),
        )
    })
}

/// Texture pixels for area `r` of `img` (None = all of it), downscaled for display if a side exceeds `limit`. Reads the
/// image in place when it can: the whole image is never copied for upload, a sub-area is cropped (and clamped to the image).
pub fn tex_image(img: &RgbaImage, r: Option<MonRect>, limit: u32) -> egui::ColorImage {
    let (cropped, owned);
    let src = match r {
        Some(r) => {
            cropped = imageops::crop_imm(img, r.x, r.y, r.w, r.h).to_image();
            &cropped
        }
        None => img,
    };
    let (sw, sh) = src.dimensions(); // the real size: a rect past the edge is clamped by the crop
    let (w, h, raw) = match display_size(sw, sh, limit) {
        Some((dw, dh)) => {
            owned = imageops::resize(src, dw, dh, imageops::FilterType::Triangle);
            (dw, dh, owned.as_raw())
        }
        None => (sw, sh, src.as_raw()),
    };
    egui::ColorImage::from_rgba_unmultiplied([w as _, h as _], raw)
}

/// Full mode: the whole image moves out of `shot` when `rect` is all of it (no copy), else `rect` is cut.
pub fn take_full(shot: Shot, rect: &MonRect) -> Option<RgbaImage> {
    let (w, h) = shot.image.dimensions();
    if (rect.x, rect.y, rect.w, rect.h) == (0, 0, w, h) {
        (w > 0 && h > 0).then_some(shot.image)
    } else {
        cut(&shot, rect, &Selection::Full)
    }
}

pub fn fits(w: u32, h: u32) -> bool {
    w <= MAX_TEX && h <= MAX_TEX
}

/// One monitor's area inside Shot.image, in image pixels. Order = platform enumeration order (not reordered).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MonRect {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
}

/// Clamped integer rect in image pixels (w,h >= 1).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PxRect {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
}

/// Intersect a rect (any i64 coords) with the image. None if the result is under 2 px either way.
pub fn clamp_rect(x: i64, y: i64, w: i64, h: i64, img: (u32, u32)) -> Option<PxRect> {
    let axis = |p: i64, len: i64, max: u32| {
        let (lo, hi) = (p.max(0), p.saturating_add(len).min(max as i64));
        (hi - lo >= 2).then_some((lo as u32, (hi - lo) as u32))
    };
    let (x, w) = axis(x, w, img.0)?;
    let (y, h) = axis(y, h, img.1)?;
    Some(PxRect { x, y, w, h })
}

/// Front-most window containing the image-px point `p`. `wins` is front-to-back.
pub fn window_at(wins: &[PxRect], p: [f32; 2]) -> Option<PxRect> {
    wins.iter().copied().find(|r| {
        p[0] >= r.x as f32
            && p[0] < (r.x + r.w) as f32
            && p[1] >= r.y as f32
            && p[1] < (r.y + r.h) as f32
    })
}

/// What Full snips: the whole desktop if one texture can hold it, else monitor 0.
pub fn full_rect(shot: &Shot) -> MonRect {
    let (w, h) = shot.image.dimensions();
    let whole = MonRect { x: 0, y: 0, w, h };
    if fits(w, h) {
        whole
    } else {
        eprintln!("snipfast: desktop larger than {MAX_TEX} px; Full uses monitor 0");
        shot.monitors.first().copied().unwrap_or(whole)
    }
}

/// Largest stitched desktop, in pixels.
#[cfg(any(windows, test))]
const MAX_PX: u64 = 1 << 27;

/// Would monitors at (x, y, w, h) stitch into a canvas within `MAX_PX`? Decided before any capture.
#[cfg(any(windows, test))]
pub fn desktop_fits(boxes: &[(i32, i32, u32, u32)]) -> bool {
    let ext = |lo: fn(&(i32, i32, u32, u32)) -> i64, hi: fn(&(i32, i32, u32, u32)) -> i64| {
        Some(boxes.iter().map(hi).max()? - boxes.iter().map(lo).min()?)
    };
    let dims = ext(|b| b.0 as i64, |b| b.0 as i64 + b.2 as i64)
        .zip(ext(|b| b.1 as i64, |b| b.1 as i64 + b.3 as i64));
    dims.is_some_and(|(w, h)| {
        (w as u64)
            .checked_mul(h as u64)
            .is_some_and(|a| a <= MAX_PX)
    })
}

/// Place per-monitor captures at their desktop origins on one opaque-black canvas (gaps stay black).
/// Returns the canvas, each part's MonRect (same order as `parts`) and the desktop origin that was shifted to 0,0.
/// None if `parts` is empty, a part is empty, or the canvas would exceed 2^27 px. Parts are consumed while copying.
#[cfg(any(windows, test))]
pub fn stitch(parts: Vec<(i32, i32, RgbaImage)>) -> Option<(RgbaImage, Vec<MonRect>, (i64, i64))> {
    if parts.is_empty()
        || parts
            .iter()
            .any(|(_, _, i)| i.width() == 0 || i.height() == 0)
    {
        return None;
    }
    let ext = |f: fn(&(i32, i32, RgbaImage)) -> (i64, i64)| {
        let lo = parts.iter().map(|p| f(p).0).min()?;
        let hi = parts.iter().map(|p| f(p).1).max()?;
        Some((lo, hi))
    };
    let (x0, x1) = ext(|p| (p.0 as i64, p.0 as i64 + p.2.width() as i64))?;
    let (y0, y1) = ext(|p| (p.1 as i64, p.1 as i64 + p.2.height() as i64))?;
    let (w, h) = ((x1 - x0) as u64, (y1 - y0) as u64);
    if w.checked_mul(h)? > MAX_PX {
        return None;
    }
    let mut canvas = RgbaImage::from_pixel(w as u32, h as u32, image::Rgba([0, 0, 0, 255]));
    let mut mons = Vec::with_capacity(parts.len());
    for (x, y, img) in parts {
        let (px, py) = ((x as i64 - x0) as u32, (y as i64 - y0) as u32);
        mons.push(MonRect {
            x: px,
            y: py,
            w: img.width(),
            h: img.height(),
        });
        imageops::replace(&mut canvas, &img, px as i64, py as i64);
    }
    Some((canvas, mons, (x0, y0)))
}

pub enum Selection {
    Rect(PxRect),
    Free(Vec<[f32; 2]>), // polygon in image px, implicitly closed
    Full,                // whole monitor
}

/// Normalise and clamp a drag (image px) to the monitor. None if w or h < 2 px.
pub fn rect_from_drag(a: [f32; 2], b: [f32; 2], mon: &MonRect) -> Option<PxRect> {
    if !a.iter().chain(b.iter()).all(|v| v.is_finite()) {
        return None;
    }
    let axis = |p: f32, q: f32, start: u32, len: u32| {
        let (lo, hi) = (start as f32, (start + len) as f32);
        let (p, q) = (p.clamp(lo, hi), q.clamp(lo, hi));
        let (s, e) = (p.min(q).round() as u32, p.max(q).round() as u32);
        (e - s >= 2).then_some((s, e - s))
    };
    let (x, w) = axis(a[0], b[0], mon.x, mon.w)?;
    let (y, h) = axis(a[1], b[1], mon.y, mon.h)?;
    Some(PxRect { x, y, w, h })
}

/// Crop the selection out of the shot. Free: bbox crop + RGBA zeroed outside the polygon (anti-aliased via tiny-skia Mask).
/// None if degenerate (Free with < 3 points or bbox < 2 px) or the area lies outside the image.
pub fn cut(shot: &Shot, mon: &MonRect, sel: &Selection) -> Option<RgbaImage> {
    let (iw, ih) = shot.image.dimensions();
    let crop = |r: PxRect| {
        // Clamp to the image so a bad MonRect cannot panic.
        let x1 = (r.x + r.w).min(iw);
        let y1 = (r.y + r.h).min(ih);
        (r.x < x1 && r.y < y1)
            .then(|| imageops::crop_imm(&shot.image, r.x, r.y, x1 - r.x, y1 - r.y).to_image())
    };
    match sel {
        Selection::Full => crop(PxRect {
            x: mon.x,
            y: mon.y,
            w: mon.w,
            h: mon.h,
        }),
        Selection::Rect(r) => crop(*r),
        Selection::Free(poly) => {
            if poly.len() < 3 || !poly.iter().flatten().all(|v| v.is_finite()) {
                return None;
            }
            let min = |i: usize| poly.iter().map(|p| p[i]).fold(f32::MAX, f32::min);
            let max = |i: usize| poly.iter().map(|p| p[i]).fold(f32::MIN, f32::max);
            // Outward rounding so the whole polygon fits, clamped to the monitor.
            let x0 = min(0).floor().clamp(mon.x as f32, (mon.x + mon.w) as f32) as u32;
            let y0 = min(1).floor().clamp(mon.y as f32, (mon.y + mon.h) as f32) as u32;
            let x1 = max(0).ceil().clamp(mon.x as f32, (mon.x + mon.w) as f32) as u32;
            let y1 = max(1).ceil().clamp(mon.y as f32, (mon.y + mon.h) as f32) as u32;
            if x1 - x0 < 2 || y1 - y0 < 2 {
                return None;
            }
            let mut img = crop(PxRect {
                x: x0,
                y: y0,
                w: x1 - x0,
                h: y1 - y0,
            })?;
            apply_free_mask(&mut img, poly, [x0, y0]);
            Some(img)
        }
    }
}

/// Multiply alpha by a tiny-skia 0.11 Mask filled via Mask::fill_path(&path, FillRule::Winding, true, Transform::from_translate(-ox, -oy)).
fn apply_free_mask(img: &mut RgbaImage, poly: &[[f32; 2]], origin: [u32; 2]) {
    let (w, h) = img.dimensions();
    let mut pb = PathBuilder::new();
    for (i, p) in poly.iter().enumerate() {
        if i == 0 {
            pb.move_to(p[0], p[1])
        } else {
            pb.line_to(p[0], p[1])
        }
    }
    pb.close();
    let (Some(path), Some(mut mask)) = (pb.finish(), Mask::new(w, h)) else {
        // Unbuildable polygon: expose nothing rather than the whole crop.
        img.pixels_mut().for_each(|p| p.0 = [0, 0, 0, 0]);
        return;
    };
    let t = Transform::from_translate(-(origin[0] as f32), -(origin[1] as f32));
    mask.fill_path(&path, FillRule::Winding, true, t);
    for (px, m) in img.pixels_mut().zip(mask.data()) {
        px.0[3] = ((px.0[3] as u32 * *m as u32 + 127) / 255) as u8;
        if px.0[3] == 0 {
            px.0 = [0, 0, 0, 0]; // fully cut away: do not leave the hidden colour behind (privacy)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    const MON: MonRect = MonRect {
        x: 10,
        y: 20,
        w: 100,
        h: 50,
    };

    fn shot(w: u32, h: u32) -> Shot {
        // Each pixel encodes its own position so crops can be checked.
        let image = RgbaImage::from_fn(w, h, |x, y| Rgba([x as u8, y as u8, 7, 255]));
        Shot {
            image,
            monitors: vec![MonRect { x: 0, y: 0, w, h }],
            logical: None,
            windows: None,
            origin: (0, 0),
        }
    }

    #[test]
    fn drag_normalises_reversed_corners() {
        let r = rect_from_drag([60.0, 50.0], [30.0, 30.0], &MON).unwrap();
        assert_eq!(
            r,
            PxRect {
                x: 30,
                y: 30,
                w: 30,
                h: 20
            }
        );
    }

    #[test]
    fn drag_clamps_to_monitor() {
        let r = rect_from_drag([-5.0, 0.0], [500.0, 500.0], &MON).unwrap();
        assert_eq!(
            r,
            PxRect {
                x: 10,
                y: 20,
                w: 100,
                h: 50
            }
        );
    }

    #[test]
    fn drag_too_small_or_outside_is_none() {
        assert!(rect_from_drag([30.0, 30.0], [31.0, 80.0], &MON).is_none());
        assert!(rect_from_drag([30.0, 30.0], [80.0, 30.9], &MON).is_none());
        assert!(rect_from_drag([200.0, 30.0], [300.0, 60.0], &MON).is_none());
        assert!(rect_from_drag([f32::NAN, 30.0], [80.0, 60.0], &MON).is_none());
    }

    #[test]
    fn cut_rect_and_full() {
        let s = shot(200, 100);
        let r = PxRect {
            x: 5,
            y: 6,
            w: 20,
            h: 10,
        };
        let img = cut(&s, &MON, &Selection::Rect(r)).unwrap();
        assert_eq!(img.dimensions(), (20, 10));
        assert_eq!(img.get_pixel(0, 0).0, [5, 6, 7, 255]);
        assert_eq!(img.get_pixel(19, 9).0, [24, 15, 7, 255]);

        let img = cut(&s, &MON, &Selection::Full).unwrap();
        assert_eq!(img.dimensions(), (100, 50));
        assert_eq!(img.get_pixel(0, 0).0, [10, 20, 7, 255]);
    }

    #[test]
    fn cut_outside_image_is_none_and_clamps() {
        let s = shot(50, 50);
        let far = PxRect {
            x: 60,
            y: 60,
            w: 5,
            h: 5,
        };
        assert!(cut(&s, &MON, &Selection::Rect(far)).is_none());
        let edge = PxRect {
            x: 45,
            y: 45,
            w: 20,
            h: 20,
        };
        assert_eq!(
            cut(&s, &MON, &Selection::Rect(edge)).unwrap().dimensions(),
            (5, 5)
        );
    }

    #[test]
    fn cut_free_masks_outside_polygon() {
        let s = shot(100, 100);
        let mon = MonRect {
            x: 0,
            y: 0,
            w: 100,
            h: 100,
        };
        // Right triangle: (20,20) (60,20) (20,60).
        let poly = vec![[20.0, 20.0], [60.0, 20.0], [20.0, 60.0]];
        let img = cut(&s, &mon, &Selection::Free(poly)).unwrap();
        assert_eq!(img.dimensions(), (40, 40));
        assert_eq!(img.get_pixel(5, 5).0[3], 255, "inside");
        assert_eq!(
            img.get_pixel(35, 35).0,
            [0, 0, 0, 0],
            "outside: colour wiped too"
        );
        // Colour is untouched inside.
        assert_eq!(img.get_pixel(5, 5).0[..3], [25, 25, 7]);
    }

    #[test]
    fn cut_free_degenerate_is_none() {
        let s = shot(100, 100);
        let mon = MonRect {
            x: 0,
            y: 0,
            w: 100,
            h: 100,
        };
        assert!(cut(&s, &mon, &Selection::Free(vec![[1.0, 1.0], [50.0, 50.0]])).is_none());
        let thin = vec![[10.0, 10.0], [11.0, 40.0], [10.5, 70.0]];
        assert!(cut(&s, &mon, &Selection::Free(thin)).is_none());
        let nan = vec![[10.0, 10.0], [f32::NAN, 40.0], [10.5, 70.0]];
        assert!(cut(&s, &mon, &Selection::Free(nan)).is_none());
    }

    #[test]
    fn cut_free_clamps_to_monitor() {
        let s = shot(100, 100);
        let mon = MonRect {
            x: 0,
            y: 0,
            w: 50,
            h: 50,
        };
        let poly = vec![
            [-30.0, -30.0],
            [200.0, -30.0],
            [200.0, 200.0],
            [-30.0, 200.0],
        ];
        let img = cut(&s, &mon, &Selection::Free(poly)).unwrap();
        assert_eq!(img.dimensions(), (50, 50));
        assert!(img.pixels().all(|p| p.0[3] == 255));
    }

    fn pr(x: u32, y: u32, w: u32, h: u32) -> PxRect {
        PxRect { x, y, w, h }
    }

    #[test]
    fn clamp_rect_cases() {
        let img = (100, 50);
        assert_eq!(clamp_rect(10, 10, 20, 20, img), Some(pr(10, 10, 20, 20)));
        assert_eq!(clamp_rect(-10, -5, 30, 20, img), Some(pr(0, 0, 20, 15)));
        assert_eq!(clamp_rect(90, 40, 50, 50, img), Some(pr(90, 40, 10, 10)));
        assert!(clamp_rect(200, 0, 20, 20, img).is_none(), "outside");
        assert!(
            clamp_rect(99, 10, 20, 20, img).is_none(),
            "1 px wide after clamp"
        );
        assert!(clamp_rect(10, 10, 1, 20, img).is_none());
        assert_eq!(
            clamp_rect(0, 0, i64::MAX, i64::MAX, img),
            Some(pr(0, 0, 100, 50))
        );
        assert!(clamp_rect(i64::MAX, i64::MAX, i64::MAX, 5, img).is_none());
        assert!(clamp_rect(i64::MIN, 0, 5, 5, img).is_none());
    }

    #[test]
    fn window_at_front_most_wins() {
        let wins = [pr(10, 10, 50, 50), pr(0, 0, 100, 100)];
        assert_eq!(window_at(&wins, [20.0, 20.0]), Some(wins[0]));
        assert_eq!(window_at(&wins, [80.0, 80.0]), Some(wins[1]));
        assert_eq!(window_at(&wins, [100.0, 50.0]), None, "right edge excluded");
        assert_eq!(window_at(&[], [1.0, 1.0]), None);
    }

    #[test]
    fn tex_limit_is_the_gpu_value_capped_and_never_zero() {
        assert_eq!(tex_limit(4096), 4096, "a small GPU wins");
        assert_eq!(tex_limit(16384), MAX_TEX, "capped");
        assert_eq!(tex_limit(0), 1);
    }

    #[test]
    fn display_size_only_shrinks_above_the_limit() {
        assert_eq!(display_size(4096, 100, 4096), None);
        assert_eq!(display_size(5000, 2500, 2500), Some((2500, 1250)));
        assert_eq!(display_size(100, 8000, 4000), Some((50, 4000)));
        assert_eq!(display_size(10_000, 1, 100), Some((100, 1)), "never 0");
    }

    #[test]
    fn tex_image_whole_crop_and_downscale() {
        let src = RgbaImage::from_fn(8, 4, |x, y| image::Rgba([x as u8, y as u8, 7, 255]));
        let r = |x, y, w, h| MonRect { x, y, w, h };
        let whole = tex_image(&src, None, 100);
        assert_eq!(whole.resolution(), [8, 4]);
        assert_eq!(whole.pixels()[9].to_array(), [1, 1, 7, 255]);
        let part = tex_image(&src, Some(r(2, 1, 3, 2)), 100);
        assert_eq!(part.resolution(), [3, 2]);
        assert_eq!(part.pixels()[0].to_array(), [2, 1, 7, 255]);
        let small = tex_image(&src, None, 4);
        assert_eq!(small.resolution(), [4, 2], "display only");
        let edge = tex_image(&src, Some(r(6, 2, 5, 5)), 100);
        assert_eq!(
            edge.resolution(),
            [2, 2],
            "a rect past the edge is clamped, no panic"
        );
        assert_eq!(src.dimensions(), (8, 4), "source untouched");
    }

    #[test]
    fn take_full_moves_the_whole_image_and_cuts_a_part() {
        let s = shot(200, 100);
        let ptr = s.image.as_raw().as_ptr();
        let whole = take_full(
            s,
            &MonRect {
                x: 0,
                y: 0,
                w: 200,
                h: 100,
            },
        )
        .unwrap();
        assert_eq!(whole.as_raw().as_ptr(), ptr, "moved, not copied");
        let part = take_full(
            shot(200, 100),
            &MonRect {
                x: 0,
                y: 0,
                w: 100,
                h: 100,
            },
        )
        .unwrap();
        assert_eq!(part.dimensions(), (100, 100));
        assert!(
            take_full(
                shot(0, 0),
                &MonRect {
                    x: 0,
                    y: 0,
                    w: 0,
                    h: 0
                }
            )
            .is_none()
        );
    }

    #[test]
    fn fits_and_full_rect() {
        assert!(fits(MAX_TEX, MAX_TEX));
        assert!(!fits(MAX_TEX + 1, 10));
        let mut s = shot(200, 100);
        s.monitors = vec![
            MonRect {
                x: 0,
                y: 0,
                w: 100,
                h: 100,
            },
            MonRect {
                x: 100,
                y: 0,
                w: 100,
                h: 100,
            },
        ];
        assert_eq!(
            full_rect(&s),
            MonRect {
                x: 0,
                y: 0,
                w: 200,
                h: 100
            }
        );
        s.image = RgbaImage::new(3 * 3840, 10);
        assert_eq!(full_rect(&s), s.monitors[0], "too wide for a texture");
    }

    #[test]
    fn cut_rect_is_not_clamped_to_the_monitor() {
        // A window that spans two monitors is snipped whole.
        let s = shot(200, 100);
        let mon = MonRect {
            x: 0,
            y: 0,
            w: 100,
            h: 100,
        };
        let img = cut(&s, &mon, &Selection::Rect(pr(50, 10, 120, 20))).unwrap();
        assert_eq!(img.dimensions(), (120, 20));
    }

    fn solid(w: u32, h: u32, c: u8) -> RgbaImage {
        RgbaImage::from_pixel(w, h, Rgba([c, c, c, 255]))
    }

    #[test]
    fn stitch_places_parts_and_fills_gaps_black() {
        // Left monitor at x = -1920, one 10 px lower than the right one, with a 5 px gap between them.
        let (img, mons, origin) =
            stitch(vec![(0, 0, solid(4, 4, 200)), (-9, 10, solid(4, 4, 100))]).unwrap();
        assert_eq!(origin, (-9, 0));
        assert_eq!(img.dimensions(), (13, 14));
        assert_eq!(
            mons,
            vec![
                MonRect {
                    x: 9,
                    y: 0,
                    w: 4,
                    h: 4
                },
                MonRect {
                    x: 0,
                    y: 10,
                    w: 4,
                    h: 4
                }
            ]
        );
        assert_eq!(img.get_pixel(9, 0).0, [200, 200, 200, 255]);
        assert_eq!(img.get_pixel(0, 10).0, [100, 100, 100, 255]);
        assert_eq!(img.get_pixel(5, 5).0, [0, 0, 0, 255], "gap is opaque black");
    }

    #[test]
    fn stitch_negative_origin_1920() {
        let (img, mons, origin) =
            stitch(vec![(0, 0, solid(2, 2, 1)), (-1920, 0, solid(1920, 2, 2))]).unwrap();
        assert_eq!(origin, (-1920, 0));
        assert_eq!(img.width(), 1922);
        assert_eq!(mons[0].x, 1920);
        assert_eq!(mons[1].x, 0);
    }

    #[test]
    fn stitch_extreme_origins_do_not_overflow_and_cap_applies() {
        let ok = stitch(vec![
            (-32768, 0, solid(1, 1, 1)),
            (32767, 0, solid(1, 1, 1)),
        ])
        .unwrap();
        assert_eq!(ok.0.dimensions(), (65536, 1));
        assert!(
            stitch(vec![
                (-32768, -32768, solid(1, 1, 1)),
                (32767, 32767, solid(1, 1, 1))
            ])
            .is_none(),
            "65536 x 65536 px is above 2^27"
        );
        assert!(
            stitch(vec![
                (i32::MIN, i32::MIN, solid(1, 1, 1)),
                (i32::MAX, i32::MAX, solid(1, 1, 1))
            ])
            .is_none()
        );
        assert!(stitch(vec![]).is_none());
        assert!(stitch(vec![(0, 0, RgbaImage::new(0, 5))]).is_none());
    }

    #[test]
    fn desktop_fits_matches_the_stitch_cap() {
        assert!(desktop_fits(&[(-1920, 0, 1920, 1080), (0, 0, 3840, 2160)]));
        assert!(!desktop_fits(&[
            (-32768, -32768, 1, 1),
            (32767, 32767, 1, 1)
        ]));
        assert!(!desktop_fits(&[
            (i32::MIN, 0, 1, 1),
            (i32::MAX, i32::MAX, 1, 1)
        ]));
        assert!(!desktop_fits(&[]));
    }

    #[test]
    fn stitch_keeps_pixels_with_a_negative_y_origin() {
        let (img, mons, origin) =
            stitch(vec![(0, 0, solid(2, 2, 7)), (2, -3, solid(2, 2, 9))]).unwrap();
        assert_eq!(origin, (0, -3));
        assert_eq!((img.width(), img.height()), (4, 5));
        assert_eq!((mons[0].x, mons[0].y, mons[1].x, mons[1].y), (0, 3, 2, 0));
        assert_eq!(img.get_pixel(0, 3)[0], 7);
        assert_eq!(img.get_pixel(3, 1)[0], 9);
        assert_eq!(img.get_pixel(0, 0).0, [0, 0, 0, 255], "gap is opaque black");
    }
}
