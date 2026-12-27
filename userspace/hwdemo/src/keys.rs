// SPDX-License-Identifier: GPL-2.0-only
//! Input devices by name, and the power key and cover (hall sensor) events.

use std::fs::{self, File};
use std::io::{self, Read};
use std::path::PathBuf;
use std::sync::mpsc::Sender;
use std::thread;

use crate::Event;

const EV_KEY: u16 = 1;
const EV_SW: u16 = 5;
const KEY_POWER: u16 = 116;
const SW_LID: u16 = 0;

/// The event device whose name contains `name`.
pub fn find_device(name: &str) -> io::Result<PathBuf> {
    for e in fs::read_dir("/sys/class/input")?.flatten() {
        let dev = e.file_name();
        if !dev.to_string_lossy().starts_with("event") {
            continue;
        }
        if fs::read_to_string(e.path().join("device/name")).is_ok_and(|n| n.contains(name)) {
            return Ok(PathBuf::from("/dev/input").join(dev));
        }
    }
    Err(io::Error::new(io::ErrorKind::NotFound, format!("no {name} input device")))
}

/// Each struct input_event on 64-bit: timeval, u16 type, u16 code, s32 value.
fn events(mut f: File, mut each: impl FnMut(u16, u16, i32) -> bool + Send + 'static) {
    thread::spawn(move || {
        let mut buf = [0u8; 24 * 16];
        loop {
            let n = match f.read(&mut buf) {
                Ok(0) => return,
                Ok(n) => n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => {
                    eprintln!("hwdemo: key read: {e}");
                    return;
                }
            };
            for ev in buf[..n].chunks_exact(24) {
                let typ = u16::from_ne_bytes([ev[16], ev[17]]);
                let code = u16::from_ne_bytes([ev[18], ev[19]]);
                let value = i32::from_ne_bytes([ev[20], ev[21], ev[22], ev[23]]);
                if !each(typ, code, value) {
                    return;
                }
            }
        }
    });
}

/// Send `Event::Power` on each power key press and `Event::Lid` when the
/// cover closes (true) or opens (false).
pub fn spawn(tx: Sender<Event>) -> io::Result<()> {
    let power = File::open(find_device("pwrkey")?)?;
    let t = tx.clone();
    events(power, move |typ, code, value| typ != EV_KEY || code != KEY_POWER || value != 1 || t.send(Event::Power).is_ok());
    match find_device("hall").and_then(File::open) {
        Ok(lid) => events(lid, move |typ, code, value| typ != EV_SW || code != SW_LID || tx.send(Event::Lid(value != 0)).is_ok()),
        Err(e) => eprintln!("hwdemo: no cover sensor: {e}"),
    }
    Ok(())
}
