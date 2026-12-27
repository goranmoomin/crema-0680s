// SPDX-License-Identifier: GPL-2.0-only
//! The few DRM KMS ioctls needed to page flip raw frames on the msm card:
//! dumb buffers, a legacy modeset and page flips with events.

use std::fs::{File, OpenOptions};
use std::io::{self, Read};
use std::mem::size_of;
use std::os::fd::AsRawFd;
use std::ptr::NonNull;

const fn iowr<T>(nr: u64) -> u64 {
    3 << 30 | (size_of::<T>() as u64) << 16 | (b'd' as u64) << 8 | nr
}

#[repr(C)]
#[derive(Default)]
struct CardRes {
    fb_id_ptr: u64,
    crtc_id_ptr: u64,
    connector_id_ptr: u64,
    encoder_id_ptr: u64,
    count_fbs: u32,
    count_crtcs: u32,
    count_connectors: u32,
    count_encoders: u32,
    min_width: u32,
    max_width: u32,
    min_height: u32,
    max_height: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct ModeInfo {
    clock: u32,
    hdisplay: u16,
    hsync_start: u16,
    hsync_end: u16,
    htotal: u16,
    hskew: u16,
    vdisplay: u16,
    vsync_start: u16,
    vsync_end: u16,
    vtotal: u16,
    vscan: u16,
    vrefresh: u32,
    flags: u32,
    type_: u32,
    name: [u8; 32],
}

#[repr(C)]
#[derive(Default)]
struct GetConnector {
    encoders_ptr: u64,
    modes_ptr: u64,
    props_ptr: u64,
    prop_values_ptr: u64,
    count_modes: u32,
    count_props: u32,
    count_encoders: u32,
    encoder_id: u32,
    connector_id: u32,
    connector_type: u32,
    connector_type_id: u32,
    connection: u32,
    mm_width: u32,
    mm_height: u32,
    subpixel: u32,
    pad: u32,
}

#[repr(C)]
#[derive(Default)]
struct GetEncoder {
    encoder_id: u32,
    encoder_type: u32,
    crtc_id: u32,
    possible_crtcs: u32,
    possible_clones: u32,
}

#[repr(C)]
#[derive(Default)]
struct SetCrtc {
    set_connectors_ptr: u64,
    count_connectors: u32,
    crtc_id: u32,
    fb_id: u32,
    x: u32,
    y: u32,
    gamma_size: u32,
    mode_valid: u32,
    mode: ModeInfo,
}

#[repr(C)]
#[derive(Default)]
struct CreateDumb {
    height: u32,
    width: u32,
    bpp: u32,
    flags: u32,
    handle: u32,
    pitch: u32,
    size: u64,
}

#[repr(C)]
#[derive(Default)]
struct MapDumb {
    handle: u32,
    pad: u32,
    offset: u64,
}

#[repr(C)]
#[derive(Default)]
struct FbCmd2 {
    fb_id: u32,
    width: u32,
    height: u32,
    pixel_format: u32,
    flags: u32,
    handles: [u32; 4],
    pitches: [u32; 4],
    offsets: [u32; 4],
    _pad: u32,
    modifier: [u64; 4],
}

#[repr(C)]
#[derive(Default)]
struct PageFlip {
    crtc_id: u32,
    fb_id: u32,
    flags: u32,
    reserved: u32,
    user_data: u64,
}

const GETRESOURCES: u64 = iowr::<CardRes>(0xa0);
const SETCRTC: u64 = iowr::<SetCrtc>(0xa2);
const GETENCODER: u64 = iowr::<GetEncoder>(0xa6);
const GETCONNECTOR: u64 = iowr::<GetConnector>(0xa7);
const PAGE_FLIP: u64 = iowr::<PageFlip>(0xb0);
const CREATE_DUMB: u64 = iowr::<CreateDumb>(0xb2);
const MAP_DUMB: u64 = iowr::<MapDumb>(0xb3);
const ADDFB2: u64 = iowr::<FbCmd2>(0xb8);

const FORMAT_RGB565: u32 = u32::from_le_bytes(*b"RG16");
const MODE_CONNECTED: u32 = 1;
const PAGE_FLIP_EVENT: u32 = 1;
const EVENT_FLIP_COMPLETE: u32 = 2;

fn ioctl<T>(f: &File, req: u64, arg: &mut T) -> io::Result<()> {
    let mut eagain = 0u32;
    loop {
        // SAFETY: arg is the struct the request number was built from
        if unsafe { libc::ioctl(f.as_raw_fd(), req as _, arg as *mut T) } == 0 {
            return Ok(());
        }
        let e = io::Error::last_os_error();
        match e.raw_os_error() {
            Some(libc::EINTR) => continue,
            Some(libc::EAGAIN) if eagain < 100 => {
                eagain += 1;
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            _ => return Err(e),
        }
    }
}

/// A mapped dumb buffer with a framebuffer on it.
pub(crate) struct Buffer {
    pub fb: u32,
    map: NonNull<u16>,
    size: usize,
    /// Pitch in 16-bit words.
    pitch: usize,
    lines: usize,
}

// The mapping is only touched by the owner
unsafe impl Send for Buffer {}

impl crate::engine::Frame for Buffer {
    /// Write only: dumb buffers are write-combined.
    fn words(&mut self) -> (&mut [u16], usize) {
        // SAFETY: the mapping covers pitch * lines words and we hold &mut self
        (unsafe { std::slice::from_raw_parts_mut(self.map.as_ptr(), self.pitch * self.lines) }, self.pitch)
    }
}

impl Drop for Buffer {
    fn drop(&mut self) {
        // SAFETY: map and size come from mmap
        unsafe { libc::munmap(self.map.as_ptr().cast(), self.size) };
    }
}

pub(crate) struct Card {
    file: File,
    crtc: u32,
    connector: u32,
    mode: ModeInfo,
}

impl Card {
    /// Open the card and find its first connected connector and a CRTC for it.
    pub fn open(path: &str) -> io::Result<Card> {
        let file = OpenOptions::new().read(true).write(true).open(path)?;
        let mut res = CardRes::default();
        ioctl(&file, GETRESOURCES, &mut res)?;
        let mut crtcs = vec![0u32; res.count_crtcs as usize];
        let mut conns = vec![0u32; res.count_connectors as usize];
        let mut res = CardRes {
            crtc_id_ptr: crtcs.as_mut_ptr() as u64,
            count_crtcs: crtcs.len() as u32,
            connector_id_ptr: conns.as_mut_ptr() as u64,
            count_connectors: conns.len() as u32,
            ..Default::default()
        };
        ioctl(&file, GETRESOURCES, &mut res)?;
        crtcs.truncate(res.count_crtcs as usize);
        conns.truncate(res.count_connectors as usize);

        for &id in &conns {
            let mut c = GetConnector { connector_id: id, ..Default::default() };
            ioctl(&file, GETCONNECTOR, &mut c)?;
            if c.connection != MODE_CONNECTED || c.count_modes == 0 || c.count_encoders == 0 {
                continue;
            }
            let mut modes = vec![ModeInfo::default(); c.count_modes as usize];
            let mut encs = vec![0u32; c.count_encoders as usize];
            let mut c = GetConnector {
                connector_id: id,
                modes_ptr: modes.as_mut_ptr() as u64,
                count_modes: modes.len() as u32,
                encoders_ptr: encs.as_mut_ptr() as u64,
                count_encoders: encs.len() as u32,
                ..Default::default()
            };
            ioctl(&file, GETCONNECTOR, &mut c)?;
            modes.truncate(c.count_modes as usize);
            encs.truncate(c.count_encoders as usize);
            if modes.is_empty() || encs.is_empty() {
                continue;
            }
            let mut e = GetEncoder { encoder_id: encs[0], ..Default::default() };
            ioctl(&file, GETENCODER, &mut e)?;
            let crtc = if e.crtc_id != 0 {
                e.crtc_id
            } else {
                crtcs
                    .iter()
                    .enumerate()
                    .find(|&(idx, _)| idx < 32 && (e.possible_crtcs & (1u32 << idx)) != 0)
                    .map(|(_, &id)| id)
                    .ok_or_else(|| io::Error::other("no compatible CRTC"))?
            };
            return Ok(Card { file, crtc, connector: id, mode: modes[0] });
        }
        Err(io::Error::other("no connected connector"))
    }

    /// Size of the connector's mode.
    pub fn mode_size(&self) -> (usize, usize) {
        (self.mode.hdisplay as usize, self.mode.vdisplay as usize)
    }

    /// Create an RGB565 dumb buffer of the mode's size, with a framebuffer.
    pub fn create_buffer(&self) -> io::Result<Buffer> {
        let (w, h) = self.mode_size();
        let mut c = CreateDumb { width: w as u32, height: h as u32, bpp: 16, ..Default::default() };
        ioctl(&self.file, CREATE_DUMB, &mut c)?;
        let mut f = FbCmd2 {
            width: w as u32,
            height: h as u32,
            pixel_format: FORMAT_RGB565,
            ..Default::default()
        };
        f.handles[0] = c.handle;
        f.pitches[0] = c.pitch;
        ioctl(&self.file, ADDFB2, &mut f)?;
        let mut m = MapDumb { handle: c.handle, ..Default::default() };
        ioctl(&self.file, MAP_DUMB, &mut m)?;
        let size = usize::try_from(c.size).map_err(|_| io::Error::other("dumb buffer size overflow"))?;
        let pitch_bytes = c.pitch as usize;
        let need_bytes = pitch_bytes.checked_mul(h).ok_or_else(|| io::Error::other("pitch overflow"))?;
        if pitch_bytes % 2 != 0 || pitch_bytes < w * 2 || need_bytes > size || size > isize::MAX as usize {
            return Err(io::Error::other("invalid dumb buffer geometry"));
        }
        // SAFETY: maps the dumb buffer at the offset the kernel gave us
        let p = unsafe {
            libc::mmap(
                std::ptr::null_mut(),
                size,
                libc::PROT_READ | libc::PROT_WRITE,
                libc::MAP_SHARED,
                self.file.as_raw_fd(),
                m.offset as libc::off_t,
            )
        };
        if p == libc::MAP_FAILED {
            return Err(io::Error::last_os_error());
        }
        let map = NonNull::new(p.cast()).ok_or_else(|| io::Error::other("mmap returned null"))?;
        Ok(Buffer {
            fb: f.fb_id,
            map,
            size,
            pitch: pitch_bytes / 2,
            lines: h,
        })
    }

    /// Modeset with `fb` as the first frame.
    pub fn set_crtc(&self, fb: u32) -> io::Result<()> {
        let mut conn = self.connector;
        let mut s = SetCrtc {
            set_connectors_ptr: &mut conn as *mut u32 as u64,
            count_connectors: 1,
            crtc_id: self.crtc,
            fb_id: fb,
            mode_valid: 1,
            mode: self.mode,
            ..Default::default()
        };
        ioctl(&self.file, SETCRTC, &mut s)
    }

    /// Queue a page flip to `fb`; `wait_flip` returns when it is done.
    pub fn page_flip(&self, fb: u32) -> io::Result<()> {
        let mut p = PageFlip { crtc_id: self.crtc, fb_id: fb, flags: PAGE_FLIP_EVENT, ..Default::default() };
        ioctl(&self.file, PAGE_FLIP, &mut p)
    }

    /// Block until a flip complete event arrives (bounded by a 2 s timeout).
    /// On this panel the event comes at the end of the frame transfer.
    pub fn wait_flip(&self) -> io::Result<()> {
        let mut buf = [0u8; 1024];
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        loop {
            let rem = deadline.saturating_duration_since(std::time::Instant::now());
            if rem.is_zero() {
                return Err(io::Error::new(io::ErrorKind::TimedOut, "DRM flip event timed out"));
            }
            let mut pfd = libc::pollfd { fd: self.file.as_raw_fd(), events: libc::POLLIN, revents: 0 };
            let timeout_ms = rem.as_millis().min(i32::MAX as u128) as libc::c_int;
            // SAFETY: valid pollfd pointer for 1 descriptor
            let pr = unsafe { libc::poll(&mut pfd, 1, timeout_ms) };
            if pr < 0 {
                let e = io::Error::last_os_error();
                if e.kind() == io::ErrorKind::Interrupted {
                    continue;
                }
                return Err(e);
            }
            if pr == 0 {
                return Err(io::Error::new(io::ErrorKind::TimedOut, "DRM flip event timed out"));
            }
            let n = match (&self.file).read(&mut buf) {
                Ok(0) => return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "DRM fd EOF")),
                Ok(n) => n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(e),
            };
            let mut o = 0;
            while o + 8 <= n {
                let typ = u32::from_ne_bytes(buf[o..o + 4].try_into().unwrap());
                let len = u32::from_ne_bytes(buf[o + 4..o + 8].try_into().unwrap()) as usize;
                if len < 8 || o + len > n {
                    return Err(io::Error::new(io::ErrorKind::InvalidData, "malformed DRM event"));
                }
                if typ == EVENT_FLIP_COMPLETE {
                    return Ok(());
                }
                o += len;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Sizes of the uapi structs on 64-bit
    #[test]
    fn struct_sizes() {
        assert_eq!(size_of::<CardRes>(), 64);
        assert_eq!(size_of::<ModeInfo>(), 68);
        assert_eq!(size_of::<GetConnector>(), 80);
        assert_eq!(size_of::<GetEncoder>(), 20);
        assert_eq!(size_of::<SetCrtc>(), 104);
        assert_eq!(size_of::<CreateDumb>(), 32);
        assert_eq!(size_of::<MapDumb>(), 16);
        assert_eq!(size_of::<FbCmd2>(), 104);
        assert_eq!(size_of::<PageFlip>(), 24);
    }
}
