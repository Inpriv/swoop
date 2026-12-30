//! Screenshots: scaling, encoding and change detection.

use anyhow::{anyhow, Result};
use fast_image_resize as fir;

/// A screen image in B,G,R,X byte order with no row padding.
#[derive(Clone)]
pub struct Frame {
    pub w: u32,
    pub h: u32,
    pub data: Vec<u8>,
}

impl Frame {
    /// Whether these areas look exactly the same in both images.
    pub fn same(&self, o: &Self, areas: &[Rect]) -> bool {
        let (w, h) = (self.w as f64, self.h as f64);
        (self.w, self.h) == (o.w, o.h)
            && areas.iter().all(|r| {
                let (x0, x1) = ((r.x * w).clamp(0.0, w) as usize, ((r.x + r.w) * w).clamp(0.0, w) as usize);
                let (y0, y1) = ((r.y * h).clamp(0.0, h) as usize, ((r.y + r.h) * h).clamp(0.0, h) as usize);
                (y0..y1).all(|y| {
                    let row = (y * self.w as usize + x0) * 4..(y * self.w as usize + x1.max(x0)) * 4;
                    self.data[row.clone()] == o.data[row]
                })
            })
    }
}

/// A rectangle in 0..1 screen fractions.
#[derive(Debug, Clone, Copy, PartialEq, Default, serde::Serialize)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

impl Rect {
    pub fn contains(&self, x: f64, y: f64, pad: f64) -> bool {
        x >= self.x - pad && x <= self.x + self.w + pad && y >= self.y - pad && y <= self.y + self.h + pad
    }
}

pub struct Encoded {
    pub w: u32,
    pub h: u32,
    pub jpeg: Vec<u8>,
}

/// How big the picture of a whole screen gets. `long_edge` is meant for a 16:9
/// screen. A wider one keeps the same height, because shrinking it to the same width
/// would leave its text and buttons too small to read and to hit.
pub fn shot_size(w: f64, h: f64, long_edge: u32) -> (u32, u32) {
    let e = long_edge as f64;
    let scale = if w * 9.0 > h * 16.0 { (e * 9.0 / 16.0 / h).min(e * 1.6 / w) } else { e / w.max(h) }.min(1.0);
    (((w * scale).round() as u32).max(1), ((h * scale).round() as u32).max(1))
}

/// Scales so the long edge is at most `long_edge`, optionally cropping first.
pub struct Encoder {
    resizer: fir::Resizer,
}

impl Default for Encoder {
    fn default() -> Self {
        Self { resizer: fir::Resizer::new() }
    }
}

impl Encoder {
    pub fn encode(&mut self, f: &Frame, crop: Option<Rect>, long_edge: u32, quality: u8, hide: &[Rect]) -> Result<Encoded> {
        let (cx, cy, cw, ch) = match crop {
            Some(r) => (r.x * f.w as f64, r.y * f.h as f64, r.w * f.w as f64, r.h * f.h as f64),
            None => (0.0, 0.0, f.w as f64, f.h as f64),
        };
        let (scale, w, h) = if crop.is_some() {
            let s = (long_edge as f64 / cw.max(ch)).min(4.0);
            (s, ((cw * s).round() as u32).max(1), ((ch * s).round() as u32).max(1))
        } else {
            let (w, h) = shot_size(cw, ch, long_edge);
            (w as f64 / cw, w, h)
        };

        let src = fir::images::ImageRef::new(f.w, f.h, &f.data, fir::PixelType::U8x4)?;
        let mut dst = fir::images::Image::new(w, h, fir::PixelType::U8x4);
        let opts = fir::ResizeOptions::new()
            .resize_alg(fir::ResizeAlg::Convolution(fir::FilterType::Bilinear))
            .use_alpha(false)
            .crop(cx, cy, cw, ch);
        self.resizer.resize(&src, &mut dst, Some(&opts))?;
        let mut px = dst.into_vec();

        // Cover our own overlay so the model never reads its own words back.
        for r in hide {
            let fx = |v: f64| (((v * f.w as f64 - cx) * scale).round().clamp(0.0, w as f64)) as usize;
            let fy = |v: f64| (((v * f.h as f64 - cy) * scale).round().clamp(0.0, h as f64)) as usize;
            let (x0, x1, y0, y1) = (fx(r.x), fx(r.x + r.w), fy(r.y), fy(r.y + r.h));
            for y in y0..y1 {
                for p in px[(y * w as usize + x0) * 4..(y * w as usize + x1) * 4].chunks_exact_mut(4) {
                    p.copy_from_slice(&[0x60, 0x5a, 0x55, 0xff]);
                }
            }
        }

        let mut jpeg = Vec::with_capacity((w * h / 6) as usize);
        let enc = jpeg_encoder::Encoder::new(&mut jpeg, quality);
        enc.encode(&px, w as u16, h as u16, jpeg_encoder::ColorType::Bgra).map_err(|e| anyhow!("jpeg: {e}"))?;
        Ok(Encoded { w, h, jpeg })
    }
}

