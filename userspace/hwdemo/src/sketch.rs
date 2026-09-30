// SPDX-License-Identifier: GPL-2.0-only
//! Sketch page: drawing with up to ten fingers at once, three pen sizes and
//! an eraser. Strokes use DU, which only ever sees black or white pixels.

use epd::Rect;

use crate::font::{Align, Weight};
use crate::touch::Phase;
use crate::ui::{contains, inset, BLACK, BODY, MARGIN, MUTED, ROW, RULE, WHITE};
use crate::{button, segment, segmented, App, CONTENT_W, CONTENT_Y, TABS_Y, W};

const TOOLS: [&str; 4] = ["Fine", "Medium", "Bold", "Eraser"];
const RADIUS: [i32; 4] = [2, 5, 10, 28];
const ERASER: usize = 3;
const CLEAR: Rect = Rect::new(W - MARGIN - 160, CONTENT_Y, 160, ROW);
const TOOLBAR: Rect = Rect::new(MARGIN, CONTENT_Y, CONTENT_W - 160 - 32, ROW);
const PAPER: Rect = Rect::new(MARGIN, CONTENT_Y + ROW + 16, CONTENT_W, TABS_Y - 16 - (CONTENT_Y + ROW + 16));

pub fn tool_center(i: usize) -> (i32, i32) {
    let r = segment(TOOLBAR, TOOLS.len(), i);
    (r.x + r.w / 2, r.y + r.h / 2)
}

/// Inside the paper's border.
fn ink_area() -> Rect {
    inset(PAPER, RULE)
}

pub struct Sketch {
    tool: usize,
    /// Last point of each finger that is drawing.
    fingers: [Option<(i32, i32)>; 10],
    /// The drawing while another page is shown.
    saved: Option<Vec<u8>>,
}

impl Sketch {
    pub fn new() -> Sketch {
        Sketch { tool: 1, fingers: [None; 10], saved: None }
    }
}

impl App {
    fn draw_tools(&mut self) {
        segmented(&mut self.c, &mut self.f, TOOLBAR, &TOOLS, self.sketch.tool);
    }

    /// An empty sheet with its border and hint.
    fn draw_paper(&mut self) {
        self.c.fill(PAPER, WHITE);
        self.c.border(PAPER, RULE, BLACK);
        let hint = Rect::new(PAPER.x, PAPER.y + PAPER.h / 2 - ROW / 2, PAPER.w, ROW);
        self.f.draw_in(&mut self.c, hint, Align::Center, Weight::Medium, BODY, "Draw here, with up to ten fingers", MUTED);
    }

    pub fn draw_sketch(&mut self) {
        self.draw_tools();
        button(&mut self.c, &mut self.f, CLEAR, "Clear", false);
        self.draw_paper();
        if let Some(px) = self.sketch.saved.take() {
            self.c.put(ink_area(), &px);
        }
    }

    pub fn save_sketch(&mut self) {
        self.sketch.saved = Some(self.c.get(ink_area()));
        self.sketch.fingers = [None; 10];
    }

    pub fn sketch_touch(&mut self, id: usize, phase: Phase, p: (i32, i32)) {
        match phase {
            Phase::Down if contains(ink_area(), p) => self.sketch.fingers[id] = Some(p),
            Phase::Down => {
                if contains(CLEAR, p) {
                    self.draw_paper();
                    // A flash cleans the paper of stroke ghosts
                    self.flash(PAPER);
                } else if let Some(i) = (0..TOOLS.len()).find(|&i| contains(segment(TOOLBAR, TOOLS.len(), i), p)) {
                    self.sketch.tool = i;
                    self.draw_tools();
                    self.quick(TOOLBAR);
                }
                return;
            }
            Phase::Move => {}
            Phase::Up => {
                self.sketch.fingers[id] = None;
                return;
            }
        }
        let Some(last) = self.sketch.fingers[id] else { return };
        let tool = self.sketch.tool;
        let v = if tool == ERASER { WHITE } else { BLACK };
        let r = self.c.line(last, p, RADIUS[tool], v, ink_area());
        self.sketch.fingers[id] = Some(p);
        self.mono(r);
    }
}
