// SPDX-License-Identifier: GPL-2.0-only
//! System page: a list of sections built from fixed-height rows: display,
//! battery, frontlight sliders, Wi-Fi networks to connect to, and a
//! Bluetooth scan.

use std::thread;

use epd::Rect;

use crate::font::{Align, Weight};
use crate::touch::Phase;
use crate::ui::{contains, BLACK, BODY, CAPTION, HAIRLINE, MARGIN, MUTED, ROW, RULE, WHITE};
use crate::{button, keyboard, sys, App, Event, Tab, CONTENT_W, TOP, W};

const HEADER: i32 = 48;
const DISPLAY_Y: i32 = TOP;
const BATTERY_Y: i32 = DISPLAY_Y + HEADER + 2 * ROW;
const LIGHT_Y: i32 = BATTERY_Y + HEADER + 2 * ROW;
const WIFI_Y: i32 = LIGHT_Y + HEADER + 2 * ROW;
/// Wi-Fi rows: status, internet check, weather, then the networks.
const STATUS: usize = 0;
const INTERNET: usize = 1;
const WEATHER: usize = 2;
const NETWORKS: usize = 5;
const WIFI_ROWS: usize = 3 + NETWORKS;
const BT_Y: i32 = WIFI_Y + HEADER + WIFI_ROWS as i32 * ROW;
/// Strongest Bluetooth devices listed under the count.
const DEVICES: usize = 2;

// Frontlight sliders, between the label and the value
const TRACK_X: i32 = MARGIN + 112;
const TRACK_W: i32 = CONTENT_W - 112 - 96;

pub enum WifiEvent {
    Progress(String),
    Scanned(Result<Vec<sys::Network>, String>),
    Connected(Result<String, String>),
    Disconnected,
    CheckProgress(u64, String),
    Checked(u64, Result<sys::NetInfo, String>),
}

pub enum BtEvent {
    Progress(String),
    Scanned(Result<Vec<(i32, String)>, String>),
}

pub struct Page {
    panel_temp: Option<i32>,
    waveform_temp: i32,
    wifi: sys::WifiStatus,
    /// A scan or connection in progress (or its failure), shown instead of the status.
    wifi_note: Option<String>,
    wifi_busy: bool,
    networks: Result<Vec<sys::Network>, String>,
    scanned: bool,
    check_busy: bool,
    check_gen: u64,
    /// Progress of the internet check, shown instead of its result.
    check_note: Option<String>,
    check: Option<Result<sys::NetInfo, String>>,
    bt_state: String,
    bt_note: Option<String>,
    bt_busy: bool,
    devices: Option<Result<Vec<(i32, String)>, String>>,
    /// The slider being dragged: (finger id, bank).
    drag: Option<(usize, usize)>,
}

impl Page {
    pub fn new(panel_temp: Option<i32>, waveform_temp: i32) -> Page {
        Page {
            panel_temp,
            waveform_temp,
            wifi: sys::wifi_status(),
            wifi_note: None,
            wifi_busy: false,
            networks: Ok(Vec::new()),
            scanned: false,
            check_busy: false,
            check_gen: 0,
            check_note: None,
            check: None,
            bt_state: sys::bt_state(),
            bt_note: None,
            bt_busy: false,
            devices: None,
            drag: None,
        }
    }
}

/// Row `k` of the section starting at `y`.
fn row(y: i32, k: usize) -> Rect {
    Rect::new(MARGIN, y + HEADER + k as i32 * ROW, CONTENT_W, ROW)
}

/// All rows of the section starting at `y`.
fn rows(y: i32, n: usize) -> Rect {
    Rect::new(MARGIN, y + HEADER, CONTENT_W, n as i32 * ROW)
}

fn header_button(y: i32) -> Rect {
    Rect::new(W - MARGIN - 144, y + 4, 144, HEADER - 8)
}

fn network_row(k: usize) -> Rect {
    row(WIFI_Y, 3 + k)
}

fn disconnect_button() -> Rect {
    let r = row(WIFI_Y, STATUS);
    Rect::new(r.x + r.w - 176, r.y + 8, 176, ROW - 16)
}

