// SPDX-License-Identifier: GPL-2.0-only
//! Text in Inter (SIL Open Font License, fonts/LICENSE.txt): shaped with
//! rustybuzz, so the font's kerning applies, and rasterized with ab_glyph at
//! quarter-pixel horizontal positions, so letter spacing stays even. Edge
//! coverage is darkened a little, since e-ink renders light grays pale.

use std::collections::HashMap;

use ab_glyph::{point, Font as _, FontRef, GlyphId, PxScale};
use epd::Rect;
use rustybuzz::UnicodeBuffer;

use crate::ui::Canvas;

#[derive(Clone, Copy)]
pub enum Align {
    Left,
    Center,
    Right,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub enum Weight {
    Medium = 0,
    SemiBold = 1,
}

/// Coverage exponent below 1 darkens antialiased edges.
const DARKEN: f32 = 0.8;

struct Face {
    raster: FontRef<'static>,
    shaper: rustybuzz::Face<'static>,
    upem: f32,
    /// ab_glyph scales by the font's height, not its em.
    height: f32,
    cap: f32,
}

impl Face {
    fn new(data: &'static [u8]) -> Face {
        let raster = FontRef::try_from_slice(data).expect("embedded font");
        let shaper = rustybuzz::Face::from_slice(data, 0).expect("embedded font");
        let upem = shaper.units_per_em() as f32;
        Face { height: raster.height_unscaled(), cap: shaper.capital_height().unwrap_or(0) as f32, raster, shaper, upem }
    }
}

/// Coverage of one glyph at one size and quarter-pixel offset, placed
/// relative to the pen position on the baseline.
struct Bitmap {
    left: i32,
    top: i32,
    w: usize,
    alpha: Vec<u8>,
}

pub struct Fonts {
    faces: [Face; 2],
    cache: HashMap<(Weight, u16, u32, u8), Bitmap>,
}

impl Fonts {
    pub fn new() -> Fonts {
        Fonts {
            faces: [
                Face::new(include_bytes!("../fonts/Inter-Medium.ttf")),
                Face::new(include_bytes!("../fonts/Inter-SemiBold.ttf")),
            ],
            cache: HashMap::new(),
        }
    }

    /// Glyphs of `s` with their pen positions, and the advance width.
    fn shape(&self, w: Weight, px: u32, s: &str) -> (Vec<(u16, f32)>, f32) {
        let face = &self.faces[w as usize];
        let mut buf = UnicodeBuffer::new();
        buf.push_str(s);
        let out = rustybuzz::shape(&face.shaper, &[], buf);
        let k = px as f32 / face.upem;
        let mut x = 0.0;
        let mut glyphs = Vec::new();
        for (info, pos) in out.glyph_infos().iter().zip(out.glyph_positions()) {
            glyphs.push((info.glyph_id as u16, x + pos.x_offset as f32 * k));
            x += pos.x_advance as f32 * k;
        }
        (glyphs, x)
    }

    fn bitmap(&mut self, w: Weight, id: u16, px: u32, quarter: u8) -> &Bitmap {
        let face = &self.faces[w as usize];
        self.cache.entry((w, id, px, quarter)).or_insert_with(|| {
            let scale = PxScale::from(px as f32 * face.height / face.upem);
            let glyph = GlyphId(id).with_scale_and_position(scale, point(quarter as f32 / 4.0, 0.0));
            let Some(o) = face.raster.outline_glyph(glyph) else {
                return Bitmap { left: 0, top: 0, w: 0, alpha: Vec::new() };
            };
            let b = o.px_bounds();
            let (bw, bh) = (b.width() as usize, b.height() as usize);
            let mut alpha = vec![0u8; bw * bh];
            o.draw(|x, y, c| alpha[y as usize * bw + x as usize] = (c.clamp(0.0, 1.0).powf(DARKEN) * 255.0).round() as u8);
            Bitmap { left: b.min.x as i32, top: b.min.y as i32, w: bw, alpha }
        })
    }

    /// Height of capital letters in pixels.
    pub fn cap(&self, w: Weight, px: u32) -> i32 {
        let face = &self.faces[w as usize];
        (face.cap * px as f32 / face.upem).round() as i32
    }

    pub fn width(&self, w: Weight, px: u32, s: &str) -> i32 {
        self.shape(w, px, s).1.round() as i32
    }

    /// Draw `s` in gray `v` starting at `x` on baseline `y`, clipped to
    /// `clip`. Returns the width.
    pub fn draw(&mut self, c: &mut Canvas, (x, y): (i32, i32), w: Weight, px: u32, s: &str, v: u8, clip: Rect) -> i32 {
        let (glyphs, width) = self.shape(w, px, s);
        for (id, gx) in glyphs {
            let pos = x as f32 + gx;
            let ix = pos.floor();
            let quarter = ((pos - ix) * 4.0) as u8;
            let b = self.bitmap(w, id, px, quarter);
            c.blend(ix as i32 + b.left, y + b.top, b.w, &b.alpha, v, clip);
        }
        width.round() as i32
    }

    /// Draw `s` in `r`, aligned horizontally as `align` and with its
    /// capitals centered vertically. Returns the width.
    pub fn draw_in(&mut self, c: &mut Canvas, r: Rect, align: Align, w: Weight, px: u32, s: &str, v: u8) -> i32 {
        let width = self.width(w, px, s);
        let x = match align {
            Align::Left => r.x,
            Align::Center => r.x + (r.w - width) / 2,
            Align::Right => r.x + r.w - width,
        };
        let baseline = r.y + (r.h + self.cap(w, px)) / 2;
        self.draw(c, (x, baseline), w, px, s, v, r)
    }
}
