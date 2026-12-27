// SPDX-License-Identifier: GPL-2.0-only
//! Board glue around the frames: GPIO lines, the TPS65185 panel PMIC, the
//! TC358762 bridge sleep register and the MDP line counter.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::mem::size_of;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::fs::OpenOptionsExt;
use std::thread::sleep;
use std::time::Duration;

/// Bridge MD mode pin: DBI while frames are sent (held for a whole update).
const GPIO_OUTPUT_EN: u32 = 43;
/// DSI "reset" line wired to the TE input GPIO 59: a software TE per frame.
const GPIO_FRAME: u32 = 53;

#[repr(C)]
struct LineAttribute {
    id: u32,
    padding: u32,
    value: u64,
}

#[repr(C)]
struct LineConfigAttribute {
    attr: LineAttribute,
    mask: u64,
}

#[repr(C)]
struct LineConfig {
    flags: u64,
    num_attrs: u32,
    padding: [u32; 5],
    attrs: [LineConfigAttribute; 10],
}

#[repr(C)]
struct LineRequest {
    offsets: [u32; 64],
    consumer: [u8; 32],
    config: LineConfig,
    num_lines: u32,
    event_buffer_size: u32,
    padding: [u32; 5],
    fd: i32,
}

#[repr(C)]
struct LineValues {
    bits: u64,
    mask: u64,
}

const fn iowr<T>(nr: u64) -> u64 {
    3 << 30 | (size_of::<T>() as u64) << 16 | 0xb4 << 8 | nr
}

const GPIO_V2_GET_LINE: u64 = iowr::<LineRequest>(0x07);
const GPIO_V2_LINE_SET_VALUES: u64 = iowr::<LineValues>(0x0f);
const GPIO_V2_LINE_FLAG_OUTPUT: u64 = 1 << 3;

/// GPIO 43 and 53 as outputs.
pub(crate) struct FrameGpio {
    fd: OwnedFd,
}

impl FrameGpio {
    pub fn open() -> io::Result<FrameGpio> {
        let chip = File::open("/dev/gpiochip0")?;
        // SAFETY: all-zero is a valid value of this plain uapi struct
        let mut req: LineRequest = unsafe { std::mem::zeroed() };
        req.offsets[0] = GPIO_OUTPUT_EN;
        req.offsets[1] = GPIO_FRAME;
        req.num_lines = 2;
        req.consumer[..3].copy_from_slice(b"epd");
        req.config.flags = GPIO_V2_LINE_FLAG_OUTPUT;
        // SAFETY: req matches the request number
        if unsafe { libc::ioctl(chip.as_raw_fd(), GPIO_V2_GET_LINE as _, &mut req) } != 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: the kernel returned a new line fd
        let g = FrameGpio { fd: unsafe { OwnedFd::from_raw_fd(req.fd) } };
        // Stock's qcom,mdss-dsi-reset-sequence on GPIO 53: 1, 0, 1 with 10 ms steps
        for v in [true, false, true] {
            g.set(false, v)?;
            sleep(Duration::from_millis(10));
        }
        Ok(g)
    }