pub fn check_center() -> (i32, i32) {
    let r = row(WIFI_Y, INTERNET);
    (r.x + r.w / 2, r.y + r.h / 2)
}

/// Track and knob of a slider: only black and white, so DU can move it.
fn slider_rect(bank: usize) -> Rect {
    let r = row(LIGHT_Y, bank);
    Rect::new(TRACK_X - 8, r.y + 4, TRACK_W + 16, ROW - 8)
}

fn value_rect(bank: usize) -> Rect {
    let r = row(LIGHT_Y, bank);
    Rect::new(W - MARGIN - 72, r.y, 72, ROW - RULE)
}

impl App {
    fn header(&mut self, y: i32, title: &str) {
        let r = Rect::new(MARGIN, y, CONTENT_W, HEADER);
        self.c.fill(r, WHITE);
        self.f.draw_in(&mut self.c, r, Align::Left, Weight::SemiBold, CAPTION, title, MUTED);
    }

    /// Clear a row, keeping its separator.
    fn clear_row(&mut self, r: Rect) {
        self.c.fill(r, WHITE);
        self.c.fill(Rect::new(r.x, r.y + r.h - RULE, r.w, RULE), HAIRLINE);
    }

    /// A label on the left and a value on the right.
    fn pair_row(&mut self, r: Rect, label: &str, value: &str) {
        self.clear_row(r);
        self.f.draw_in(&mut self.c, r, Align::Left, Weight::Medium, BODY, label, BLACK);
        self.f.draw_in(&mut self.c, r, Align::Right, Weight::Medium, BODY, value, MUTED);
    }

    /// Four bars for a signal strength in dBm, centered on `cy`.
    fn signal_bars(&mut self, x: i32, cy: i32, dbm: i32) {
        let n = match dbm {
            -55.. => 4,
            -65.. => 3,
            -75.. => 2,
            _ => 1,
        };
        for i in 0..4 {
            let h = 8 + i * 5;
            let r = Rect::new(x + i * 9, cy + 12 - h, 6, h);
            if i < n {
                self.c.fill(r, BLACK);
            } else {
                self.c.border(r, RULE, BLACK);
            }
        }
    }

    /// A padlock ending at `x`, centered on `cy`.
    fn lock(&mut self, x: i32, cy: i32) {
        self.c.border(Rect::new(x - 14, cy - 12, 10, 10), RULE, BLACK);
        self.c.fill(Rect::new(x - 18, cy - 4, 18, 14), BLACK);
    }

    fn draw_display_rows(&mut self) {
        let p = &self.system;
        let temp = match p.panel_temp {
            Some(t) => format!("{t} C, waveforms for {} C", p.waveform_temp),
            None => format!("unknown, waveforms for {} C", p.waveform_temp),
        };
        self.header(DISPLAY_Y, "DISPLAY");
        self.pair_row(row(DISPLAY_Y, 0), "Panel", "ED060KD1, 1448 x 1072, 300 dpi");
        self.pair_row(row(DISPLAY_Y, 1), "Temperature", &temp);
    }

    pub fn draw_battery_rows(&mut self, update: bool) {
        let Some(b) = &self.battery else { return };
        let percent = b.percent.min(100) as i32;
        let charge = format!("{percent}%, {}", b.status);
        let detail = format!("{:.2} V, {:.1} C", b.millivolts as f32 / 1000.0, b.celsius);
        self.header(BATTERY_Y, "BATTERY");
        let r = row(BATTERY_Y, 0);
        self.pair_row(r, "Charge", &charge);
        let w = self.f.width(Weight::Medium, BODY, &charge);
        let bar = Rect::new(r.x + r.w - w - 24 - 160, r.y + ROW / 2 - 10, 160, 20);
        self.c.border(bar, RULE, BLACK);
        self.c.fill(Rect::new(bar.x + 4, bar.y + 4, (bar.w - 8) * percent / 100, bar.h - 8), BLACK);
        self.pair_row(row(BATTERY_Y, 1), "Voltage", &detail);
        if update {
            self.text(rows(BATTERY_Y, 2));
        }
    }

