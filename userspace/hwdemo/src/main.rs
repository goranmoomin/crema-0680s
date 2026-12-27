// SPDX-License-Identifier: GPL-2.0-only
//! Crema S hardware demo on the e-ink panel, with four pages: Sketch
//! (multi-touch drawing), Gallery (an on-device ray tracer and type
//! samples), Life (Conway's Game of Life with the fast A2 waveform) and
//! System (battery, frontlight sliders, Wi-Fi networks to connect to, an
//! internet check, and a Bluetooth scan).
//!
//! The power key or closing the cover puts the reader to sleep (s2idle),
//! the power key or opening the cover wakes it, and on battery it sleeps
//! after five minutes without input.
//!
//! usage: hwdemo [--wbf <file>] [--selftest]
//!
//! --selftest feeds synthetic touches through every page, for checking the
//! display without touching it. SIGUSR1 writes the screen as the panel shows
//! it (16 levels) to /tmp/hwdemo.pgm, SIGUSR2 puts the reader to sleep (arm
//! an RTC alarm first to wake it without the power key).
//!
//! Refresh rules: DU and A2 only drive pixels to black or white, so they
//! are only used where every changed pixel is black or white (strokes,
//! cells, sliders, thresholded feedback). Antialiased text uses GL16,
//! images GC16.

mod font;
mod gallery;
mod keyboard;
mod keys;
mod life;
mod raytrace;
mod sketch;
mod sys;
mod system;
mod touch;
mod ui;

use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::thread::{self, sleep};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use epd::{Display, Rect, Refresh, Waveform, HEIGHT, WIDTH};
use font::{Align, Fonts, Weight};
use touch::Phase;
use ui::{Canvas, BLACK, BODY, MARGIN, MUTED, RULE, WHITE};

const DEFAULT_WBF: &str = "/lib/firmware/eink_waveform.wbf";

pub enum Event {
    /// A finger (slot), its phase and position.
    Touch(usize, Phase, (i32, i32)),
    Battery(sys::Battery),
    /// Wi-Fi status and the Bluetooth state line.
    Radios(sys::WifiStatus, String),
    Wifi(system::WifiEvent),
    Bt(system::BtEvent),
    /// A gallery image and how long it took.
    Rendered(Vec<u8>, Duration),
    /// The power key was pressed.
    Power,
    /// The cover closed (true) or opened.
    Lid(bool),
}

/// Sleep after this long without input, on battery.
const IDLE_SLEEP: Duration = Duration::from_secs(300);

// Layout, portrait 1072x1448: top bar, content, tab bar
const W: i32 = WIDTH as i32;
const H: i32 = HEIGHT as i32;
const TOP: i32 = 72;
const TABS_Y: i32 = H - 88;
/// First content row of pages that do not start with a list header.
const CONTENT_Y: i32 = TOP + 16;
const CONTENT_W: i32 = W - 2 * MARGIN;
const CLOCK: Rect = Rect::new(W - MARGIN - 96, 0, 96, TOP - RULE);
const BATTERY: Rect = Rect::new(W - MARGIN - 96 - 24 - 150, 0, 150, TOP - RULE);

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Sketch,
    Gallery,
    Life,
    System,
}

const TABS: [(Tab, &str); 4] = [(Tab::Sketch, "Sketch"), (Tab::Gallery, "Gallery"), (Tab::Life, "Life"), (Tab::System, "System")];

fn tab_rect(i: usize) -> Rect {
    let w = W / 4;
    Rect::new(i as i32 * w, TABS_Y, w, H - TABS_Y)
}

/// A square button: outlined, or filled when `on`.
fn button(c: &mut Canvas, f: &mut Fonts, r: Rect, label: &str, on: bool) {
    c.fill(r, if on { BLACK } else { WHITE });
    c.border(r, RULE, BLACK);
    f.draw_in(c, r, Align::Center, Weight::SemiBold, BODY, label, if on { WHITE } else { BLACK });
}

/// Segment `i` of `n` equal segments of `r`.
fn segment(r: Rect, n: usize, i: usize) -> Rect {
    let (n, i) = (n as i32, i as i32);
    let x0 = r.x + r.w * i / n;
    Rect::new(x0, r.y, r.x + r.w * (i + 1) / n - x0, r.h)
}