/// How far the contents moved between two pictures.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Scrolled {
    /// In screen heights; positive when further down the page.
    By(f64),
    /// Nothing from the first picture is left in the second.
    Past,
}

/// Measures a vertical scroll of what is at `x`. None when that can't be told.
pub fn scrolled(a: &Frame, b: &Frame, x: f64) -> Option<Scrolled> {
    // On a wide screen the middle of a page can be empty, so look beside it too.
    [0.0, -0.22, 0.22, -0.4, 0.4].iter().map(|d| x + d).filter(|x| (0.0..=1.0).contains(x)).find_map(|x| scrolled_at(a, b, x))
}

fn scrolled_at(a: &Frame, b: &Frame, x: f64) -> Option<Scrolled> {
    const N: usize = 32;
    let (w, h) = (a.w as usize, a.h as usize);
    if (a.w, a.h) != (b.w, b.h) || w < 200 || h < 200 {
        return None;
    }
    // Rows of a strip, each as the brightness of a few pieces.
    let half = w * 12 / 100;
    let from = ((x * w as f64) as usize).clamp(half, w - half) - half;
    let piece = half * 2 / N;
    let rows = |f: &Frame| -> Vec<[u8; N]> {
        (0..h)
            .map(|y| {
                std::array::from_fn(|i| {
                    let at = (y * w + from + i * piece) * 4;
                    let sum: u32 = f.data[at..at + piece * 4].chunks_exact(4).step_by(2).map(|p| p[1] as u32).sum();
                    (sum / piece.div_ceil(2) as u32) as u8
                })
            })
            .collect()
    };
    let (ra, rb) = (rows(a), rows(b));
    let same = |p: &[u8; N], q: &[u8; N]| p.iter().zip(q).all(|(p, q)| p.abs_diff(*q) <= 6);
    // A heading that stays in place says nothing, nor does an empty row.
    let still: Vec<bool> = (0..h).map(|y| same(&ra[y], &rb[y])).collect();
    let moved: Vec<usize> = (0..h).filter(|&y| !still[y]).collect();
    let drawn = |y: &usize| rb[*y].iter().any(|v| v.abs_diff(rb[*y][0]) > 12);
    if moved.len() * 50 < h {
        // Nothing moved, but only a strip with something in it can say so.
        return ((0..h).filter(drawn).count() * 12 > h).then_some(Scrolled::By(0.0));
    }
    let busy: Vec<usize> = moved.into_iter().filter(drawn).collect();
    if busy.len() * 33 < h {
        return None;
    }
    // Most rows in agreement wins; a short overlap agrees by chance too easily.
    let mut best = (0, 0i64);
    for s in 1..(h * 9 / 10) as i64 {
        for s in [s, -s] {
            let (mut hit, mut all) = (0, 0);
            for (i, &y) in busy.iter().enumerate() {
                let from = y as i64 + s;
                if (0..h as i64).contains(&from) && !still[from as usize] {
                    all += 1;
                    hit += usize::from(same(&ra[from as usize], &rb[y]));
                }
                // Hopeless; most shifts end here.
                if i == 24 && hit * 4 < all {
                    break;
                }
            }
            if all * 12 >= busy.len() && hit >= 12 && hit * 10 >= all * 7 && hit > best.0 {
                best = (hit, s);
            }
        }
    }
    Some(if best.0 > 0 { Scrolled::By(best.1 as f64 / h as f64) } else { Scrolled::Past })
}

/// A coarse brightness map of the screen, cheap to build and compare.
#[derive(Clone, PartialEq)]
pub struct Thumb {
    cells: Vec<[u8; 4]>,
}

const GW: usize = 96;
const GH: usize = 54;

impl Thumb {
    pub fn new(f: &Frame) -> Self {
        let (w, h) = (f.w as usize, f.h as usize);
        let mut cells = vec![[0u8; 4]; GW * GH];
        if w < GW || h < GH {
            return Self { cells };
        }
        for (i, cell) in cells.iter_mut().enumerate() {
            let (gx, gy) = (i % GW, i / GW);
            let (x0, x1) = (gx * w / GW, (gx + 1) * w / GW);
            let (y0, y1) = (gy * h / GH, (gy + 1) * h / GH);
            // Quadrant means keep a caret or a checkbox tick visible.
            let mut sum = [0u32; 4];
            let mut n = [0u32; 4];
            let sx = ((x1 - x0) / 8).max(1);
            let sy = ((y1 - y0) / 8).max(1);
            for y in (y0..y1).step_by(sy) {
                let row = y * w * 4;
                let qy = usize::from(y - y0 >= (y1 - y0) / 2) * 2;
                for x in (x0..x1).step_by(sx) {
                    let q = qy + usize::from(x - x0 >= (x1 - x0) / 2);
                    let p = &f.data[row + x * 4..row + x * 4 + 3];
                    sum[q] += (p[0] as u32 + 2 * p[1] as u32 + p[2] as u32) / 4;
                    n[q] += 1;
                }
            }
            for q in 0..4 {
                cell[q] = (sum[q] / n[q].max(1)) as u8;
            }
        }
        Self { cells }
    }

