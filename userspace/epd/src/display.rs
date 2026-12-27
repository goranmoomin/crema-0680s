// SPDX-License-Identifier: GPL-2.0-only
//! The display: a frame thread that owns the scanout, the panel power and
//! the engine, and a handle for submitting updates to it.

use std::io;
use std::path::Path;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread::{self, sleep, JoinHandle};
use std::time::{Duration, Instant};

use crate::drm::{Buffer, Card};
use crate::engine::{Area, Engine, Frame, Request};
use crate::hw::{self, FrameGpio, LineCounter};
use crate::panel::{self, HEIGHT, LINES, LT, WIDTH};
use crate::wbf::{Waveform, WaveformFile};

/// A rectangle in portrait pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl Rect {
    pub const fn new(x: i32, y: i32, w: i32, h: i32) -> Rect {
        Rect { x, y, w, h }
    }

    pub const fn full() -> Rect {
        Rect::new(0, 0, WIDTH as i32, HEIGHT as i32)
    }

    /// Panel area of the part inside the screen. Portrait (x, y) is panel
    /// row WIDTH - 1 - x, column y.
    fn to_area(self) -> Option<Area> {
        if self.w <= 0 || self.h <= 0 {
            return None;
        }
        let x0 = self.x.clamp(0, WIDTH as i32) as usize;
        let x1 = self.x.saturating_add(self.w).clamp(0, WIDTH as i32) as usize;
        let y0 = self.y.clamp(0, HEIGHT as i32) as usize;
        let y1 = self.y.saturating_add(self.h).clamp(0, HEIGHT as i32) as usize;
        (x0 < x1 && y0 < y1).then_some(Area { r0: WIDTH - x1, r1: WIDTH - x0, c0: y0, c1: y1 })
    }
}

/// Which pixels of the rectangle an update drives.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refresh {
    /// Only pixels whose level changes; starts at once.
    Partial,
    /// Every pixel (cleans ghosting); waits until running updates finish.
    Full,
}

/// Keep the panel powered this long after the last frame (stock: 500 ms).
const POWER_OFF_DELAY: Duration = Duration::from_millis(500);

struct Inbox {
    requests: Vec<Request>,
    /// Requests are queued or the panel is still changing.
    busy: bool,
    /// Generation counters for `power_down` requests and acknowledgements.
    power_down_req: u64,
    power_down_ack: u64,
    stop: bool,
    /// Frame thread has exited (error, stop, or panic); callers must not block.
    exited: bool,
}

struct ExitGuard<'a>(&'a Shared);

impl Drop for ExitGuard<'_> {
    fn drop(&mut self) {
        let mut inbox = self.0.lock();
        inbox.busy = false;
        inbox.exited = true;
        inbox.power_down_ack = inbox.power_down_req;
        self.0.idle.notify_all();
    }
}