/// Equal segments in one outlined box, `selected` filled.
fn segmented(c: &mut Canvas, f: &mut Fonts, r: Rect, labels: &[&str], selected: usize) {
    c.fill(r, WHITE);
    for (i, label) in labels.iter().enumerate() {
        let seg = segment(r, labels.len(), i);
        let on = i == selected;
        if on {
            c.fill(seg, BLACK);
        }
        if i > 0 {
            c.fill(Rect::new(seg.x - RULE / 2, r.y, RULE, r.h), BLACK);
        }
        f.draw_in(c, seg, Align::Center, Weight::SemiBold, BODY, label, if on { WHITE } else { BLACK });
    }
    c.border(r, RULE, BLACK);
}

struct App {
    display: Display,
    c: Canvas,
    f: Fonts,
    tx: Sender<Event>,
    tab: Tab,
    clock: String,
    /// Local time offset from UTC in seconds.
    utc_offset: i64,
    battery: Option<sys::Battery>,
    /// Antialiased areas to redraw in 16 levels after their fast feedback.
    refine: Vec<(Instant, Rect)>,
    sketch: sketch::Sketch,
    gallery: gallery::Gallery,
    life: life::Page,
    system: system::Page,
    /// Password entry over the System page.
    keyboard: Option<keyboard::Keyboard>,
    last_input: Instant,
    /// When the reader last woke; the key press that woke it arrives late.
    woke: Instant,
}

impl App {
    /// Changed pixels must be black or white.
    fn mono(&self, r: Rect) {
        self.display.update(&self.c.px, r, Waveform::Du, Refresh::Partial);
    }

    /// Fastest, black or white to black or white only.
    fn fast(&self, r: Rect) {
        self.display.update(&self.c.px, r, Waveform::A2, Refresh::Partial);
    }

    /// Antialiased text on white, without a flash.
    fn text(&self, r: Rect) {
        self.display.update(&self.c.px, r, Waveform::Gl16, Refresh::Partial);
    }

    /// Any gray levels; only changed pixels flash.
    fn gray(&self, r: Rect) {
        self.display.update(&self.c.px, r, Waveform::Gc16, Refresh::Partial);
    }

    /// Every pixel of `r` flashes, which also removes ghosting.
    fn flash(&self, r: Rect) {
        self.display.update(&self.c.px, r, Waveform::Gc16, Refresh::Full);
    }

    /// Instant feedback: `r` in black and white with DU now, its
    /// antialiased edges with GC16 shortly after. The second update must
    /// come after DU has claimed its pixels, or DU would get gray targets.
    fn quick(&mut self, r: Rect) {
        let aa = self.c.get(r);
        self.c.threshold(r);
        self.mono(r);
        self.c.put(r, &aa);
        self.refine.retain(|q| q.1 != r);
        self.refine.push((Instant::now() + Duration::from_millis(100), r));
    }

    fn draw_clock(&mut self) {
        self.c.fill(CLOCK, WHITE);
        let clock = self.clock.clone();
        self.f.draw_in(&mut self.c, CLOCK, Align::Right, Weight::SemiBold, BODY, &clock, BLACK);
    }

    fn draw_battery(&mut self) {
        let r = BATTERY;
        self.c.fill(r, WHITE);
        let Some(b) = &self.battery else { return };
        let percent = b.percent.min(100) as i32;
        // Icon at the right of the area, the percentage before it
        let icon = Rect::new(r.x + r.w - 44, r.y + r.h / 2 - 10, 40, 20);
        self.c.border(icon, RULE, BLACK);
        self.c.fill(Rect::new(icon.x + icon.w, icon.y + 6, 4, 8), BLACK);
        self.c.fill(Rect::new(icon.x + 4, icon.y + 4, (icon.w - 8) * percent / 100, icon.h - 8), BLACK);
        let text = Rect::new(r.x, r.y, icon.x - 12 - r.x, r.h);
        self.f.draw_in(&mut self.c, text, Align::Right, Weight::Medium, BODY, &format!("{percent}%"), BLACK);
    }

    fn draw_tabs(&mut self) {
        self.c.fill(Rect::new(0, TABS_Y, W, H - TABS_Y), WHITE);
        self.c.fill(Rect::new(0, TABS_Y, W, RULE), BLACK);
        for (i, (tab, label)) in TABS.iter().enumerate() {
            let r = tab_rect(i);
            if *tab == self.tab {
                // A bar on the rule above the active tab
                let w = self.f.width(Weight::SemiBold, BODY, label) + 40;
                self.c.fill(Rect::new(r.x + (r.w - w) / 2, TABS_Y, w, 6), BLACK);
                self.f.draw_in(&mut self.c, r, Align::Center, Weight::SemiBold, BODY, label, BLACK);
            } else {
                self.f.draw_in(&mut self.c, r, Align::Center, Weight::Medium, BODY, label, MUTED);
            }
        }
    }

