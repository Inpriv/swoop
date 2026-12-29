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
        let scale = (long_edge as f64 / cw.max(ch)).min(if crop.is_some() { 4.0 } else { 1.0 });
        let w = ((cw * scale).round() as u32).max(1);
        let h = ((ch * scale).round() as u32).max(1);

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
