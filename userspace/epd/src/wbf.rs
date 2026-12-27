// SPDX-License-Identifier: GPL-2.0-only
//! E Ink PVI `.wbf` waveform files, parsed the way the stock Onyx driver
//! does (port of `tools/wbf_parse.py`).

use std::io;
use std::path::Path;

/// Waveform modes of a mode version 0x19 file, in file order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Waveform {
    /// Clears an unknown screen to white (long flash).
    Init = 0,
    /// Any level to black or white, fast.
    Du = 1,
    /// 16 levels with a flash.
    Gc16 = 2,
    /// 16 levels without a flash, for text on white.
    Gl16 = 3,
    Glr16 = 4,
    Gld16 = 5,
    /// Black or white to black or white only, fastest.
    A2 = 6,
    Du4 = 7,
}

/// One waveform at one temperature: per frame, a drive code (0 none,
/// 1 black, 2 white) for every transition, indexed by `new << 4 | old`
/// with 4-bit levels (0 black, 15 white).
pub type Lut = Vec<[u8; 256]>;

pub struct WaveformFile {
    data: Vec<u8>,
    /// Lower bounds of the temperature ranges in C.
    temps: Vec<u8>,
    /// Data offset per mode and temperature range.
    table: Vec<Vec<usize>>,
    gray: usize,
    eb: u8,
    sb: u8,
    frame_rate: u32,
}

/// Maximum decoded bytes per waveform (512 frames at 32x32 levels = 512 KiB).
const MAX_DECODED_BYTES: usize = 512 * 1024;
/// Maximum `.wbf` file size we accept (4 MiB).
const MAX_FILE_SIZE: usize = 4 * 1024 * 1024;

fn bad(msg: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, format!("wbf: {msg}"))
}

fn byte(d: &[u8], o: usize) -> io::Result<u8> {
    d.get(o).copied().ok_or_else(|| bad("truncated"))
}

fn u24(d: &[u8], o: usize) -> io::Result<usize> {
    Ok(byte(d, o)? as usize | (byte(d, o + 1)? as usize) << 8 | (byte(d, o + 2)? as usize) << 16)
}

fn u32_le(d: &[u8], o: usize) -> io::Result<u32> {
    Ok(u32::from_le_bytes([byte(d, o)?, byte(d, o + 1)?, byte(d, o + 2)?, byte(d, o + 3)?]))
}

fn sum8(s: &[u8]) -> u8 {
    s.iter().fold(0u8, |acc, &b| acc.wrapping_add(b))
}

fn crc32_wbf(data: &[u8]) -> u32 {
    let mut crc = 0xffff_ffffu32;
    for b in [0u8; 4].into_iter().chain(data[4..].iter().copied()) {
        crc ^= b as u32;
        for _ in 0..8 {
            crc = if crc & 1 != 0 { (crc >> 1) ^ 0xedb8_8320 } else { crc >> 1 };
        }
    }
    !crc
}

/// A 24-bit pointer followed by its 8-bit checksum.
fn pointer(d: &[u8], o: usize) -> io::Result<usize> {
    let sum = byte(d, o)?.wrapping_add(byte(d, o + 1)?).wrapping_add(byte(d, o + 2)?);
    if sum != byte(d, o + 3)? {
        return Err(bad("pointer checksum"));
    }
    u24(d, o)
}

impl WaveformFile {
    pub fn load(path: impl AsRef<Path>) -> io::Result<Self> {
        let meta = std::fs::metadata(path.as_ref())?;
        if meta.len() > MAX_FILE_SIZE as u64 {
            return Err(bad("file too large"));
        }
        Self::parse(std::fs::read(path)?)
    }

    pub fn parse(data: Vec<u8>) -> io::Result<Self> {
        if data.len() > MAX_FILE_SIZE {
            return Err(bad("file too large"));
        }
        let d = &data;
        if d.len() < 0x30 {
            return Err(bad("truncated header"));
        }
        let declared_len = u32_le(d, 0x04)? as usize;
        if declared_len != 0 && declared_len != d.len() {
            return Err(bad("file length mismatch"));
        }
        let want_crc = u32_le(d, 0x00)?;
        if want_crc != 0 && crc32_wbf(d) != want_crc {
            return Err(bad("file crc32 mismatch"));
        }
        if sum8(&d[8..0x1f]) != byte(d, 0x1f)? || sum8(&d[0x20..0x2f]) != byte(d, 0x2f)? {
            return Err(bad("header checksum"));
        }
        let mode_version = byte(d, 0x10)?;
        if mode_version != 0x19 {
            return Err(bad("unsupported mode version"));
        }
        // Frame rate: BCD at 0x17 for waveform revision 2, else binary at 0x18
        let frame_rate = if byte(d, 0x16)? == 2 {
            let b = byte(d, 0x17)?;
            let hi = b >> 4;
            let lo = b & 15;
            if hi > 9 || lo > 9 {
                return Err(bad("invalid BCD frame rate"));
            }
            hi as u32 * 10 + lo as u32
        } else {
            byte(d, 0x18)? as u32
        };
        if !(50..=100).contains(&frame_rate) {
            return Err(bad("unsupported frame rate"));
        }
        let wmta = u24(d, 0x20)?;
        let luts = byte(d, 0x24)?;
        let gray = match luts {
            4 => 32,
            0 | 2 => 16,
            _ => return Err(bad("unsupported LUT depth")),
        };
        let nmodes = byte(d, 0x25)? as usize + 1;
        let ntemps = byte(d, 0x26)? as usize + 1;
        let eb = byte(d, 0x28)?;
        let sb = byte(d, 0x29)?;
        if eb == sb {
            return Err(bad("end and raw markers collide"));
        }
        // Temperature table has ntemps + 1 boundary bytes followed by an 8-bit checksum
        let temp_end = 0x30 + ntemps + 1;
        let temp_tbl = d.get(0x30..temp_end).ok_or_else(|| bad("truncated temp table"))?;
        if sum8(temp_tbl) != byte(d, temp_end)? {
            return Err(bad("temp table checksum"));
        }
        let temps = temp_tbl[..ntemps].to_vec();
        let mut table = Vec::with_capacity(nmodes);
        for m in 0..nmodes {
            let a = pointer(d, wmta + 4 * m)?;
            table.push((0..ntemps).map(|t| pointer(d, a + 4 * t)).collect::<io::Result<_>>()?);
        }
        if table.len() <= Waveform::Du4 as usize {
            return Err(bad("too few modes"));
        }
        Ok(WaveformFile { data, temps, table, gray, eb, sb, frame_rate })
    }