    /// Redraw everything and flash the whole panel.
    fn draw_screen(&mut self) {
        self.c.fill(Rect::full(), WHITE);
        let title = Rect::new(MARGIN, 0, 300, TOP - RULE);
        self.f.draw_in(&mut self.c, title, Align::Left, Weight::SemiBold, BODY, "Crema S", BLACK);
        self.draw_clock();
        self.draw_battery();
        self.c.fill(Rect::new(0, TOP - RULE, W, RULE), BLACK);
        match self.tab {
            Tab::Sketch => self.draw_sketch(),
            Tab::Gallery => self.draw_gallery(),
            Tab::Life => self.draw_life(),
            Tab::System if self.keyboard.is_some() => self.draw_keyboard(),
            Tab::System => self.draw_system(),
        }
        self.draw_tabs();
        self.flash(Rect::full());
    }

    fn switch(&mut self, tab: Tab) {
        if tab == self.tab && self.keyboard.is_none() {
            return;
        }
        if self.tab == Tab::Sketch {
            self.save_sketch();
        }
        self.keyboard = None;
        self.tab = tab;
        self.draw_screen();
        if tab == Tab::System {
            self.system_shown();
        }
    }

    /// Draw the sleep screen, power the panel down and suspend. Returns
    /// after waking, with the page redrawn.
    fn sleep(&mut self) {
        if self.system_busy() {
            eprintln!("hwdemo: deferring sleep while radio operation is in progress");
            return;
        }
        let wakeup_count = std::fs::read_to_string("/sys/power/wakeup_count").ok();
        if self.tab == Tab::Sketch {
            self.save_sketch();
        }
        self.system_cancel_drag();
        let lights = [sys::light(0), sys::light(1)];
        for bank in 0..2 {
            sys::set_light(bank, 0);
        }
        self.draw_sleep_screen();
        self.flash(Rect::full());
        // The image stays on the panel without power
        self.display.power_down();
        let aborted = wakeup_count.as_deref().is_some_and(|wc| std::fs::write("/sys/power/wakeup_count", wc.trim()).is_err());
        if aborted {
            eprintln!("hwdemo: wake event arrived during sleep prep, aborting suspend");
        } else {
            eprintln!("hwdemo: sleeping");
            let t = SystemTime::now();
            let r = std::fs::write("/sys/power/state", "mem");
            let slept = SystemTime::now().duration_since(t).unwrap_or_default();
            let irq = std::fs::read_to_string("/sys/power/pm_wakeup_irq").unwrap_or_default();
            match r {
                Ok(()) => eprintln!("hwdemo: woke after {} s, wakeup IRQ {}", slept.as_secs(), irq.trim()),
                Err(e) => eprintln!("hwdemo: suspend failed: {e}"),
            }
        }
        for (bank, v) in lights.into_iter().enumerate() {
            sys::set_light(bank, v);
        }
        self.woke = Instant::now();
        self.last_input = Instant::now();
        self.clock = clock(self.utc_offset);
        self.battery = Some(sys::battery());
        self.draw_screen();
    }

    fn draw_sleep_screen(&mut self) {
        self.c.fill(Rect::full(), WHITE);
        let mut y = 160;
        if let Some(img) = self.gallery.image() {
            let r = gallery::image_rect();
            self.c.put(Rect::new(r.x, y, r.w, r.h), img);
            y += r.h + 64;
        } else {
            y += 400;
        }
        let lines = [
            (72, Weight::SemiBold, ui::DISPLAY, "Crema S".to_string(), BLACK),
            (48, Weight::Medium, ui::TITLE, "Sleeping".to_string(), MUTED),
            (48, Weight::Medium, ui::CAPTION, "Press the power button or open the cover to wake".to_string(), MUTED),
        ];
        for (h, w, px, s, v) in lines {
            self.f.draw_in(&mut self.c, Rect::new(0, y, W, h), Align::Center, w, px, &s, v);
            y += h;
        }
        if let Some(b) = &self.battery {
            let s = format!("Battery {}%", b.percent);
            self.f.draw_in(&mut self.c, Rect::new(0, H - 120, W, 48), Align::Center, Weight::Medium, ui::CAPTION, &s, MUTED);
        }
    }

