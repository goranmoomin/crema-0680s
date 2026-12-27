// SPDX-License-Identifier: GPL-2.0-only
//! The update engine: per-pixel state and frame generation.
//!
//! Every panel pixel has a working byte `new << 4 | old` (4-bit levels) and
//! a slot. Slot 0 is idle; slots 1..=255 are running waveforms, each with its
//! own LUT and frame counter, like stock's LUT slots (notes/epdc-engine.md).
//! A partial update claims the idle pixels of its area whose level differs
//! from the target; a full update waits until nothing runs and claims every
//! pixel of its area. A pixel that is mid-waveform keeps going; requests that
//! found such pixels with a different target stay queued and claim them once
//! a slot finishes, so every pixel ends at its newest target.

use std::collections::VecDeque;
use std::sync::Arc;

use crate::panel::{COLS, DATA_COL, DATA_LINE, LT, ROWS};
use crate::wbf::{Lut, Waveform};

/// Panel rows r0..r1 and columns c0..c1.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Area {
    pub r0: usize,
    pub r1: usize,
    pub c0: usize,
    pub c1: usize,
}

impl Area {
    pub fn size(&self) -> usize {
        (self.r1 - self.r0) * (self.c1 - self.c0)
    }

    fn union(a: Option<Area>, b: Option<Area>) -> Option<Area> {
        match (a, b) {
            (Some(a), Some(b)) => Some(Area {
                r0: a.r0.min(b.r0),
                r1: a.r1.max(b.r1),
                c0: a.c0.min(b.c0),
                c1: a.c1.max(b.c1),
            }),
            (a, b) => a.or(b),
        }
    }
}

/// Where frames are written, write only: all words and the pitch in words.
pub(crate) trait Frame {
    fn words(&mut self) -> (&mut [u16], usize);
}


/// An update: new target levels for an area, and how to drive them.
pub(crate) struct Request {
    pub area: Area,
    /// 4-bit levels, row-major over the area.
    pub levels: Vec<u8>,
    pub waveform: Waveform,
    pub full: bool,
}

struct Pending {
    area: Area,
    /// 4-bit levels, row-major over `area`.
    levels: Vec<u8>,
    waveform: Waveform,
    full: bool,
    /// Already claimed what it could and waits for busy pixels.
    tried: bool,
}

struct Slot {
    lut: Arc<Lut>,
    frame: usize,
    /// Bounding box of the claimed pixels.
    area: Option<Area>,
}

pub(crate) struct Engine {
    /// new << 4 | old per pixel.
    wb: Vec<u8>,
    slot: Vec<u8>,
    slots: Vec<Option<Slot>>,
    pending: VecDeque<Pending>,
    luts: Vec<Arc<Lut>>,
    /// Drive codes of the current frame of every slot; row 0 stays zero.
    tab: Box<[[u8; 256]; 256]>,
    /// A slot finished since the last `start`.
    released: bool,
}

impl Engine {
    /// `luts` are indexed by `Waveform`. The screen starts as all white.
    pub fn new(luts: Vec<Lut>) -> Engine {
        Engine {
            wb: vec![0xff; ROWS * COLS],
            slot: vec![0; ROWS * COLS],
            slots: (0..256).map(|_| None).collect(),
            pending: VecDeque::new(),
            luts: luts.into_iter().map(Arc::new).collect(),
            tab: Box::new([[0; 256]; 256]),
            released: false,
        }
    }

    /// Queue a request; its target levels stay attached until it claims pixels.
    pub fn apply(&mut self, req: Request) {
        self.pending.push_back(Pending {
            area: req.area,
            levels: req.levels,
            waveform: req.waveform,
            full: req.full,
            tried: false,
        });
    }

    /// Drop queued requests that have not started.
    pub fn drop_pending(&mut self) {
        self.pending.clear();
    }

    pub fn has_pending(&self) -> bool {
        !self.pending.is_empty()
    }

    fn running(&self) -> bool {
        self.slots.iter().flatten().any(|s| s.area.is_some())
    }

    fn alloc(&mut self, waveform: Waveform) -> Option<u8> {
        let lut = self.luts[waveform as usize].clone();
        if lut.is_empty() {
            return None;
        }
        let s = (1..256).find(|&s| self.slots[s].is_none())?;
        self.slots[s] = Some(Slot { lut, frame: 0, area: None });
        Some(s as u8)
    }