    /// Frame rate the waveforms were made for, in Hz.
    pub fn frame_rate(&self) -> u32 {
        self.frame_rate
    }

    /// Index of the temperature range for `temp` C (the last range whose
    /// lower bound is at most `temp`, else the first).
    pub fn temp_index(&self, temp: i32) -> usize {
        self.temps.iter().rposition(|&t| t as i32 <= temp).unwrap_or(0)
    }

    /// Run-length decode one waveform into 2-bit values.
    fn decode(&self, mut i: usize) -> io::Result<Vec<u8>> {
        let d = &self.data;
        let mut out = Vec::new();
        let mut sum = 0u8;
        let mut raw = false;
        loop {
            let b = byte(d, i)?;
            if b == self.eb {
                if byte(d, i + 1)? != sum.wrapping_add(b) {
                    return Err(bad("data checksum"));
                }
                return Ok(out);
            }
            if b == self.sb {
                raw = !raw;
                sum = sum.wrapping_add(b);
                i += 1;
                continue;
            }
            let codes = [b & 3, b >> 2 & 3, b >> 4 & 3, b >> 6 & 3];
            if raw {
                if out.len() + 4 > MAX_DECODED_BYTES {
                    return Err(bad("decoded waveform too large"));
                }
                out.extend_from_slice(&codes);
                sum = sum.wrapping_add(b);
                i += 1;
            } else {
                let n = byte(d, i + 1)?;
                let add = (n as usize + 1) * 4;
                if out.len() + add > MAX_DECODED_BYTES {
                    return Err(bad("decoded waveform too large"));
                }
                for _ in 0..=n {
                    out.extend_from_slice(&codes);
                }
                sum = sum.wrapping_add(b).wrapping_add(n);
                i += 2;
            }
        }
    }

    /// 4-bit LUT of a mode at a temperature, as stock builds it
    /// (`onyx_get_waveform_allframes_4bit`): with 32 levels in the file,
    /// 4-bit level g is file level 2g.
    pub fn lut(&self, mode: Waveform, temp: i32) -> io::Result<Lut> {
        let g = self.gray;
        let vals = self.decode(self.table[mode as usize][self.temp_index(temp)])?;
        if vals.is_empty() || vals.len() % (g * g) != 0 {
            return Err(bad("waveform size"));
        }
        let step = g / 16;
        Ok(vals
            .chunks_exact(g * g)
            .map(|f| {
                let mut lut = [0u8; 256];
                for n in 0..16 {
                    for o in 0..16 {
                        lut[n << 4 | o] = f[n * step * g + o * step];
                    }
                }
                lut
            })
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Same LUTs as tools/wbf_export.py
    #[test]
    fn matches_wbf_export() {
        let root = concat!(env!("CARGO_MANIFEST_DIR"), "/../../work");
        let path = format!("{root}/fs/system/waveform/eink_waveform.wbf");
        if !Path::new(&path).exists() {
            eprintln!("no waveform file, skipped");
            return;
        }
        let f = WaveformFile::load(&path).expect("valid waveform file should parse");
        assert_eq!(f.frame_rate(), 85);
        assert_eq!(f.temp_index(24), 8);
        assert_eq!(f.lut(Waveform::Du, 24).unwrap().len(), 22);
        assert_eq!(f.lut(Waveform::A2, 24).unwrap().len(), 10);
        for (mode, temp, file) in [(Waveform::Gc16, 24, "gc16-24"), (Waveform::Init, 29, "init-29")] {
            let want = std::fs::read(format!("{root}/mainline/luts/{file}.lut")).unwrap();
            assert_eq!(f.lut(mode, temp).unwrap().concat(), want, "{file}");
        }
    }

    #[test]
    fn rejects_malformed_wbf() {
        assert!(WaveformFile::parse(vec![]).is_err());
        assert!(WaveformFile::parse(vec![0u8; 64]).is_err());
    }
}