    fn handle(&mut self, ev: Event) {
        if matches!(ev, Event::Touch(..) | Event::Power) {
            self.last_input = Instant::now();
        }
        match ev {
            Event::Power | Event::Lid(true) if self.woke.elapsed() > Duration::from_millis(1500) => self.sleep(),
            Event::Power | Event::Lid(_) => {}
            Event::Touch(id, phase, p) => {
                if phase == Phase::Down && p.1 >= TABS_Y {
                    if let Some(i) = (0..4).find(|&i| ui::contains(tab_rect(i), p)) {
                        self.system_cancel_drag();
                        self.switch(TABS[i].0);
                    }
                    return;
                }
                match self.tab {
                    Tab::Sketch => self.sketch_touch(id, phase, p),
                    Tab::Gallery => self.gallery_touch(phase, p),
                    Tab::Life => self.life_touch(phase, p),
                    Tab::System if self.keyboard.is_some() => self.keyboard_touch(phase, p),
                    Tab::System => self.system_touch(id, phase, p),
                }
            }
            Event::Battery(b) => {
                let changed = self.battery.as_ref().is_none_or(|o| o.percent != b.percent);
                self.battery = Some(b);
                if changed {
                    self.draw_battery();
                    self.text(BATTERY);
                }
                if self.tab == Tab::System && self.keyboard.is_none() {
                    self.draw_battery_rows(true);
                }
            }
            Event::Radios(wifi, bt) => self.set_radios(wifi, bt),
            Event::Wifi(e) => self.wifi_event(e),
            Event::Bt(e) => self.bt_event(e),
            Event::Rendered(img, took) => self.rendered(img, took),
        }
    }

    /// Clock, delayed refinements and the Life generations.
    fn tick(&mut self) {
        let clock = clock(self.utc_offset);
        if clock != self.clock {
            self.clock = clock;
            self.draw_clock();
            self.text(CLOCK);
        }
        let now = Instant::now();
        let due: Vec<Rect> = self.refine.iter().filter(|r| r.0 <= now).map(|r| r.1).collect();
        self.refine.retain(|r| r.0 > now);
        for r in due {
            self.gray(r);
        }
        if self.tab == Tab::Life {
            self.life_tick();
        }
        if self.last_input.elapsed() > IDLE_SLEEP && sys::on_battery() && !self.system_busy() {
            eprintln!("hwdemo: idle, going to sleep");
            self.sleep();
        }
    }
}

/// HH:MM of the system clock, `utc_offset` seconds from UTC. The RTC is
/// not set on this device; the internet check sets the clock and offset.
fn clock(utc_offset: i64) -> String {
    let base = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64);
    format_hhmm(base, utc_offset)
}

fn format_hhmm(unix_secs: i64, utc_offset: i64) -> String {
    let day = unix_secs.saturating_add(utc_offset).rem_euclid(86_400);
    format!("{:02}:{:02}", day / 3600, (day % 3600) / 60)
}

/// Battery and radio state every 5 s.
fn poll_status(tx: Sender<Event>) {
    thread::spawn(move || loop {
        if tx.send(Event::Battery(sys::battery())).is_err() || tx.send(Event::Radios(sys::wifi_status(), sys::bt_state())).is_err() {
            return;
        }
        sleep(Duration::from_secs(5));
    });
}

/// A tour of every page with synthetic touches.
fn selftest(tx: Sender<Event>) {
    thread::spawn(move || {
        let tap = |p: (i32, i32)| {
            let _ = tx.send(Event::Touch(0, Phase::Down, p));
            let _ = tx.send(Event::Touch(0, Phase::Up, p));
        };
        let tab = |i: usize| (tab_rect(i).x + tab_rect(i).w / 2, TABS_Y + 44);
        sleep(Duration::from_secs(4));
        // Two fingers drawing waves at once, then a bold one
        for (tool, fingers) in [(0, 2), (2, 1)] {
            tap(sketch::tool_center(tool));
            sleep(Duration::from_millis(300));
            for i in 0..=80 {
                for f in 0..fingers {
                    let x = 120 + i * 10;
                    let y = 500 + f as i32 * 300 + tool as i32 * 150 + ((i as f32 / 6.0).sin() * 80.0) as i32;
                    let phase = if i == 0 { Phase::Down } else { Phase::Move };
                    let _ = tx.send(Event::Touch(f, phase, (x, y)));
                }
                sleep(Duration::from_millis(12));
            }
            for f in 0..fingers {
                let _ = tx.send(Event::Touch(f, Phase::Up, (0, 0)));
            }
        }
        eprintln!("hwdemo: selftest: sketched");
        for (i, secs) in [(1, 8), (2, 8), (3, 1)] {
            sleep(Duration::from_secs(6));
            tap(tab(i));
            eprintln!("hwdemo: selftest: {}", TABS[i].1);
            sleep(Duration::from_secs(secs));
        }
        tap(system::check_center());
        eprintln!("hwdemo: selftest: internet check");
    });
}

