// SPDX-License-Identifier: GPL-2.0-only
//! An 8-bit gray portrait canvas with the drawing primitives the demo needs.

use epd::{Rect, HEIGHT, WIDTH};

pub const BLACK: u8 = 0;
pub const WHITE: u8 = 255;
/// Secondary text and hints.
pub const MUTED: u8 = 85;
/// Row separators.
pub const HAIRLINE: u8 = 200;

// Layout: positions and sizes are multiples of 8 px, text comes in four sizes
pub const MARGIN: i32 = 32;
pub const CAPTION: u32 = 22;
pub const BODY: u32 = 26;
pub const TITLE: u32 = 30;
pub const DISPLAY: u32 = 48;
/// Height of list rows and controls.
pub const ROW: i32 = 56;
/// Width of rules and outlines.
pub const RULE: i32 = 2;

pub struct Canvas {
    pub px: Vec<u8>,
}

/// The part of `r` inside `clip`.
pub fn intersect(r: Rect, clip: Rect) -> Rect {
    let x0 = r.x.max(clip.x);
    let y0 = r.y.max(clip.y);
    let x1 = (r.x + r.w).min(clip.x + clip.w);
    let y1 = (r.y + r.h).min(clip.y + clip.h);
    Rect::new(x0, y0, (x1 - x0).max(0), (y1 - y0).max(0))
}

pub fn contains(r: Rect, (x, y): (i32, i32)) -> bool {
    x >= r.x && x < r.x + r.w && y >= r.y && y < r.y + r.h
}

/// `r` shrunk by `d` on every side.
pub fn inset(r: Rect, d: i32) -> Rect {
    Rect::new(r.x + d, r.y + d, r.w - 2 * d, r.h - 2 * d)
}

impl Canvas {
    pub fn new() -> Canvas {
        Canvas { px: vec![WHITE; WIDTH * HEIGHT] }
    }

    fn rows(&mut self, r: Rect) -> impl Iterator<Item = &mut [u8]> {
        let r = intersect(r, Rect::full());
        self.px
            .chunks_exact_mut(WIDTH)
            .skip(r.y as usize)
            .take(r.h as usize)
            .map(move |row| &mut row[r.x as usize..(r.x + r.w) as usize])
    }

    pub fn fill(&mut self, r: Rect, v: u8) {
        for row in self.rows(r) {
            row.fill(v);
        }
    }

    /// A border of width `t` just inside `r`.
    pub fn border(&mut self, r: Rect, t: i32, v: u8) {
        self.fill(Rect::new(r.x, r.y, r.w, t), v);
        self.fill(Rect::new(r.x, r.y + r.h - t, r.w, t), v);
        self.fill(Rect::new(r.x, r.y, t, r.h), v);
        self.fill(Rect::new(r.x + r.w - t, r.y, t, r.h), v);
    }

    pub fn disc(&mut self, cx: i32, cy: i32, rad: i32, v: u8, clip: Rect) {
        for dy in -rad..=rad {
            let dx = ((rad * rad - dy * dy) as f32).sqrt() as i32;
            self.fill(intersect(Rect::new(cx - dx, cy + dy, 2 * dx + 1, 1), clip), v);
        }
    }

    /// A round-capped line of radius `rad`, clipped to `clip`. Returns the
    /// rectangle that changed.
    pub fn line(&mut self, (x0, y0): (i32, i32), (x1, y1): (i32, i32), rad: i32, v: u8, clip: Rect) -> Rect {
        let steps = (x1 - x0).abs().max((y1 - y0).abs()).max(1);
        for i in 0..=steps {
            self.disc(x0 + (x1 - x0) * i / steps, y0 + (y1 - y0) * i / steps, rad, v, clip);
        }
        let bbox = Rect::new(x0.min(x1) - rad, y0.min(y1) - rad, (x1 - x0).abs() + 2 * rad + 1, (y1 - y0).abs() + 2 * rad + 1);
        intersect(bbox, clip)
    }

    /// Blend gray `v` in with coverage `alpha` (w x h, row-major) at (x, y).
    pub fn blend(&mut self, x: i32, y: i32, w: usize, alpha: &[u8], v: u8, clip: Rect) {
        let clip = intersect(clip, Rect::full());
        for (dy, arow) in alpha.chunks_exact(w.max(1)).enumerate() {
            let py = y + dy as i32;
            if py < clip.y || py >= clip.y + clip.h {
                continue;
            }
            for (dx, &a) in arow.iter().enumerate() {
                let px = x + dx as i32;
                if a == 0 || px < clip.x || px >= clip.x + clip.w {
                    continue;
                }
                let p = &mut self.px[py as usize * WIDTH + px as usize];
                *p = ((*p as u32 * (255 - a as u32) + v as u32 * a as u32 + 127) / 255) as u8;
            }
        }
    }

    /// Copy `pixels` (r.w x r.h, row-major) into `r`.
    pub fn put(&mut self, r: Rect, pixels: &[u8]) {
        for (row, src) in self.rows(r).zip(pixels.chunks_exact(r.w as usize)) {
            row.copy_from_slice(src);
        }
    }

    /// The pixels of `r`, row-major.
    pub fn get(&mut self, r: Rect) -> Vec<u8> {
        self.rows(r).flat_map(|row| row.to_vec()).collect()
    }

    /// Round every pixel of `r` to black or white.
    pub fn threshold(&mut self, r: Rect) {
        for row in self.rows(r) {
            for p in row {
                *p = if *p < 128 { BLACK } else { WHITE };
            }
        }
    }
}
