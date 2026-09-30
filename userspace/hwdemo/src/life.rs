// SPDX-License-Identifier: GPL-2.0-only
//! Conway's Game of Life on a torus, and the page that animates it with A2.

use std::time::{Duration, Instant};

use epd::Rect;

use crate::font::{Align, Weight};
use crate::touch::Phase;
use crate::ui::{contains, BLACK, CAPTION, MARGIN, MUTED, ROW, WHITE};
use crate::{button, App, CONTENT_W, CONTENT_Y};

pub struct Life {
    pub w: usize,
    pub h: usize,
    cells: Vec<bool>,
    pub generation: u32,
    rng: u64,
}

/// Gosper's glider gun, as (x, y) offsets.
const GUN: [(usize, usize); 36] = [
    (0, 4), (0, 5), (1, 4), (1, 5), (10, 4), (10, 5), (10, 6), (11, 3), (11, 7), (12, 2), (12, 8),
    (13, 2), (13, 8), (14, 5), (15, 3), (15, 7), (16, 4), (16, 5), (16, 6), (17, 5), (20, 2),
    (20, 3), (20, 4), (21, 2), (21, 3), (21, 4), (22, 1), (22, 5), (24, 0), (24, 1), (24, 5),
    (24, 6), (34, 2), (34, 3), (35, 2), (35, 3),
];

impl Life {
    pub fn new(w: usize, h: usize, seed: u64) -> Life {
        Life { w, h, cells: vec![false; w * h], generation: 0, rng: seed | 1 }
    }

    pub fn alive(&self, x: usize, y: usize) -> bool {
        self.cells[y * self.w + x]
    }

    pub fn set(&mut self, x: usize, y: usize, v: bool) {
        self.cells[y * self.w + x] = v;
    }

    pub fn population(&self) -> usize {
        self.cells.iter().filter(|&&c| c).count()
    }

    /// About a third of the cells alive, at random (xorshift).
    pub fn randomize(&mut self) {
        for c in self.cells.iter_mut() {
            self.rng ^= self.rng << 13;
            self.rng ^= self.rng >> 7;
            self.rng ^= self.rng << 17;
            *c = self.rng % 3 == 0;
        }
        self.generation = 0;
    }

    /// Two glider guns firing at each other across an empty board.
    pub fn guns(&mut self) {
        self.cells.fill(false);
        for &(x, y) in &GUN {
            self.set(x + 2, y + 2, true);
            // Mirrored, lower on the board
            self.set(self.w - 3 - x, self.h / 2 + y, true);
        }
        self.generation = 0;
    }

    /// Advance one generation. Returns the cells that changed.
    pub fn step(&mut self) -> Vec<(usize, usize)> {
        let (w, h) = (self.w, self.h);
        let mut next = vec![false; w * h];
        let mut changed = Vec::new();
        for y in 0..h {
            for x in 0..w {
                let mut n = 0;
                for (dx, dy) in [(w - 1, h - 1), (0, h - 1), (1, h - 1), (w - 1, 0), (1, 0), (w - 1, 1), (0, 1), (1, 1)] {
                    n += self.alive((x + dx) % w, (y + dy) % h) as u32;
                }
                let alive = self.alive(x, y);
                next[y * w + x] = n == 3 || (alive && n == 2);
                if next[y * w + x] != alive {
                    changed.push((x, y));
                }
            }
        }
        self.cells = next;
        self.generation += 1;
        changed
    }
}

const CELL: i32 = 16;
const COLS: usize = 63;
const ROWS: usize = 71;
const INFO: Rect = Rect::new(MARGIN, CONTENT_Y + ROW + 8, CONTENT_W, 32);
const GRID: Rect = Rect::new(MARGIN, CONTENT_Y + ROW + 56, COLS as i32 * CELL, ROWS as i32 * CELL);
/// A2 takes 10 frames (about 120 ms), so each generation is done before the next.
const GENERATION: Duration = Duration::from_millis(150);
const BUTTONS: [&str; 4] = ["Pause", "Random", "Guns", "Clean"];