    /// Fraction of the screen that differs, skipping `ignore` areas.
    pub fn diff(&self, other: &Self, ignore: &[Rect]) -> f64 {
        let mut changed = 0usize;
        let mut total = 0usize;
        for (i, (a, b)) in self.cells.iter().zip(&other.cells).enumerate() {
            let cx = ((i % GW) as f64 + 0.5) / GW as f64;
            let cy = ((i / GW) as f64 + 0.5) / GH as f64;
            if ignore.iter().any(|r| r.contains(cx, cy, 0.012)) {
                continue;
            }
            total += 1;
            if a.iter().zip(b).any(|(p, q)| p.abs_diff(*q) > 5) {
                changed += 1;
            }
        }
        changed as f64 / total.max(1) as f64
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solid(w: u32, h: u32, v: u8) -> Frame {
        Frame { w, h, data: vec![v; (w * h * 4) as usize] }
    }

    #[test]
    fn detects_small_changes_and_ignores_overlay() {
        let a = solid(1920, 1080, 200);
        let mut b = a.clone();
        for y in 500..520 {
            for x in 900..920 {
                b.data[(y * 1920 + x) * 4 + 1] = 0;
            }
        }
        let (ta, tb) = (Thumb::new(&a), Thumb::new(&b));
        assert_eq!(ta.diff(&ta, &[]), 0.0);
        assert!(ta.diff(&tb, &[]) > 0.0);
        let hide = Rect { x: 0.45, y: 0.44, w: 0.05, h: 0.06 };
        assert_eq!(ta.diff(&tb, &[hide]), 0.0);
    }

    #[test]
    fn wide_screens_keep_their_height() {
        for (w, h, want) in [(1920.0, 1080.0, (1280, 720)), (3440.0, 1440.0, (1720, 720)), (5120.0, 1440.0, (2048, 576)), (2560.0, 1600.0, (1280, 800)), (1080.0, 1920.0, (720, 1280)), (1024.0, 600.0, (1024, 600))] {
            assert_eq!(shot_size(w, h, 1280), want, "{w}x{h}");
        }
        let e = Encoder::default().encode(&solid(3440, 1440, 90), None, 1280, 70, &[]).unwrap();
        assert_eq!((e.w, e.h), (1720, 720));
    }

    /// Lines of made-up text, `up` pixels further down the page.
    fn page(up: usize) -> Frame {
        let mut f = solid(1600, 900, 240);
        for y in 0..900 {
            let line = (y + up) / 24;
            // A heading that stays put, and gaps between the lines.
            if y < 60 || (y + up) % 24 > 15 {
                continue;
            }
            for x in 100..1500 {
                let word = (line as u64 * 1000 + x as u64 / 40).wrapping_mul(0x9E37_79B9_7F4A_7C15);
                let word = ((word ^ word >> 31).wrapping_mul(0x94D0_49BB_1331_11EB) >> 50) as usize & 127;
                if word > 50 && (x * 31 + (y + up) % 24 * 17 + line * 13) % 5 < 2 {
                    f.data[(y * 1600 + x) * 4..][..3].fill((word % 60) as u8);
                }
            }
        }
        f
    }

    #[test]
    fn measures_scrolling() {
        let a = page(1000);
        for d in [24, 130, 430, 600] {
            assert_eq!(scrolled(&a, &page(1000 + d), 0.5), Some(Scrolled::By(d as f64 / 900.0)), "down {d}");
            assert_eq!(scrolled(&a, &page(1000 - d), 0.5), Some(Scrolled::By(-(d as f64) / 900.0)), "up {d}");
        }
        assert_eq!(scrolled(&a, &a, 0.5), Some(Scrolled::By(0.0)));
        assert_eq!(scrolled(&a, &page(9000), 0.5), Some(Scrolled::Past));
        assert_eq!(scrolled(&a, &solid(800, 600, 1), 0.5), None);
        assert_eq!(scrolled(&solid(1600, 900, 240), &solid(1600, 900, 240), 0.5), None);
        // Text only on the left, pointer in the empty middle.
        let left = |mut f: Frame| {
            f.data.chunks_exact_mut(6400).for_each(|r| r[2000..].fill(240));
            f
        };
        assert_eq!(scrolled(&left(page(1000)), &left(page(1300)), 0.55), Some(Scrolled::By(300.0 / 900.0)));
    }

    #[test]
    fn encodes_and_scales() {
        let f = solid(3840, 2160, 90);
        let e = Encoder::default().encode(&f, None, 1280, 70, &[]).unwrap();
        assert_eq!((e.w, e.h), (1280, 720));
        assert_eq!(&e.jpeg[..2], &[0xff, 0xd8]);
        let small = solid(800, 600, 90);
        let e = Encoder::default().encode(&small, None, 1280, 70, &[]).unwrap();
        assert_eq!((e.w, e.h), (800, 600));
        let z = Encoder::default().encode(&f, Some(Rect { x: 0.5, y: 0.5, w: 0.25, h: 0.25 }), 1280, 70, &[]).unwrap();
        assert_eq!((z.w, z.h), (1280, 720));
    }
}
