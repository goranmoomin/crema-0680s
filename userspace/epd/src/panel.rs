// SPDX-License-Identifier: GPL-2.0-only
//! Raw frame layout of the ED060KD1 panel behind the TC358762 bridge.
//!
//! Each EPD frame is one 417x1083 RGB565 DSI command-mode frame. In every
//! 16-bit word the low byte carries the panel's control signals and the high
//! byte the source data: 4 pixels of 2-bit drive codes, the first pixel in
//! the top bits (notes/display-bringup.md).

// Panel timing from the stock device tree, see notes/epdc.md
const LSL: usize = 17; // source latch pulse clocks
const LBL: usize = 11; // line begin clocks
const LEL: usize = 27; // line end clocks
pub(crate) const LDL: usize = 362; // data clocks: 1448 pixels / 4
pub(crate) const ROWS: usize = 1072;
const FSL: usize = 2; // frame sync lines
const FBL: usize = 5; // frame begin lines
const FEL: usize = 4; // frame end lines
const SDSHR: u16 = 0;

/// Words per line and lines per frame of the DSI frame.
pub(crate) const LT: usize = LSL + LBL + LEL + LDL;
pub(crate) const LINES: usize = FSL + FBL + ROWS + FEL;
/// Panel columns (source pixels) per row.
pub(crate) const COLS: usize = LDL * 4;
/// Line and word of the first data clock of panel row 0.
pub(crate) const DATA_LINE: usize = FSL + FBL;
pub(crate) const DATA_COL: usize = LSL + LBL + (LBL - LBL / 2);

/// Portrait size in pixels, holding the reader with USB at the bottom.
pub const WIDTH: usize = ROWS;
pub const HEIGHT: usize = COLS;

/// Control signal template for a whole frame, all source data zero (no drive).
/// A transcription of stock's `ebc_set_timing_buf` for 8-bit panels, with the
/// bytes of each word swapped into the mainline layout.
pub(crate) fn template() -> Vec<u16> {
    let lt = LT;
    let q = lt >> 3;
    let rest = lt - q;
    let mut b = vec![0u16; LT * LINES];

    // Gate clock: low for the first eighth of each line, rows before FEL
    for row in 0..FBL + FSL + ROWS {
        for w in &mut b[row * lt + q..(row + 1) * lt] {
            *w = 0x200;
        }
    }

    // Gate start pulse, active low for FSL lines starting mid-line
    let off = (rest >> 1) + q;
    for w in &mut b[..off] {
        *w |= 0x400;
    }
    for w in &mut b[off..off + lt * FSL] {
        *w |= 0x400;
    }
    let n = rest + ((FEL - 1 + ROWS + FBL) - FSL) * lt - (rest >> 1) - 1;
    let s = lt * FSL * 2 + off;
    for w in &mut b[s..s + n] {
        *w |= 0x400;
    }

    // Bits 13 and 12: always high
    for w in b.iter_mut() {
        *w |= 0x3000;
    }

    // Source shift direction over the active lines
    for w in &mut b[lt * FSL..lt * FSL + lt * (FBL + ROWS)] {
        *w |= SDSHR << 15;
    }

    // Source latch pulse at the start of each data line
    let off = lt * (FSL + FBL) + (LBL - (LBL >> 1));
    for row in 0..ROWS {
        for w in &mut b[off + row * lt..off + row * lt + LSL] {
            *w |= 0x4000;
        }
    }

    // Source chip enable, active low during the LDL data clocks
    for w in &mut b[..LBL - (LBL >> 1)] {
        *w |= 0x800;
    }
    let s = LBL - (LBL >> 1);
    for w in &mut b[s..s + lt * (FSL + FBL)] {
        *w |= 0x800;
    }
    for row in 0..ROWS {
        let l = off + row * lt;
        for w in &mut b[l..l + LSL + LBL] {
            *w |= 0x800;
        }
        for w in &mut b[l + LSL + LBL + LDL..l + LSL + LBL + LDL + LEL] {
            *w |= 0x800;
        }
    }
    let n = lt + lt * (FEL - 1) + (LBL >> 1) - LBL - 1;
    let s = off + ROWS * lt;
    for w in &mut b[s..s + n] {
        *w |= 0x800;
    }

    for w in b.iter_mut() {
        *w = w.swap_bytes();
    }
    b
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layout() {
        assert_eq!(LT, 417);
        assert_eq!(LINES, 1083);
        assert_eq!(DATA_LINE * LT + DATA_COL, 2953);
    }

    /// Matches the template epdtest sends (work/mainline/template.bin is stock's layout).
    #[test]
    fn template_matches_stock() {
        let Ok(stock) = std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/../../work/mainline/template.bin"))
        else {
            return;
        };
        let t = template();
        assert_eq!(stock.len(), t.len() * 2);
        for (i, w) in t.iter().enumerate() {
            let s = u16::from_le_bytes([stock[2 * i], stock[2 * i + 1]]);
            assert_eq!(w.swap_bytes(), s, "word {i}");
        }
    }
}
