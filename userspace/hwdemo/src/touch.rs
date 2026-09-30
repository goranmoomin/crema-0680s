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
const ABS_MT_SLOT: u16 = 47;
const ABS_MT_POSITION_X: u16 = 53;
const ABS_MT_POSITION_Y: u16 = 54;
const ABS_MT_TRACKING_ID: u16 = 57;
const SLOTS: usize = 10;

/// The touch firmware reports portrait coordinates scaled to the panel's
/// landscape size: X 0..1447 left to right, Y 0..1071 top to bottom.
const RAW_X: i32 = 1448;
const RAW_Y: i32 = 1072;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Down,
    Move,
    Up,
}

#[derive(Clone, Copy, Default)]
struct Slot {
    down: bool,
    was_down: bool,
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
        let mut cur = 0;
        while let Ok(n) = f.read(&mut buf) {
            for ev in buf[..n].chunks_exact(24) {
                let typ = u16::from_ne_bytes([ev[16], ev[17]]);
                let code = u16::from_ne_bytes([ev[18], ev[19]]);
                let value = i32::from_ne_bytes([ev[20], ev[21], ev[22], ev[23]]);
                match (typ, code) {
                    (EV_ABS, ABS_MT_SLOT) => cur = (value as usize).min(SLOTS - 1),
                    (EV_ABS, ABS_MT_TRACKING_ID) => slots[cur].down = value >= 0,
                    (EV_ABS, ABS_MT_POSITION_X) => {
                        slots[cur].pos.0 = value * WIDTH as i32 / RAW_X;
                        slots[cur].moved = true;
                    }
                    (EV_ABS, ABS_MT_POSITION_Y) => {
                        slots[cur].pos.1 = value * HEIGHT as i32 / RAW_Y;
                        slots[cur].moved = true;
                    }
                    (EV_SYN, SYN_REPORT) => {
                        for (id, s) in slots.iter_mut().enumerate() {
                            let phase = match (s.was_down, s.down) {
                                (false, true) => Some(Phase::Down),
                                (true, true) if s.moved => Some(Phase::Move),
                                (true, false) => Some(Phase::Up),
                                _ => None,
                            };
                            s.was_down = s.down;
                            s.moved = false;
                            if let Some(phase) = phase {
                                if tx.send(Event::Touch(id, phase, s.pos)).is_err() {
                                    return;
                                }
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
    });
    Ok(())
}