    /// Claim pixels of `p` for slot `s`. Returns whether some busy pixel has
    /// a different target and must be retried later.
    fn claim(&mut self, p: &Pending, s: u8) -> bool {
        let a = p.area;
        let w = a.c1 - a.c0;
        let is_init = p.waveform == Waveform::Init;
        let mut got: Option<Area> = None;
        let mut collided = false;
        for (ri, r) in (a.r0..a.r1).enumerate() {
            let px = r * COLS + a.c0..r * COLS + a.c1;
            let row_levels = &p.levels[ri * w..(ri + 1) * w];
            let (mut c0, mut c1) = (usize::MAX, 0);
            let pixels = row_levels.iter().zip(&mut self.slot[px.clone()]).zip(&mut self.wb[px]);
            for (c, ((&lvl, slot), wb)) in (a.c0..).zip(pixels) {
                // INIT physically clears the panel to white regardless of input pixels
                let t = if is_init { 15 } else { lvl };
                if *slot == 0 {
                    let cur = *wb & 15;
                    if p.full || is_init || t != cur {
                        *wb = t << 4 | cur;
                        *slot = s;
                        c0 = c0.min(c);
                        c1 = c + 1;
                    }
                } else if t != *wb >> 4 {
                    collided = true;
                }
            }
            if c1 > 0 {
                got = Area::union(got, Some(Area { r0: r, r1: r + 1, c0, c1 }));
            }
        }
        let slot = self.slots[s as usize].as_mut().unwrap();
        slot.area = Area::union(slot.area, got);
        collided
    }

    /// Start what can start: full updates once nothing runs (and everything
    /// queued after them waits too), partial updates at once, one slot per
    /// waveform per call.
    pub fn start(&mut self) {
        let released = std::mem::take(&mut self.released);
        let mut batch: Vec<(Waveform, u8)> = Vec::new();
        let mut i = 0;
        while i < self.pending.len() {
            let waveform = self.pending[i].waveform;
            let full = self.pending[i].full || waveform == Waveform::Init;
            if self.luts[waveform as usize].is_empty() {
                self.pending.remove(i);
                continue;
            }
            if full {
                if self.running() {
                    break;
                }
                let Some(s) = self.alloc(waveform) else { break };
                let p = self.pending.remove(i).unwrap();
                self.claim(&p, s);
                continue;
            }
            if self.pending[i].tried && !released {
                i += 1;
                continue;
            }
            let s = match batch.iter().find(|b| b.0 == waveform) {
                Some(b) => b.1,
                None => match self.alloc(waveform) {
                    Some(s) => {
                        batch.push((waveform, s));
                        s
                    }
                    None => break,
                },
            };
            let p = self.pending.remove(i).unwrap();
            if self.claim(&p, s) {
                let mut p = p;
                p.tried = true;
                self.pending.insert(i, p);
                i += 1;
            }
        }
        // Slots that found nothing to drive
        for s in self.slots.iter_mut() {
            if s.as_ref().is_some_and(|s| s.area.is_none()) {
                *s = None;
            }
        }
    }

    fn active_area(&self) -> Option<Area> {
        self.slots.iter().flatten().fold(None, |a, s| Area::union(a, s.area))
    }

    /// Write the next frame into `buf` (which holds the template and drive
    /// codes in `dirty`) and advance every slot by one frame. Returns false
    /// if the frame would be all idle and `buf` is already idle, so there is
    /// nothing to send.
    pub fn render(&mut self, buf: &mut impl Frame, tmpl: &[u16], dirty: &mut Option<Area>) -> bool {
        let active = self.active_area();
        let Some(reg) = Area::union(active, *dirty) else {
            return false;
        };
        for (s, slot) in self.slots.iter().enumerate() {
            if let Some(slot) = slot {
                self.tab[s] = slot.lut[slot.frame];
            }
        }
        let (j0, j1) = (reg.c0 / 4, reg.c1.div_ceil(4));
        let (words, pitch) = buf.words();
        let lines = words.chunks_mut(pitch).skip(DATA_LINE + reg.r0);
        let tab = &*self.tab;
        for (r, line) in (reg.r0..reg.r1).zip(lines) {
            let w0 = (DATA_LINE + r) * LT + DATA_COL;
            let dst = &mut line[DATA_COL + j0..DATA_COL + j1];
            let t = &tmpl[w0 + j0..w0 + j1];
            let px = r * COLS + j0 * 4..r * COLS + j1 * 4;
            let slots = self.slot[px.clone()].chunks_exact(4);
            let wbs = self.wb[px].chunks_exact(4);
            for (((d, t), s), w) in dst.iter_mut().zip(t).zip(slots).zip(wbs) {
                let code = |k: usize| tab[s[k] as usize][w[k] as usize] & 3;
                let v = code(0) << 6 | code(1) << 4 | code(2) << 2 | code(3);
                *d = t | (v as u16) << 8;
            }
        }
        *dirty = active;
        self.advance();
        true
    }