    pub fn set(&self, output_en: bool, frame: bool) -> io::Result<()> {
        let mut v = LineValues { bits: output_en as u64 | (frame as u64) << 1, mask: 3 };
        // SAFETY: v matches the request number
        if unsafe { libc::ioctl(self.fd.as_raw_fd(), GPIO_V2_LINE_SET_VALUES as _, &mut v) } != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
}

impl Drop for FrameGpio {
    fn drop(&mut self) {
        let _ = self.set(false, false);
    }
}

/// Switch a TPS65185 output (v3p3, vposneg, vcom) through its regulator-output node.
fn pmic_set(out: &str, on: bool) -> io::Result<()> {
    let path = format!("/sys/devices/platform/epd-{out}-output/state");
    // The write succeeds even when the regulator fails, so read the state back
    let _ = fs::write(&path, if on { "1" } else { "0" });
    let state = fs::read_to_string(&path)?;
    if state.trim() != if on { "enabled" } else { "disabled" } {
        return Err(io::Error::other(format!("cannot switch {out} {}", if on { "on" } else { "off" })));
    }
    Ok(())
}

/// Stock's order: V3P3, 3 ms, ACTIVE and wait for power good, then VCOM.
pub(crate) fn pmic_on() -> io::Result<()> {
    let r = pmic_set("v3p3", true).and_then(|_| {
        sleep(Duration::from_millis(3));
        pmic_set("vposneg", true)?;
        pmic_set("vcom", true)
    });
    if r.is_err() {
        let _ = pmic_off();
    }
    r
}

pub(crate) fn pmic_off() -> io::Result<()> {
    let r_vcom = pmic_set("vcom", false);
    let r_vposneg = pmic_set("vposneg", false);
    // STANDBY starts the power-down sequence; with the chip's default
    // DWNSEQ1 the last rail goes down 81 ms later
    sleep(Duration::from_millis(100));
    let r_v3p3 = pmic_set("v3p3", false);
    r_vcom.and(r_vposneg).and(r_v3p3)
}

/// Panel temperature from the TPS65185 in C (a read takes about 200 ms).
pub fn panel_temperature() -> Option<i32> {
    for e in fs::read_dir("/sys/class/hwmon").ok()?.flatten() {
        if fs::read_to_string(e.path().join("name")).is_ok_and(|s| s.trim() == "tps65185") {
            let t: i32 = fs::read_to_string(e.path().join("temp1_input")).ok()?.trim().parse().ok()?;
            return Some(t / 1000);
        }
    }
    None
}

/// TC358762 SYSPMCTRL: sleep or wake. Only between frames: the bridge must
/// not see DSI packets during I2C access.
pub(crate) fn bridge_sleep(sleep: bool) -> io::Result<()> {
    const I2C_SLAVE_FORCE: u64 = 0x0706;
    // TC358762 on i2c-2 (blsp_i2c8) at 0x0b
    let mut f = OpenOptions::new().read(true).write(true).open("/dev/i2c-2")?;
    // SAFETY: plain integer argument
    if unsafe { libc::ioctl(f.as_raw_fd(), I2C_SLAVE_FORCE as _, 0x0b as libc::c_ulong) } != 0 {
        return Err(io::Error::last_os_error());
    }
    f.write_all(&[0x04, 0x7c, if sleep { 0x80 } else { 0 }, 0, 0, 0])
}

/// PINGPONG_0 line counter of the MDP, through /dev/mem. At a kickoff it
/// drops from the last line of the previous transfer to 0 and waits there
/// for TE.
pub(crate) struct LineCounter {
    regs: *const u32,
}

unsafe impl Send for LineCounter {}

impl LineCounter {
    pub fn open() -> io::Result<LineCounter> {
        let f = OpenOptions::new().read(true).custom_flags(libc::O_SYNC).open("/dev/mem")?;
        // SAFETY: maps one page of MMIO read-only
        let p = unsafe { libc::mmap(std::ptr::null_mut(), 4096, libc::PROT_READ, libc::MAP_SHARED, f.as_raw_fd(), 0xc971000) };
        if p == libc::MAP_FAILED {
            return Err(io::Error::last_os_error());
        }
        Ok(LineCounter { regs: p.cast() })
    }

    pub fn line(&self) -> u32 {
        // SAFETY: register 0x2c inside the mapped page
        unsafe { self.regs.add(0x2c / 4).read_volatile() }
    }
}

impl Drop for LineCounter {
    fn drop(&mut self) {
        // SAFETY: mapped in open
        unsafe { libc::munmap(self.regs as *mut _, 4096) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn struct_sizes() {
        assert_eq!(size_of::<LineConfig>(), 272);
        assert_eq!(size_of::<LineRequest>(), 592);
        assert_eq!(GPIO_V2_GET_LINE, 0xc250_b407);
    }
}
