// SPDX-License-Identifier: GPL-2.0-only
//! Password entry for a Wi-Fi network: a text field and an on-screen
//! keyboard with letters, capitals and two symbol layers.

use epd::Rect;

use crate::font::{Align, Weight};
use crate::touch::Phase;
use crate::ui::{contains, BLACK, BODY, CAPTION, MARGIN, MUTED, RULE, TITLE, WHITE};
use crate::{button, App, CONTENT_W, CONTENT_Y, TABS_Y};

/// Letter rows per layer: lower case, upper case, symbols, more symbols.
const LAYERS: [[&str; 3]; 4] = [
    ["qwertyuiop", "asdfghjkl", "zxcvbnm"],
    ["QWERTYUIOP", "ASDFGHJKL", "ZXCVBNM"],
    ["1234567890", "-/:;()$&@", ".,?!'\"_"],
    ["[]{}#%^*+=", "\\|~<>`=+-", ".,?!'\"_"],
];

const KEY_H: i32 = 80;
const GAP: i32 = 8;
const KEYS: Rect = Rect::new(MARGIN, TABS_Y - 24 - 4 * (KEY_H + GAP) + GAP, CONTENT_W, 4 * (KEY_H + GAP) - GAP);
const TITLE_RECT: Rect = Rect::new(MARGIN, CONTENT_Y, CONTENT_W, 40);
const HINT: Rect = Rect::new(MARGIN, CONTENT_Y + 40, CONTENT_W, 32);
const FIELD: Rect = Rect::new(MARGIN, CONTENT_Y + 88, CONTENT_W, 72);
const MESSAGE: Rect = Rect::new(MARGIN, CONTENT_Y + 176, CONTENT_W, 40);

#[derive(Clone, Copy, PartialEq)]
enum Key {
    Char(char),
    Shift,
    Symbols,
    Back,
    Space,
    Cancel,
    Connect,
}

pub struct Keyboard {
    ssid: Vec<u8>,
    name: String,
    text: String,
    layer: usize,
    message: String,
    busy: bool,
}

impl Keyboard {
    pub fn new(ssid: Vec<u8>, name: String) -> Keyboard {
        Keyboard { ssid, name, text: String::new(), layer: 0, message: String::new(), busy: false }
    }

    /// Every key with its place: rows are 10 units wide.
    fn keys(&self) -> Vec<(Rect, Key)> {
        let unit = (KEYS.w + GAP) as f32 / 10.0;
        let place = |row: i32, x: f32, w: f32| {
            let x0 = KEYS.x + (x * unit).round() as i32;
            let x1 = KEYS.x + ((x + w) * unit).round() as i32 - GAP;
            Rect::new(x0, KEYS.y + row * (KEY_H + GAP), x1 - x0, KEY_H)
        };
        let rows = LAYERS[self.layer];
        let mut keys = Vec::new();
        for (row, start) in [(0, 0.0), (1, 0.5), (2, 1.5)] {
            for (i, ch) in rows[row].chars().enumerate() {
                keys.push((place(row as i32, start + i as f32, 1.0), Key::Char(ch)));
            }
        }
        keys.push((place(2, 0.0, 1.5), Key::Shift));
        keys.push((place(2, 8.5, 1.5), Key::Back));
        keys.push((place(3, 0.0, 2.0), Key::Symbols));
        keys.push((place(3, 2.0, 4.0), Key::Space));
        keys.push((place(3, 6.0, 2.0), Key::Cancel));
        keys.push((place(3, 8.0, 2.0), Key::Connect));
        keys
    }
}

impl App {
    fn draw_field(&mut self) {
        let Some(k) = &self.keyboard else { return };
        let text = k.text.clone();
        self.c.fill(FIELD, WHITE);
        self.c.border(FIELD, RULE, BLACK);
        let inner = Rect::new(FIELD.x + 16, FIELD.y, FIELD.w - 32, FIELD.h);
        let w = self.f.draw_in(&mut self.c, inner, Align::Left, Weight::Medium, TITLE, &text, BLACK);
        // Cursor, clamped inside the input box
        let cx = (inner.x + w + 2).min(inner.x + inner.w - 3);
        self.c.fill(Rect::new(cx, FIELD.y + 18, 3, FIELD.h - 36), BLACK);
    }

