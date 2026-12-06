use image::{RgbaImage, imageops};
use tiny_skia::{FillRule, Mask, PathBuilder, Transform};

/// Whole desktop, physical pixels. Image origin = top-left of the virtual desktop (normalised to 0,0).
pub struct Shot {
    pub image: RgbaImage,
    pub monitors: Vec<MonRect>,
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
}
