// SPDX-License-Identifier: GPL-2.0-only
//! E-ink display library for the Crema S (Onyx Poke3) on mainline Linux.
//!
//! The panel has no controller: every EPD frame is a raw DSI frame built on
//! the CPU from the `.wbf` waveforms and paced with a software TE, while the
//! TPS65185 powers the panel only while frames run. See
//! notes/epd-driver-design.md and notes/epdc-engine.md.
//!
//! ```no_run
//! use epd::{Display, Rect, Refresh, Waveform, HEIGHT, WIDTH};
//!
//! let display = Display::open("/lib/firmware/eink_waveform.wbf", 24)?;
//! let mut image = vec![0xffu8; WIDTH * HEIGHT];
//! display.update(&image, Rect::full(), Waveform::Init, Refresh::Full);
//! image[..WIDTH * 100].fill(0);
//! display.update(&image, Rect::new(0, 0, WIDTH as i32, 100), Waveform::Du, Refresh::Partial);
//! display.wait_idle();
//! # Ok::<(), std::io::Error>(())
//! ```

mod display;
mod drm;
mod engine;
mod hw;
mod panel;
pub mod wbf;

pub use display::{Display, Rect, Refresh};
pub use hw::panel_temperature;
pub use panel::{HEIGHT, WIDTH};
pub use wbf::Waveform;