    fn draw_slider(&mut self, bank: usize) {
        let r = slider_rect(bank);
        self.c.fill(r, WHITE);
        let cy = r.y + r.h / 2;
        let x = TRACK_X + TRACK_W * sys::light(bank) as i32 / 255;
        self.c.fill(Rect::new(TRACK_X, cy - 2, TRACK_W, 4), BLACK);
        self.c.fill(Rect::new(TRACK_X, cy - 5, x - TRACK_X, 10), BLACK);
        self.c.fill(Rect::new(x - 5, cy - 18, 10, 36), BLACK);
    }

    fn draw_slider_value(&mut self, bank: usize) {
        let r = value_rect(bank);
        self.c.fill(r, WHITE);
        self.f.draw_in(&mut self.c, r, Align::Right, Weight::Medium, BODY, &sys::light(bank).to_string(), MUTED);
    }

    fn draw_light_rows(&mut self) {
        self.header(LIGHT_Y, "FRONTLIGHT");
        for (bank, label) in ["Warm", "Cool"].iter().enumerate() {
            let r = row(LIGHT_Y, bank);
            self.clear_row(r);
            self.f.draw_in(&mut self.c, r, Align::Left, Weight::Medium, BODY, label, BLACK);
            self.draw_slider(bank);
            self.draw_slider_value(bank);
        }
    }

    fn draw_wifi_status(&mut self) -> Rect {
        let p = &self.system;
        let status = p.wifi_note.clone().unwrap_or_else(|| p.wifi.text.clone());
        let connected = p.wifi.ssid.is_some() && !p.wifi_busy;
        let r = row(WIFI_Y, STATUS);
        self.clear_row(r);
        self.f.draw_in(&mut self.c, r, Align::Left, Weight::Medium, BODY, "Status", BLACK);
        let value = if connected {
            button(&mut self.c, &mut self.f, disconnect_button(), "Disconnect", false);
            Rect::new(r.x, r.y, disconnect_button().x - 16 - r.x, r.h)
        } else {
            r
        };
        self.f.draw_in(&mut self.c, value, Align::Right, Weight::Medium, BODY, &status, MUTED);
        r
    }

    /// The internet check's two rows.
    fn draw_check(&mut self) {
        let p = &self.system;
        let (internet, weather) = match (&p.check_note, &p.check) {
            (Some(note), _) => (note.clone(), String::new()),
            (None, Some(Ok(info))) => (info.internet.clone(), info.weather.clone()),
            (None, Some(Err(e))) => (format!("Failed: {e}"), String::new()),
            (None, None) if p.wifi.ssid.is_some() => ("Tap to test".into(), String::new()),
            (None, None) => ("Connect to a network first".into(), String::new()),
        };
        self.pair_row(row(WIFI_Y, INTERNET), "Internet", &internet);
        self.pair_row(row(WIFI_Y, WEATHER), "Weather", &weather);
    }

    fn draw_network(&mut self, k: usize) {
        let r = network_row(k);
        self.clear_row(r);
        let cy = r.y + ROW / 2;
        let p = &self.system;
        let (name, dbm, secure, connected) = match &p.networks {
            Err(e) => {
                if k == 0 {
                    let e = format!("Scan failed: {e}");
                    self.f.draw_in(&mut self.c, r, Align::Left, Weight::Medium, BODY, &e, MUTED);
                }
                return;
            }
            Ok(list) => match list.get(k) {
                Some(n) => (n.name.clone(), n.dbm, n.secure, p.wifi.ssid.as_deref() == Some(n.name.as_str())),
                None => {
                    if k == 0 && list.is_empty() {
                        let hint = if p.scanned { "No networks found" } else { "Scanning starts when this page opens" };
                        self.f.draw_in(&mut self.c, r, Align::Left, Weight::Medium, BODY, hint, MUTED);
                    }
                    return;
                }
            },
        };
        self.signal_bars(r.x, cy, dbm);
        let name_r = Rect::new(r.x + 56, r.y, r.w - 56 - 176, r.h);
        let w = if connected { Weight::SemiBold } else { Weight::Medium };
        self.f.draw_in(&mut self.c, name_r, Align::Left, w, BODY, &name, BLACK);
        if connected {
            self.f.draw_in(&mut self.c, r, Align::Right, Weight::SemiBold, CAPTION, "Connected", BLACK);
        } else {
            let right = Rect::new(r.x, r.y, r.w - 32, r.h);
            self.f.draw_in(&mut self.c, right, Align::Right, Weight::Medium, CAPTION, &format!("{dbm} dBm"), MUTED);
            if secure {
                self.lock(r.x + r.w, cy);
            }
        }
    }