static STOP: AtomicBool = AtomicBool::new(false);
static DUMP: AtomicBool = AtomicBool::new(false);
static SLEEP: AtomicBool = AtomicBool::new(false);

extern "C" fn on_signal(sig: libc::c_int) {
    if sig == libc::SIGUSR1 {
        DUMP.store(true, Ordering::Relaxed);
    } else if sig == libc::SIGUSR2 {
        SLEEP.store(true, Ordering::Relaxed);
    } else {
        STOP.store(true, Ordering::Relaxed);
    }
}

/// The canvas in the panel's 16 levels as a PGM file.
fn dump(c: &Canvas) {
    let mut out = format!("P5 {W} {H} 255\n").into_bytes();
    out.extend(c.px.iter().map(|&v| (v >> 4) * 17));
    // Renamed into place, so readers never see half a file
    if let Err(e) = std::fs::write("/tmp/hwdemo.pgm.tmp", out).and_then(|_| std::fs::rename("/tmp/hwdemo.pgm.tmp", "/tmp/hwdemo.pgm")) {
        eprintln!("hwdemo: dump: {e}");
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().collect();
    let wbf = args.iter().position(|a| a == "--wbf").and_then(|i| args.get(i + 1)).map_or(DEFAULT_WBF, String::as_str);

    // SAFETY: the handler only stores to atomics
    unsafe {
        libc::signal(libc::SIGINT, on_signal as *const () as libc::sighandler_t);
        libc::signal(libc::SIGTERM, on_signal as *const () as libc::sighandler_t);
        libc::signal(libc::SIGUSR1, on_signal as *const () as libc::sighandler_t);
        libc::signal(libc::SIGUSR2, on_signal as *const () as libc::sighandler_t);
    }

    let panel_temp = epd::panel_temperature();
    let temp = panel_temp.filter(|t| (0..=50).contains(t)).unwrap_or(24);
    let display = match Display::open(wbf, temp) {
        Ok(d) => d,
        Err(e) => {
            eprintln!("hwdemo: cannot open the display: {e}");
            return ExitCode::FAILURE;
        }
    };

    let (tx, rx) = mpsc::channel();
    if let Err(e) = touch::spawn(tx.clone()) {
        eprintln!("hwdemo: touch: {e}");
    }
    if let Err(e) = keys::spawn(tx.clone()) {
        eprintln!("hwdemo: keys: {e}");
    }
    // The reader is usable without USB now: stop init from rebooting to
    // stock after five minutes without a USB host
    let _ = std::fs::write("/tmp/no-usb-reboot", "");
    let seed = SystemTime::now().duration_since(UNIX_EPOCH).map_or(1, |d| d.as_nanos() as u64);
    let mut app = App {
        display,
        c: Canvas::new(),
        f: Fonts::new(),
        tx: tx.clone(),
        tab: Tab::Sketch,
        clock: clock(0),
        utc_offset: 0,
        battery: Some(sys::battery()),
        refine: Vec::new(),
        sketch: sketch::Sketch::new(),
        gallery: gallery::Gallery::new(),
        life: life::Page::new(seed),
        system: system::Page::new(panel_temp, temp),
        keyboard: None,
        last_input: Instant::now(),
        woke: Instant::now(),
    };
    // Clear whatever the panel showed, then draw the first page
    app.display.update(&app.c.px, Rect::full(), Waveform::Init, Refresh::Full);
    app.draw_screen();
    poll_status(tx.clone());
    if args.iter().any(|a| a == "--selftest") {
        selftest(tx.clone());
    }

    while !STOP.load(Ordering::Relaxed) {
        match rx.recv_timeout(Duration::from_millis(20)) {
            Ok(ev) => app.handle(ev),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
        app.tick();
        if DUMP.swap(false, Ordering::Relaxed) {
            dump(&app.c);
        }
        if SLEEP.swap(false, Ordering::Relaxed) {
            app.sleep();
        }
    }
    eprintln!("hwdemo: finishing updates and powering the panel down");
    ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clock_handles_negative_offsets() {
        assert_eq!(format_hhmm(0, 0), "00:00");
        assert_eq!(format_hhmm(0, -18_000), "19:00");
        assert_eq!(format_hhmm(3600, -7200), "23:00");
        assert_eq!(format_hhmm(0, 32_400), "09:00");
    }
}
