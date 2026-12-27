// SPDX-License-Identifier: GPL-2.0-only
//! FT5436 multi-touch input from evdev (protocol B slots), in portrait pixels.

use std::fs::File;
use std::io::{self, Read};
use std::sync::mpsc::Sender;
use std::thread;

use epd::{HEIGHT, WIDTH};

use crate::Event;

const EV_SYN: u16 = 0;
const EV_ABS: u16 = 3;
const SYN_REPORT: u16 = 0;
const SYN_DROPPED: u16 = 3;
const ABS_MT_SLOT: u16 = 47;
const ABS_MT_POSITION_X: u16 = 53;
const ABS_MT_POSITION_Y: u16 = 54;
const ABS_MT_TRACKING_ID: u16 = 57;
const SLOTS: usize = 10;

/// The touch firmware reports portrait coordinates scaled to the panel's
/// landscape size: X 0..1447 left to right, Y 0..1071 top to bottom.
const RAW_X: i64 = 1448;
const RAW_Y: i64 = 1072;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Down,
    Move,
    Up,
}

#[derive(Clone, Copy, Default)]
struct Slot {
    tracking: Option<i32>,
    was_tracking: Option<i32>,
    moved: bool,
    pos: (i32, i32),
}

/// Read touches in a thread and send each finger's Down, Move and Up.
pub fn spawn(tx: Sender<Event>) -> io::Result<()> {
    let mut f = File::open(crate::keys::find_device("ft5x06")?)?;
    thread::spawn(move || {
        // struct input_event on 64-bit: timeval, u16 type, u16 code, s32 value
        let mut buf = [0u8; 24 * 64];
        let mut slots = [Slot::default(); SLOTS];
        let mut cur: Option<usize> = Some(0);
        let mut dropped = false;
        loop {
            let n = match f.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => {
                    eprintln!("hwdemo: touch read: {e}");
                    break;
                }
            };
            for ev in buf[..n].chunks_exact(24) {
                let typ = u16::from_ne_bytes([ev[16], ev[17]]);
                let code = u16::from_ne_bytes([ev[18], ev[19]]);
                let value = i32::from_ne_bytes([ev[20], ev[21], ev[22], ev[23]]);
                if typ == EV_SYN && code == SYN_DROPPED {
                    dropped = true;
                    continue;
                }
                if dropped {
                    if typ == EV_SYN && code == SYN_REPORT {
                        dropped = false;
                        // Release any held fingers so gestures do not stick after overflow
                        for (id, s) in slots.iter_mut().enumerate() {
                            if s.was_tracking.is_some() {
                                let _ = tx.send(Event::Touch(id, Phase::Up, s.pos));
                            }
                            *s = Slot::default();
                        }
                    }
                    continue;
                }
                match (typ, code) {
                    (EV_ABS, ABS_MT_SLOT) => {
                        cur = usize::try_from(value).ok().filter(|&i| i < SLOTS);
                    }
                    (EV_ABS, ABS_MT_TRACKING_ID) => {
                        if let Some(c) = cur {
                            slots[c].tracking = (value >= 0).then_some(value);
                        }
                    }
                    (EV_ABS, ABS_MT_POSITION_X) => {
                        if let Some(c) = cur {
                            let x = ((value as i64).clamp(0, RAW_X - 1) * WIDTH as i64 / RAW_X) as i32;
                            slots[c].pos.0 = x;
                            slots[c].moved = true;
                        }
                    }
                    (EV_ABS, ABS_MT_POSITION_Y) => {
                        if let Some(c) = cur {
                            let y = ((value as i64).clamp(0, RAW_Y - 1) * HEIGHT as i64 / RAW_Y) as i32;
                            slots[c].pos.1 = y;
                            slots[c].moved = true;
                        }
                    }
                    (EV_SYN, SYN_REPORT) => {
                        for (id, s) in slots.iter_mut().enumerate() {
                            match (s.was_tracking, s.tracking) {
                                (None, Some(_)) => {
                                    if tx.send(Event::Touch(id, Phase::Down, s.pos)).is_err() {
                                        return;
                                    }
                                }
                                (Some(a), Some(b)) if a != b => {
                                    if tx.send(Event::Touch(id, Phase::Up, s.pos)).is_err()
                                        || tx.send(Event::Touch(id, Phase::Down, s.pos)).is_err()
                                    {
                                        return;
                                    }
                                }
                                (Some(_), Some(_)) if s.moved => {
                                    if tx.send(Event::Touch(id, Phase::Move, s.pos)).is_err() {
                                        return;
                                    }
                                }
                                (Some(_), None) => {
                                    if tx.send(Event::Touch(id, Phase::Up, s.pos)).is_err() {
                                        return;
                                    }
                                }
                                _ => {}
                            }
                            s.was_tracking = s.tracking;
                            s.moved = false;
                        }
                    }
                    _ => {}
                }
            }
        }
    });
    Ok(())
}