    fn draw_wifi(&mut self) {
        self.header(WIFI_Y, "WI-FI");
        let busy = self.system.wifi_busy;
        button(&mut self.c, &mut self.f, header_button(WIFI_Y), if busy { "Busy" } else { "Scan" }, busy);
        self.draw_wifi_status();
        self.draw_check();
        for k in 0..NETWORKS {
            self.draw_network(k);
        }
    }

    fn draw_bt(&mut self) {
        self.header(BT_Y, "BLUETOOTH");
        let busy = self.system.bt_busy;
        button(&mut self.c, &mut self.f, header_button(BT_Y), if busy { "Busy" } else { "Scan" }, busy);
        let p = &self.system;
        let status = p.bt_note.clone().unwrap_or_else(|| p.bt_state.clone());
        let nearby = match &p.devices {
            None => "Tap Scan".to_string(),
            Some(Ok(d)) => format!("{} devices", d.len()),
            Some(Err(e)) => format!("Failed: {e}"),
        };
        let devices = match &p.devices {
            Some(Ok(d)) => d.iter().take(DEVICES).cloned().collect(),
            _ => Vec::new(),
        };
        self.pair_row(row(BT_Y, 0), "Status", &status);
        self.pair_row(row(BT_Y, 1), "Nearby", &nearby);
        for k in 0..DEVICES {
            let r = row(BT_Y, 2 + k);
            self.clear_row(r);
            if let Some((dbm, name)) = devices.get(k) {
                self.signal_bars(r.x, r.y + ROW / 2, *dbm);
                self.f.draw_in(&mut self.c, Rect::new(r.x + 56, r.y, r.w - 56 - 144, r.h), Align::Left, Weight::Medium, BODY, name, BLACK);
                self.f.draw_in(&mut self.c, r, Align::Right, Weight::Medium, CAPTION, &format!("{dbm} dBm"), MUTED);
            }
        }
    }

    pub fn draw_system(&mut self) {
        self.draw_display_rows();
        self.draw_battery_rows(false);
        self.draw_light_rows();
        self.draw_wifi();
        self.draw_bt();
    }

    /// The page just appeared: find networks the first time.
    pub fn system_shown(&mut self) {
        if !self.system.scanned && !self.system.wifi_busy {
            self.start_wifi_scan();
        }
    }

    /// A scan, connection or check is running.
    pub fn system_busy(&self) -> bool {
        let p = &self.system;
        p.wifi_busy || p.bt_busy || p.check_busy
    }

    pub fn system_wifi_busy(&self) -> bool {
        self.system.wifi_busy
    }

    fn on_system(&self) -> bool {
        self.tab == Tab::System && self.keyboard.is_none()
    }

    /// Redraw the Wi-Fi section in place.
    fn update_wifi(&mut self) {
        if self.on_system() {
            self.draw_wifi();
            self.text(Rect::new(MARGIN, WIFI_Y, CONTENT_W, HEADER + WIFI_ROWS as i32 * ROW));
        }
    }

    fn update_bt(&mut self) {
        if self.on_system() {
            self.draw_bt();
            self.text(Rect::new(MARGIN, BT_Y, CONTENT_W, HEADER + (2 + DEVICES as i32) * ROW));
        }
    }

    pub fn set_radios(&mut self, wifi: sys::WifiStatus, bt: String) {
        let p = &mut self.system;
        if p.wifi != wifi {
            p.wifi = wifi;
            self.update_wifi();
        }
        let p = &mut self.system;
        if p.bt_state != bt {
            p.bt_state = bt;
            self.update_bt();
        }
    }

