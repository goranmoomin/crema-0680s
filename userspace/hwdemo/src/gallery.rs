// SPDX-License-Identifier: GPL-2.0-only
//! Gallery page: a scene ray traced on the device in 16 gray levels, the
//! panel's gray ramp and type samples. Tapping the picture orbits the camera.

use std::thread;
use std::time::{Duration, Instant};

use epd::Rect;

use crate::font::{Align, Weight};
use crate::touch::Phase;
use crate::ui::{contains, BLACK, BODY, CAPTION, DISPLAY, MARGIN, MUTED, RULE, TITLE, WHITE};
use crate::{raytrace, App, Event, Tab, CONTENT_W, CONTENT_Y};

const TITLE_RECT: Rect = Rect::new(MARGIN, CONTENT_Y, CONTENT_W, 40);
const CAPTION_RECT: Rect = Rect::new(MARGIN, CONTENT_Y + 40, CONTENT_W, 32);
const IMAGE: Rect = Rect::new(MARGIN, CONTENT_Y + 88, CONTENT_W, 760);
const RAMP: Rect = Rect::new(MARGIN, IMAGE.y + IMAGE.h + 32, CONTENT_W, 48);

pub struct Gallery {
    angle: f32,
    image: Option<Vec<u8>>,
    caption: String,
    rendering: bool,
}

impl Gallery {
    pub fn new() -> Gallery {
        Gallery { angle: 0.5, image: None, caption: String::new(), rendering: false }
    }
}

impl Gallery {
    /// The last rendered picture.
    pub fn image(&self) -> Option<&[u8]> {
        self.image.as_deref()
    }
}

pub fn image_rect() -> Rect {
    IMAGE
}

impl App {
    fn draw_caption(&mut self) {
        self.c.fill(CAPTION_RECT, WHITE);
        let caption = self.gallery.caption.clone();
        self.f.draw_in(&mut self.c, CAPTION_RECT, Align::Left, Weight::Medium, CAPTION, &caption, MUTED);
    }

    pub fn draw_gallery(&mut self) {
        self.f.draw_in(&mut self.c, TITLE_RECT, Align::Left, Weight::SemiBold, TITLE, "Ray traced on this reader", BLACK);
        if self.gallery.image.is_none() {
            self.start_render();
        }
        self.draw_caption();
        match &self.gallery.image {
            Some(img) => self.c.put(IMAGE, img),
            None => {
                self.c.fill(IMAGE, 238);
                self.f.draw_in(&mut self.c, IMAGE, Align::Center, Weight::Medium, BODY, "Rendering", MUTED);
            }
        }

        // The panel's 16 gray levels, framed so that white shows
        self.c.border(Rect::new(RAMP.x - RULE, RAMP.y - RULE, RAMP.w + 2 * RULE, RAMP.h + 2 * RULE), RULE, BLACK);
        for i in 0..16 {
            let x0 = RAMP.x + RAMP.w * i / 16;
            let x1 = RAMP.x + RAMP.w * (i + 1) / 16;
            self.c.fill(Rect::new(x0, RAMP.y, x1 - x0, RAMP.h), (i * 17) as u8);
            let label = Rect::new(x0, RAMP.y + RAMP.h + 8, x1 - x0, 32);
            self.f.draw_in(&mut self.c, label, Align::Center, Weight::Medium, CAPTION, &i.to_string(), MUTED);
        }

        let y = RAMP.y + RAMP.h + 72;
        let lines = [(64, Weight::Medium, DISPLAY, "Inter on e-ink", BLACK), (40, Weight::Medium, BODY, "The quick brown fox jumps over the lazy dog.", BLACK), (32, Weight::Medium, CAPTION, "Shaped with kerning, 16 gray levels at 300 dpi, 0123456789", MUTED)];
        let mut r = Rect::new(MARGIN, y, CONTENT_W, 0);
        for (h, w, px, s, v) in lines {
            r = Rect::new(r.x, r.y + r.h, r.w, h);
            self.f.draw_in(&mut self.c, r, Align::Left, w, px, s, v);
        }
    }

    fn start_render(&mut self) {
        if self.gallery.rendering {
            return;
        }
        self.gallery.rendering = true;
        self.gallery.caption = "Rendering on all eight cores".into();
        let (tx, angle) = (self.tx.clone(), self.gallery.angle);
        thread::spawn(move || {
            let t = Instant::now();
            let img = raytrace::render(IMAGE.w as usize, IMAGE.h as usize, angle);
            let _ = tx.send(Event::Rendered(img, t.elapsed()));
        });
    }

    pub fn rendered(&mut self, img: Vec<u8>, took: Duration) {
        eprintln!("hwdemo: ray traced in {} ms", took.as_millis());
        self.gallery.rendering = false;
        self.gallery.caption =
            format!("{} x {}, 4 rays per pixel, 16 grays, {} ms. Tap to orbit.", IMAGE.w, IMAGE.h, took.as_millis());
        self.gallery.image = Some(img);
        if self.tab != Tab::Gallery {
            return;
        }
        self.c.put(IMAGE, self.gallery.image.as_ref().unwrap());
        self.flash(IMAGE);
        self.draw_caption();
        self.text(CAPTION_RECT);
    }

    pub fn gallery_touch(&mut self, phase: Phase, p: (i32, i32)) {
        if phase != Phase::Down || !contains(IMAGE, p) || self.gallery.rendering {
            return;
        }
        self.gallery.angle += 0.7;
        self.start_render();
        self.draw_caption();
        self.text(CAPTION_RECT);
    }
}