fn button_rect(i: usize) -> Rect {
    let w = (CONTENT_W - 3 * 16) / 4;
    Rect::new(MARGIN + i as i32 * (w + 16), CONTENT_Y, w, ROW)
}

pub struct Page {
    life: Life,
    running: bool,
    next: Instant,
}

impl Page {
    pub fn new(seed: u64) -> Page {
        let mut life = Life::new(COLS, ROWS, seed);
        life.randomize();
        Page { life, running: true, next: Instant::now() }
    }
}

impl App {
    fn draw_life_buttons(&mut self) {
        for (i, label) in BUTTONS.iter().enumerate() {
            let label = if i == 0 && !self.life.running { "Run" } else { label };
            button(&mut self.c, &mut self.f, button_rect(i), label, false);
        }
    }

    fn draw_info(&mut self) {
        self.c.fill(INFO, WHITE);
        let l = &self.life.life;
        let s = format!("Generation {}, population {}, A2 waveform", l.generation, l.population());
        self.f.draw_in(&mut self.c, INFO, Align::Left, Weight::Medium, CAPTION, &s, MUTED);
    }

    /// The inside of a cell, black if alive.
    fn draw_cell(&mut self, x: usize, y: usize) -> Rect {
        let r = Rect::new(GRID.x + x as i32 * CELL + 2, GRID.y + y as i32 * CELL + 2, CELL - 3, CELL - 3);
        self.c.fill(r, if self.life.life.alive(x, y) { BLACK } else { WHITE });
        r
    }

    fn draw_cells(&mut self) {
        // Faint grid lines, drawn with GC16 and never touched by A2; one more
        // line closes the right and bottom edges
        self.c.fill(Rect::new(GRID.x, GRID.y, GRID.w + 1, GRID.h + 1), 215);
        for y in 0..ROWS {
            for x in 0..COLS {
                let r = Rect::new(GRID.x + x as i32 * CELL + 1, GRID.y + y as i32 * CELL + 1, CELL - 1, CELL - 1);
                self.c.fill(r, WHITE);
                self.draw_cell(x, y);
            }
        }
    }

    pub fn draw_life(&mut self) {
        self.draw_life_buttons();
        self.draw_info();
        self.draw_cells();
    }

    pub fn life_tick(&mut self) {
        let now = Instant::now();
        if !self.life.running || now < self.life.next {
            return;
        }
        self.life.next = now + GENERATION;
        // One update per grid row with changes; A2 drives only the changed cells
        let changed = self.life.life.step();
        for row in changed.chunk_by(|a, b| a.1 == b.1) {
            let first = self.draw_cell(row[0].0, row[0].1);
            let mut last = first;
            for &(x, y) in &row[1..] {
                last = self.draw_cell(x, y);
            }
            self.fast(Rect::new(first.x, first.y, last.x + last.w - first.x, first.h));
        }
        if self.life.life.generation % 20 == 0 {
            self.draw_info();
            self.text(INFO);
        }
    }

    pub fn life_touch(&mut self, phase: Phase, p: (i32, i32)) {
        if phase == Phase::Up {
            return;
        }
        if contains(GRID, p) {
            // Draw live cells with a finger
            let (x, y) = (((p.0 - GRID.x) / CELL) as usize, ((p.1 - GRID.y) / CELL) as usize);
            if !self.life.life.alive(x, y) {
                self.life.life.set(x, y, true);
                let r = self.draw_cell(x, y);
                self.fast(r);
            }
            return;
        }
        let Some(i) = (0..BUTTONS.len()).find(|&i| contains(button_rect(i), p)) else { return };
        if phase != Phase::Down {
            return;
        }
        match i {
            0 => {
                self.life.running = !self.life.running;
                self.draw_life_buttons();
                self.quick(button_rect(0));
                return;
            }
            1 => self.life.life.randomize(),
            2 => self.life.life.guns(),
            _ => {}
        }
        // New board or Clean: flash the grid, which also clears A2 ghosting
        self.draw_cells();
        self.flash(GRID);
        self.draw_info();
        self.text(INFO);
    }
}