    fn start_wifi_scan(&mut self) {
        let p = &mut self.system;
        if p.wifi_busy {
            return;
        }
        p.wifi_busy = true;
        p.wifi_note = Some("Scanning".into());
        self.update_wifi();
        let tx = self.tx.clone();
        thread::spawn(move || {
            let mut progress = |m: &str| {
                let _ = tx.send(Event::Wifi(WifiEvent::Progress(m.to_string())));
            };
            let r = sys::wifi_scan(&mut progress);
            let _ = tx.send(Event::Wifi(WifiEvent::Scanned(r)));
        });
    }

    /// Connect in the background; `psk` is None for open networks.
    pub fn connect(&mut self, ssid: Vec<u8>, name: &str, psk: Option<String>) {
        let p = &mut self.system;
        if p.wifi_busy {
            return;
        }
        p.wifi_busy = true;
        p.wifi_note = Some(format!("Connecting to {name}"));
        self.update_wifi();
        let tx = self.tx.clone();
        thread::spawn(move || {
            let mut progress = |m: &str| {
                let _ = tx.send(Event::Wifi(WifiEvent::Progress(m.to_string())));
            };
            let r = sys::wifi_connect(&ssid, psk.as_deref(), &mut progress);
            let _ = tx.send(Event::Wifi(WifiEvent::Connected(r)));
        });
    }

    pub fn wifi_event(&mut self, e: WifiEvent) {
        match e {
            WifiEvent::Progress(m) => {
                if self.keyboard.is_some() {
                    self.keyboard_message(&m);
                } else {
                    self.system.wifi_note = Some(m);
                    if self.on_system() {
                        let r = self.draw_wifi_status();
                        self.text(r);
                    }
                }
                return;
            }
            WifiEvent::Scanned(r) => {
                let p = &mut self.system;
                p.wifi_busy = false;
                p.wifi_note = None;
                p.scanned = true;
                p.networks = r;
            }
            WifiEvent::Connected(r) => {
                self.system.wifi_busy = false;
                self.system.wifi = sys::wifi_status();
                match r {
                    Ok(_) => {
                        self.system.wifi_note = None;
                        self.system.check_gen += 1;
                        self.system.check_busy = false;
                        self.system.check_note = None;
                        self.system.check = None;
                        if self.keyboard.take().is_some() {
                            self.draw_screen();
                        } else {
                            self.update_wifi();
                        }
                        self.start_check();
                        return;
                    }
                    Err(e) if self.keyboard.is_some() => {
                        self.keyboard_failed(&e);
                        return;
                    }
                    Err(e) => self.system.wifi_note = Some(format!("Failed: {e}")),
                }
            }
            WifiEvent::Disconnected => {
                let p = &mut self.system;
                p.wifi_busy = false;
                p.wifi_note = None;
                p.wifi = sys::wifi_status();
                p.check_gen += 1;
                p.check_busy = false;
                p.check_note = None;
                p.check = None;
            }
            WifiEvent::CheckProgress(gen, m) => {
                if gen != self.system.check_gen {
                    return;
                }
                self.system.check_note = Some(m);
                if self.on_system() {
                    self.draw_check();
                    self.text(Rect::new(MARGIN, row(WIFI_Y, INTERNET).y, CONTENT_W, 2 * ROW));
                }
                return;
            }
            WifiEvent::Checked(gen, r) => {
                if gen != self.system.check_gen {
                    return;
                }
                let p = &mut self.system;
                p.check_busy = false;
                p.check_note = None;
                if let Ok(info) = &r {
                    self.utc_offset = info.utc_offset;
                    if info.clock_set {
                        self.clock = crate::clock(self.utc_offset);
                        self.draw_clock();
                        self.text(crate::CLOCK);
                    }
                }
                self.system.check = Some(r);
            }
        }
        self.update_wifi();
    }