    fn advance(&mut self) {
        for s in 1..256 {
            let Some(slot) = self.slots[s].as_mut() else { continue };
            slot.frame += 1;
            if slot.frame < slot.lut.len() {
                continue;
            }
            // Done: every pixel of the slot is now at its new level
            let a = slot.area.unwrap();
            for r in a.r0..a.r1 {
                let px = r * COLS + a.c0..r * COLS + a.c1;
                for (slot, wb) in self.slot[px.clone()].iter_mut().zip(&mut self.wb[px]) {
                    if *slot == s as u8 {
                        *slot = 0;
                        *wb = (*wb >> 4) * 0x11;
                    }
                }
            }
            self.slots[s] = None;
            self.released = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::panel::LINES;

    struct Mem(Vec<u16>);

    impl Frame for Mem {
        fn words(&mut self) -> (&mut [u16], usize) {
            (&mut self.0, LT)
        }
    }

    impl Mem {
        fn code(&self, r: usize, c: usize) -> u16 {
            self.0[(DATA_LINE + r) * LT + DATA_COL + c / 4] >> 8 >> ((3 - c % 4) * 2) & 3
        }
    }

    /// Every waveform: `n` frames of 1 (black) when darker, 2 (white) when lighter.
    fn engine(n: usize) -> Engine {
        let mut f = [0u8; 256];
        for new in 0..16 {
            for old in 0..16 {
                f[new << 4 | old] = if new < old { 1 } else if new > old { 2 } else { 0 };
            }
        }
        Engine::new(vec![vec![f; n]; 8])
    }

    fn request(e: &mut Engine, a: Area, level: u8, waveform: Waveform, full: bool) {
        e.apply(Request { area: a, levels: vec![level; a.size()], waveform, full });
    }

    const A: Area = Area { r0: 10, r1: 20, c0: 101, c1: 107 };

    #[test]
    fn partial_update() {
        let mut e = engine(3);
        let mut m = Mem(vec![0x3c; LT * LINES]);
        let mut dirty = None;
        request(&mut e, A, 0, Waveform::Du, false);
        e.start();
        for _ in 0..3 {
            assert!(e.render(&mut m, &vec![0x3c; LT * LINES], &mut dirty));
            assert_eq!(m.code(10, 101), 1);
            assert_eq!(m.code(19, 106), 1);
            assert_eq!(m.code(10, 100), 0);
            assert_eq!(m.code(9, 101), 0);
            assert_eq!(m.0[(DATA_LINE + 10) * LT + DATA_COL + 25] & 0xff, 0x3c);
        }
        // One idle frame clears the codes, then there is nothing to send
        assert!(e.render(&mut m, &vec![0x3c; LT * LINES], &mut dirty));
        assert_eq!(m.code(10, 101), 0);
        assert!(!e.render(&mut m, &vec![0x3c; LT * LINES], &mut dirty));
        assert_eq!(e.wb[10 * COLS + 101], 0x00);
        assert_eq!(e.wb[10 * COLS + 100], 0xff);
    }

    #[test]
    fn unchanged_pixels_are_not_driven() {
        let mut e = engine(3);
        let mut dirty = None;
        let mut m = Mem(vec![0; LT * LINES]);
        request(&mut e, A, 15, Waveform::Du, false);
        e.start();
        assert!(!e.render(&mut m, &vec![0; LT * LINES], &mut dirty));
    }

    #[test]
    fn busy_pixels_pick_up_the_newest_target() {
        let mut e = engine(3);
        let mut dirty = None;
        let mut m = Mem(vec![0; LT * LINES]);
        let t = vec![0; LT * LINES];
        request(&mut e, A, 0, Waveform::Du, false);
        e.start();
        e.render(&mut m, &t, &mut dirty);
        // Back to white while still going black: waits for the first update
        request(&mut e, A, 15, Waveform::Gc16, false);
        e.start();
        assert!(e.has_pending());
        let mut frames = 1;
        while e.render(&mut m, &t, &mut dirty) {
            e.start();
            if m.code(12, 103) == 2 {
                assert!(frames >= 3);
            }
            frames += 1;
        }
        assert!(!e.has_pending());
        assert_eq!(frames, 3 + 3 + 1);
        assert!(e.wb.iter().all(|&w| w == 0xff));
        assert!(e.slot.iter().all(|&s| s == 0));
    }

    #[test]
    fn full_update_waits_and_drives_every_pixel() {
        let mut e = engine(2);
        let mut dirty = None;
        let mut m = Mem(vec![0; LT * LINES]);
        let t = vec![0; LT * LINES];
        let b = Area { r0: 0, r1: 1, c0: 0, c1: 8 };
        request(&mut e, A, 0, Waveform::Du, false);
        request(&mut e, b, 15, Waveform::Gc16, true);
        // Queued behind the full update although its pixels are free
        request(&mut e, Area { r0: 30, r1: 31, c0: 0, c1: 4 }, 0, Waveform::Du, false);
        e.start();
        assert_eq!(e.slot[b.c0], 0);
        assert_eq!(e.slot[30 * COLS], 0);
        e.render(&mut m, &t, &mut dirty);
        e.start();
        e.render(&mut m, &t, &mut dirty);
        e.start();
        // First update done: the full one claimed unchanged pixels, and the partial one started
        assert_ne!(e.slot[b.c0], 0);
        assert_ne!(e.slot[30 * COLS], 0);
        assert!(!e.has_pending());
    }

    #[test]
    fn init_then_du_preserves_order_and_state() {
        let mut e = engine(2);
        let mut dirty = None;
        let mut m = Mem(vec![0; LT * LINES]);
        let t = vec![0; LT * LINES];
        // Both queued in the same intake: INIT clears to white, then DU draws black
        request(&mut e, A, 15, Waveform::Init, true);
        request(&mut e, A, 0, Waveform::Du, false);
        e.start();
        // During INIT, the pixels target white (15), not black (0)
        assert_eq!(e.wb[10 * COLS + 101] >> 4, 15);
        assert!(e.has_pending());
        while e.render(&mut m, &t, &mut dirty) {
            e.start();
        }
        assert!(!e.has_pending());
        assert_eq!(e.wb[10 * COLS + 101], 0x00);
    }

    #[test]
    fn du_followed_by_gc16_keeps_gc16_for_gray() {
        let mut luts = vec![vec![[0u8; 256]; 2]; 8];
        // DU only drives black (0) and white (15), leaving gray (7) at code 0
        for old in 0..16 {
            luts[Waveform::Du as usize][0][old] = if old > 0 { 1 } else { 0 };
            luts[Waveform::Du as usize][1][old] = if old > 0 { 1 } else { 0 };
            luts[Waveform::Gc16 as usize][0][7 << 4 | old] = 1;
            luts[Waveform::Gc16 as usize][1][7 << 4 | old] = 1;
        }
        let mut e = Engine::new(luts);
        let mut dirty = None;
        let mut m = Mem(vec![0; LT * LINES]);
        let t = vec![0; LT * LINES];
        request(&mut e, A, 0, Waveform::Du, false);
        request(&mut e, A, 7, Waveform::Gc16, false);
        e.start();
        // DU claimed level 0; GC16 stays queued for level 7
        assert_eq!(e.wb[10 * COLS + 101] >> 4, 0);
        assert!(e.has_pending());
        let mut saw_gc16_drive = false;
        while e.render(&mut m, &t, &mut dirty) {
            if e.wb[10 * COLS + 101] >> 4 == 7 && m.code(10, 101) == 1 {
                saw_gc16_drive = true;
            }
            e.start();
        }
        assert!(saw_gc16_drive);
        assert_eq!(e.wb[10 * COLS + 101], 0x77);
    }
}