struct Shared {
    inbox: Mutex<Inbox>,
    wake: Condvar,
    idle: Condvar,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, Inbox> {
        self.inbox.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// The e-ink panel. Updates take an 8-bit gray portrait image of
/// `WIDTH` x `HEIGHT` pixels (0 black, 255 white).
pub struct Display {
    shared: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
}

impl Display {
    /// Take over the panel. `waveform` is the panel's `.wbf` file and
    /// `temperature` selects its waveforms (stock always uses 24 C).
    pub fn open(waveform: impl AsRef<Path>, temperature: i32) -> io::Result<Display> {
        let file = WaveformFile::load(waveform)?;
        let modes = [
            Waveform::Init,
            Waveform::Du,
            Waveform::Gc16,
            Waveform::Gl16,
            Waveform::Glr16,
            Waveform::Gld16,
            Waveform::A2,
            Waveform::Du4,
        ];
        let luts = modes.iter().map(|&m| file.lut(m, temperature)).collect::<io::Result<_>>()?;
        let rate = match file.frame_rate() {
            50..=100 => file.frame_rate(),
            _ => 85,
        };
        let scanout = Scanout::open(rate)?;
        let shared = Arc::new(Shared {
            inbox: Mutex::new(Inbox {
                requests: Vec::new(),
                busy: false,
                power_down_req: 0,
                power_down_ack: 0,
                stop: false,
                exited: false,
            }),
            wake: Condvar::new(),
            idle: Condvar::new(),
        });
        let s = shared.clone();
        let thread = thread::Builder::new().name("epd-frames".into()).spawn(move || {
            let _guard = ExitGuard(&s);
            if let Err(e) = frame_loop(&s, Engine::new(luts), scanout) {
                eprintln!("epd: frame thread stopped: {e}");
            }
        })?;
        Ok(Display { shared, thread: Some(thread) })
    }

    /// Show `rect` of `image` with `waveform`.
    pub fn update(&self, image: &[u8], rect: Rect, waveform: Waveform, refresh: Refresh) {
        assert_eq!(image.len(), WIDTH * HEIGHT);
        let Some(a) = rect.to_area() else { return };
        let mut levels = Vec::with_capacity(a.size());
        for r in a.r0..a.r1 {
            let x = WIDTH - 1 - r;
            levels.extend((a.c0..a.c1).map(|y| image[y * WIDTH + x] >> 4));
        }
        let req = Request { area: a, levels, waveform, full: refresh == Refresh::Full };
        let mut inbox = self.shared.lock();
        if inbox.exited {
            return;
        }
        inbox.requests.push(req);
        inbox.busy = true;
        self.shared.wake.notify_one();
    }

    /// Show every update so far, then power the panel down at once rather
    /// than after the usual delay. For system suspend: the panel keeps its
    /// image without power, and the next update powers it up again.
    pub fn power_down(&self) {
        let mut inbox = self.shared.lock();
        if inbox.exited {
            return;
        }
        inbox.power_down_req += 1;
        let gen = inbox.power_down_req;
        self.shared.wake.notify_one();
        while !inbox.exited && inbox.power_down_ack < gen {
            inbox = self.shared.idle.wait(inbox).unwrap_or_else(|e| e.into_inner());
        }
    }

    /// Wait until every update so far has been shown.
    pub fn wait_idle(&self) {
        let mut inbox = self.shared.lock();
        while !inbox.exited && inbox.busy {
            inbox = self.shared.idle.wait(inbox).unwrap_or_else(|e| e.into_inner());
        }
    }
}

impl Drop for Display {
    /// Finish the running waveforms, drop queued updates and power down.
    fn drop(&mut self) {
        self.shared.lock().stop = true;
        self.shared.wake.notify_one();
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// Move new requests into the engine and start what can start. Returns
/// whether the display is stopping.
fn intake(shared: &Shared, engine: &mut Engine) -> bool {
    let (requests, stop) = {
        let mut inbox = shared.lock();
        (std::mem::take(&mut inbox.requests), inbox.stop)
    };
    if stop {
        engine.drop_pending();
        return true;
    }
    for r in requests {
        engine.apply(r);
    }
    engine.start();
    false
}

fn frame_loop(shared: &Shared, mut engine: Engine, mut sc: Scanout) -> io::Result<()> {
    // Buffer 0 is on screen after the modeset
    let mut back = 1;
    let mut ready = None;
    let mut last = Instant::now();
    loop {
        let stop = intake(shared, &mut engine);
        if ready.is_none() && sc.render(&mut engine, back) {
            ready = Some(back);
        }
        let Some(b) = ready else {
            let mut inbox = shared.lock();
            if inbox.stop {
                break;
            }
            if !inbox.requests.is_empty() {
                continue;
            }
            if !engine.has_pending() {
                inbox.busy = false;
                shared.idle.notify_all();
            }
            if stop {
                break;
            }
            if inbox.power_down_ack < inbox.power_down_req && !engine.has_pending() {
                let gen = inbox.power_down_req;
                drop(inbox);
                sc.power_off();
                let mut inbox = shared.lock();
                if inbox.requests.is_empty() {
                    inbox.power_down_ack = gen;
                    shared.idle.notify_all();
                }
                continue;
            }
            let wait = if engine.has_pending() {
                Duration::from_millis(10)
            } else if sc.powered {
                POWER_OFF_DELAY.saturating_sub(last.elapsed())
            } else {
                Duration::from_secs(3600)
            };
            if sc.powered && wait.is_zero() {
                drop(inbox);
                sc.power_off();
                continue;
            }
            let _ = shared.wake.wait_timeout(inbox, wait).unwrap_or_else(|e| e.into_inner());
            continue;
        };
        sc.power_on()?;
        sc.flip(b)?;
        // Prepare the next frame while this one is sent
        back = 1 - b;
        intake(shared, &mut engine);
        ready = sc.render(&mut engine, back).then_some(back);
        sc.finish_frame()?;
        last = Instant::now();
    }
    sc.power_off();
    Ok(())
}

struct Scanout {
    card: Card,
    bufs: [Buffer; 2],
    /// Area of each buffer that may hold drive codes.
    dirty: [Option<Area>; 2],
    tmpl: Vec<u16>,
    gpio: FrameGpio,
    lines: Option<LineCounter>,
    powered: bool,
    period: Duration,
    next_te: Instant,
    stats: Stats,
}

#[derive(Default)]
struct Stats {
    frames: u32,
    first: Option<Instant>,
    last: Option<Instant>,
    render: Duration,
    render_max: Duration,
}

impl Scanout {
    fn open(rate: u32) -> io::Result<Scanout> {
        let card = Card::open("/dev/dri/card0")?;
        if card.mode_size() != (LT, LINES) {
            return Err(io::Error::other("card0 is not the EPD panel"));
        }
        let tmpl = panel::template();
        let mut bufs = [card.create_buffer()?, card.create_buffer()?];
        for b in bufs.iter_mut() {
            let (words, pitch) = b.words();
            for (line, src) in words.chunks_mut(pitch).zip(tmpl.chunks_exact(LT)) {
                line[..LT].copy_from_slice(src);
            }
        }
        let gpio = FrameGpio::open()?;
        // The first frame is idle and powers up the bridge
        card.set_crtc(bufs[0].fb)?;
        let lines = LineCounter::open()
            .inspect_err(|e| eprintln!("epd: no line counter ({e}), TE 1 ms after each flip"))
            .ok();
        Ok(Scanout {
            card,
            bufs,
            dirty: [None; 2],
            tmpl,
            gpio,
            lines,
            powered: false,
            period: Duration::from_secs(1) / rate,
            next_te: Instant::now(),
            stats: Stats::default(),
        })
    }

    fn render(&mut self, engine: &mut Engine, b: usize) -> bool {
        let t = Instant::now();
        let r = engine.render(&mut self.bufs[b], &self.tmpl, &mut self.dirty[b]);
        let t = t.elapsed();
        self.stats.render += t;
        self.stats.render_max = self.stats.render_max.max(t);
        r
    }

    fn power_on(&mut self) -> io::Result<()> {
        if self.powered {
            return Ok(());
        }
        let t = Instant::now();
        if let Err(e) = hw::bridge_sleep(true) {
            eprintln!("epd: bridge sleep: {e}");
        }
        // Mark powered before enabling rails so Drop always attempts shutdown on unwind
        self.powered = true;
        if let Err(e) = hw::pmic_on() {
            self.powered = false;
            return Err(e);
        }
        if let Err(e) = hw::bridge_sleep(false) {
            self.power_off();
            return Err(e);
        }
        sleep(Duration::from_millis(30));
        // Bridge in DBI mode for the whole update
        if let Err(e) = self.gpio.set(true, false) {
            self.power_off();
            return Err(e);
        }
        self.stats = Stats::default();
        eprintln!("epd: power on in {} ms", t.elapsed().as_millis());
        Ok(())
    }

    fn power_off(&mut self) {
        if !self.powered {
            return;
        }
        let _ = self.gpio.set(false, false);
        if let Err(e) = hw::pmic_off() {
            eprintln!("epd: pmic off failed: {e}");
        }
        let _ = hw::bridge_sleep(true);
        self.powered = false;
        let s = &self.stats;
        if let (Some(first), Some(last)) = (s.first, s.last) {
            eprintln!(
                "epd: power off after {} frames in {} ms, render mean {:.2} ms, max {:.2} ms",
                s.frames,
                (last - first).as_millis(),
                s.render.as_secs_f64() * 1000.0 / s.frames as f64,
                s.render_max.as_secs_f64() * 1000.0
            );
        }
    }

    /// Flip to buffer `b` and start its transfer with a TE edge, paced at
    /// the waveform's frame rate.
    fn flip(&mut self, b: usize) -> io::Result<()> {
        self.card.page_flip(self.bufs[b].fb)?;
        // The TE must come after the kickoff reached the MDP, or the MDP
        // waits about 33 ms for its own fallback
        let t0 = Instant::now();
        match &self.lines {
            Some(l) => {
                while l.line() == LINES as u32 && t0.elapsed() < Duration::from_millis(5) {
                    std::hint::spin_loop();
                }
            }
            None => sleep(Duration::from_millis(1)),
        }
        while Instant::now() < self.next_te {
            std::hint::spin_loop();
        }
        self.gpio.set(true, true)?;
        let now = Instant::now();
        self.next_te = if self.next_te + self.period > now {
            self.next_te + self.period
        } else {
            now + self.period
        };
        self.stats.frames += 1;
        self.stats.first.get_or_insert(now);
        self.stats.last = Some(now);
        Ok(())
    }

    /// Wait for the end of the transfer.
    fn finish_frame(&mut self) -> io::Result<()> {
        let r = self.card.wait_flip();
        let g = self.gpio.set(true, false);
        r.and(g)
    }
}

impl Drop for Scanout {
    /// The panel must never stay powered without frames.
    fn drop(&mut self) {
        self.power_off();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn portrait_to_panel() {
        // Portrait (x, y) is panel row 1071 - x, column y
        let a = Rect::new(0, 0, 1, 1).to_area().unwrap();
        assert_eq!(a, Area { r0: 1071, r1: 1072, c0: 0, c1: 1 });
        let a = Rect::new(10, 20, 30, 40).to_area().unwrap();
        assert_eq!(a, Area { r0: 1032, r1: 1062, c0: 20, c1: 60 });
        assert_eq!(Rect::new(-5, -5, 10, 10).to_area().unwrap(), Area { r0: 1067, r1: 1072, c0: 0, c1: 5 });
        assert_eq!(Rect::new(2000, 0, 10, 10).to_area(), None);
        assert_eq!(Rect::new(i32::MAX - 5, 0, 100, 10).to_area(), None);
        assert_eq!(Rect::new(0, 0, -10, 10).to_area(), None);
        assert_eq!(Rect::full().to_area().unwrap().size(), WIDTH * HEIGHT);
    }
}