    fn draw_message(&mut self) {
        let Some(k) = &self.keyboard else { return };
        let message = k.message.clone();
        self.c.fill(MESSAGE, WHITE);
        self.f.draw_in(&mut self.c, MESSAGE, Align::Left, Weight::Medium, BODY, &message, BLACK);
    }

    fn draw_keys(&mut self) {
        let Some(k) = &self.keyboard else { return };
        let (keys, layer) = (k.keys(), k.layer);
        self.c.fill(KEYS, WHITE);
        for (r, key) in keys {
            let (label, on) = match key {
                Key::Char(ch) => (ch.to_string(), false),
                Key::Shift if layer >= 2 => (if layer == 2 { "#+=" } else { "123" }.to_string(), false),
                Key::Shift => ("Shift".to_string(), layer == 1),
                Key::Symbols => (if layer >= 2 { "abc" } else { "123" }.to_string(), false),
                Key::Back => ("Delete".to_string(), false),
                Key::Space => ("Space".to_string(), false),
                Key::Cancel => ("Cancel".to_string(), false),
                Key::Connect => ("Connect".to_string(), true),
            };
            button(&mut self.c, &mut self.f, r, &label, on);
        }
    }

    pub fn draw_keyboard(&mut self) {
        let Some(k) = &self.keyboard else { return };
        let title = format!("Connect to {}", k.name);
        self.f.draw_in(&mut self.c, TITLE_RECT, Align::Left, Weight::SemiBold, TITLE, &title, BLACK);
        self.f.draw_in(&mut self.c, HINT, Align::Left, Weight::Medium, CAPTION, "Password, 8 to 63 characters", MUTED);
        self.draw_field();
        self.draw_message();
        self.draw_keys();
    }

    pub fn keyboard_message(&mut self, m: &str) {
        if let Some(k) = &mut self.keyboard {
            k.message = m.to_string();
            self.draw_message();
            self.text(MESSAGE);
        }
    }

    pub fn keyboard_failed(&mut self, e: &str) {
        if let Some(k) = &mut self.keyboard {
            k.busy = false;
        }
        self.keyboard_message(&format!("Failed: {e}"));
    }

    pub fn keyboard_touch(&mut self, phase: Phase, p: (i32, i32)) {
        let Some(k) = &mut self.keyboard else { return };
        if phase != Phase::Down || k.busy {
            return;
        }
        let Some((_, key)) = k.keys().into_iter().find(|(r, _)| contains(*r, p)) else { return };
        match key {
            Key::Char(ch) => {
                if k.text.len() < 63 {
                    k.text.push(ch);
                }
                // Capitals are for one letter
                if k.layer == 1 {
                    k.layer = 0;
                    self.draw_keys();
                    self.quick(KEYS);
                }
            }
            Key::Space => {
                if k.text.len() < 63 {
                    k.text.push(' ');
                }
            }
            Key::Back => {
                k.text.pop();
            }
            Key::Shift | Key::Symbols => {
                k.layer = match (key, k.layer) {
                    (Key::Shift, 0) => 1,
                    (Key::Shift, 1) => 0,
                    (Key::Shift, 2) => 3,
                    (Key::Shift, _) => 2,
                    (_, 0 | 1) => 2,
                    _ => 0,
                };
                self.draw_keys();
                self.quick(KEYS);
                return;
            }
            Key::Cancel => {
                self.keyboard = None;
                self.draw_screen();
                return;
            }
            Key::Connect => {
                if k.text.len() < 8 {
                    self.keyboard_message("The password needs at least 8 characters");
                    return;
                }
                let (ssid, name, psk) = (k.ssid.clone(), k.name.clone(), k.text.clone());
                if self.system_wifi_busy() {
                    self.keyboard_message("Wi-Fi is busy, try again in a moment");
                    return;
                }
                if let Some(k) = &mut self.keyboard {
                    k.busy = true;
                }
                self.keyboard_message("Connecting");
                self.connect(ssid, &name, Some(psk));
                return;
            }
        }
        self.draw_field();
        self.quick(FIELD);
    }
}