    /// Show the public address, the weather there, and set the clock.
    fn start_check(&mut self) {
        let p = &mut self.system;
        if p.check_busy || p.wifi.ssid.is_none() {
            return;
        }
        p.check_gen += 1;
        let gen = p.check_gen;
        p.check_busy = true;
        p.check_note = Some("Starting".into());
        self.update_wifi();
        let tx = self.tx.clone();
        thread::spawn(move || {
            let mut progress = |m: &str| {
                let _ = tx.send(Event::Wifi(WifiEvent::CheckProgress(gen, m.to_string())));
            };
            let r = sys::internet_check(&mut progress);
            let _ = tx.send(Event::Wifi(WifiEvent::Checked(gen, r)));
        });
    }

    fn disconnect(&mut self) {
        let p = &mut self.system;
        if p.wifi_busy {
            return;
        }
        p.wifi_busy = true;
        p.wifi_note = Some("Disconnecting".into());
        self.update_wifi();
        let tx = self.tx.clone();
        thread::spawn(move || {
            sys::wifi_disconnect();
            let _ = tx.send(Event::Wifi(WifiEvent::Disconnected));
        });
    }

    fn start_bt_scan(&mut self) {
        let p = &mut self.system;
        if p.bt_busy {
            return;
        }
        p.bt_busy = true;
        p.bt_note = Some("Starting".into());
        self.update_bt();
        let tx = self.tx.clone();
        thread::spawn(move || {
            let mut progress = |m: &str| {
                let _ = tx.send(Event::Bt(BtEvent::Progress(m.to_string())));
            };
            let r = sys::bt_scan(&mut progress);
            let _ = tx.send(Event::Bt(BtEvent::Scanned(r)));
        });
    }

    pub fn bt_event(&mut self, e: BtEvent) {
        let p = &mut self.system;
        match e {
            BtEvent::Progress(m) => p.bt_note = Some(m),
            BtEvent::Scanned(r) => {
                p.bt_busy = false;
                p.bt_note = None;
                p.devices = Some(r);
            }
        }
        self.update_bt();
    }

    fn set_slider(&mut self, bank: usize, x: i32) {
        let v = ((x - TRACK_X) * 255 / TRACK_W).clamp(0, 255) as u32;
        sys::set_light(bank, v);
        self.draw_slider(bank);
        self.mono(slider_rect(bank));
    }

    pub fn system_cancel_drag(&mut self) {
        self.system.drag = None;
    }

    pub fn system_touch(&mut self, id: usize, phase: Phase, p: (i32, i32)) {
        match phase {
            Phase::Down => {
                if let Some(bank) = (0..2).find(|&b| contains(slider_rect(b), p)) {
                    self.system.drag = Some((id, bank));
                    self.set_slider(bank, p.0);
                } else if contains(header_button(WIFI_Y), p) {
                    self.start_wifi_scan();
                } else if contains(header_button(BT_Y), p) {
                    self.start_bt_scan();
                } else if self.system.wifi.ssid.is_some() && contains(disconnect_button(), p) {
                    self.disconnect();
                } else if contains(row(WIFI_Y, INTERNET), p) || contains(row(WIFI_Y, WEATHER), p) {
                    self.start_check();
                } else if let Some(k) = (0..NETWORKS).find(|&k| contains(network_row(k), p)) {
                    self.pick_network(k);
                }
            }
            Phase::Move => {
                if let Some((drag_id, bank)) = self.system.drag {
                    if drag_id == id {
                        self.set_slider(bank, p.0);
                    }
                }
            }
            Phase::Up => {
                if let Some((drag_id, bank)) = self.system.drag {
                    if drag_id == id {
                        self.system.drag = None;
                        self.draw_slider_value(bank);
                        self.text(value_rect(bank));
                    }
                }
            }
        }
    }

    fn pick_network(&mut self, k: usize) {
        let p = &self.system;
        let Some(n) = p.networks.as_ref().ok().and_then(|l| l.get(k)) else { return };
        if p.wifi_busy || p.wifi.ssid.as_deref() == Some(n.name.as_str()) {
            return;
        }
        let (ssid, name) = (n.ssid.clone(), n.name.clone());
        if n.secure {
            self.keyboard = Some(keyboard::Keyboard::new(ssid, name));
            self.draw_screen();
        } else {
            self.connect(ssid, &name, None);
        }
    }
}
