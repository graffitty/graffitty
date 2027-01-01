//! Hand Gestures' camera on Linux: V4L2 through `libc::ioctl` (no C library).
//!
//! Devices are discovered under `/dev/video*` with `VIDIOC_QUERYCAP`, filtering
//! out metadata-only nodes and devices with no supported pixel format. Virtual
//! cameras (`v4l2loopback`, `vivid`, etc.) stay last in [`devices`] and are
//! only used by automatic choice when no physical camera exists. Frames arrive
//! from MMAP buffers on a dedicated capture thread woken by a pipe on [`close`],
//! converted from YUY2, NV12, MJPG (or RGB3/BGR3) to top-down BGRA rows.
#![cfg_attr(not(target_os = "linux"), allow(dead_code))]

use super::{Device, Shared, State};
use std::sync::Arc;

#[cfg(target_os = "linux")]
use std::collections::HashMap;
#[cfg(target_os = "linux")]
use std::ffi::CString;
#[cfg(target_os = "linux")]
use std::fs;
#[cfg(target_os = "linux")]
use std::io;
#[cfg(target_os = "linux")]
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
#[cfg(target_os = "linux")]
use std::os::unix::fs::MetadataExt;
#[cfg(target_os = "linux")]
use std::path::{Path, PathBuf};
#[cfg(target_os = "linux")]
use std::sync::atomic::{AtomicBool, Ordering};
#[cfg(target_os = "linux")]
use std::sync::{Mutex, OnceLock};
#[cfg(target_os = "linux")]
use std::thread::JoinHandle;

/// Shown when `/dev/video*` cannot be opened due to permissions.
const DENIED_MESSAGE: &str = "Camera access is off. Add your user to the video group and sign in again (or allow access to /dev/video).";

const TARGET_WIDTH: u32 = 1280;
const TARGET_HEIGHT: u32 = 720;
const TARGET_FPS: f64 = 30.0;

// ---- V4L2 kernel ABI (linux/videodev2.h, 64-bit Linux x86_64 & aarch64) ----

const fn fourcc(a: u8, b: u8, c: u8, d: u8) -> u32 {
    (a as u32) | ((b as u32) << 8) | ((c as u32) << 16) | ((d as u32) << 24)
}

const V4L2_PIX_FMT_YUYV: u32 = fourcc(b'Y', b'U', b'Y', b'V');
const V4L2_PIX_FMT_NV12: u32 = fourcc(b'N', b'V', b'1', b'2');
const V4L2_PIX_FMT_MJPEG: u32 = fourcc(b'M', b'J', b'P', b'G');
const V4L2_PIX_FMT_JPEG: u32 = fourcc(b'J', b'P', b'E', b'G');
const V4L2_PIX_FMT_RGB24: u32 = fourcc(b'R', b'G', b'B', b'3');
const V4L2_PIX_FMT_BGR24: u32 = fourcc(b'B', b'G', b'R', b'3');

const V4L2_BUF_TYPE_VIDEO_CAPTURE: u32 = 1;
const V4L2_MEMORY_MMAP: u32 = 1;
const V4L2_FIELD_ANY: u32 = 0;

const V4L2_CAP_VIDEO_CAPTURE: u32 = 0x0000_0001;
const V4L2_CAP_META_CAPTURE: u32 = 0x0080_0000;
const V4L2_CAP_STREAMING: u32 = 0x0400_0000;
const V4L2_CAP_DEVICE_CAPS: u32 = 0x8000_0000;

const V4L2_BUF_FLAG_ERROR: u32 = 0x0000_0040;

const V4L2_FRMSIZE_TYPE_DISCRETE: u32 = 1;
const V4L2_FRMSIZE_TYPE_CONTINUOUS: u32 = 2;
const V4L2_FRMSIZE_TYPE_STEPWISE: u32 = 3;

const V4L2_FRMIVAL_TYPE_DISCRETE: u32 = 1;
const V4L2_FRMIVAL_TYPE_CONTINUOUS: u32 = 2;
const V4L2_FRMIVAL_TYPE_STEPWISE: u32 = 3;

const IOC_WRITE: u32 = 1;
const IOC_READ: u32 = 2;

const fn ioc(dir: u32, ty: u8, nr: u8, size: usize) -> u32 {
    (dir << 30) | ((size as u32) << 16) | ((ty as u32) << 8) | (nr as u32)
}

const fn ior<T>(ty: u8, nr: u8) -> u32 {
    ioc(IOC_READ, ty, nr, std::mem::size_of::<T>())
}

const fn iow<T>(ty: u8, nr: u8) -> u32 {
    ioc(IOC_WRITE, ty, nr, std::mem::size_of::<T>())
}

const fn iowr<T>(ty: u8, nr: u8) -> u32 {
    ioc(IOC_READ | IOC_WRITE, ty, nr, std::mem::size_of::<T>())
}

const VIDIOC_QUERYCAP: u32 = ior::<V4l2Capability>(b'V', 0);
const VIDIOC_ENUM_FMT: u32 = iowr::<V4l2FmtDesc>(b'V', 2);
const VIDIOC_S_FMT: u32 = iowr::<V4l2Format>(b'V', 5);
const VIDIOC_REQBUFS: u32 = iowr::<V4l2RequestBuffers>(b'V', 8);
const VIDIOC_QUERYBUF: u32 = iowr::<V4l2Buffer>(b'V', 9);
const VIDIOC_QBUF: u32 = iowr::<V4l2Buffer>(b'V', 15);
const VIDIOC_DQBUF: u32 = iowr::<V4l2Buffer>(b'V', 17);
const VIDIOC_STREAMON: u32 = iow::<i32>(b'V', 18);
const VIDIOC_STREAMOFF: u32 = iow::<i32>(b'V', 19);
const VIDIOC_S_PARM: u32 = iowr::<V4l2StreamParm>(b'V', 22);
const VIDIOC_ENUM_FRAMESIZES: u32 = iowr::<V4l2FrmSizeEnum>(b'V', 74);
const VIDIOC_ENUM_FRAMEINTERVALS: u32 = iowr::<V4l2FrmIvalEnum>(b'V', 75);

#[repr(C)]
#[derive(Clone, Copy)]
struct V4l2Capability {
    driver: [u8; 16],
    card: [u8; 32],
    bus_info: [u8; 32],
    version: u32,
    capabilities: u32,
    device_caps: u32,
    reserved: [u32; 3],
}

#[repr(C)]
#[derive(Clone, Copy)]
struct V4l2FmtDesc {
    index: u32,
    type_: u32,
    flags: u32,
    description: [u8; 32],
    pixelformat: u32,
    mbus_code: u32,
    reserved: [u32; 3],
}

#[repr(C)]
#[derive(Clone, Copy)]
struct V4l2FrmSizeEnum {
    index: u32,
    pixel_format: u32,
    type_: u32,
    // Discrete: [width, height, ..]; Stepwise/Continuous: [min_w, max_w, step_w, min_h, max_h, step_h].
    data: [u32; 6],
    reserved: [u32; 2],
}

#[repr(C)]
#[derive(Clone, Copy)]
struct V4l2FrmIvalEnum {
    index: u32,
    pixel_format: u32,
    width: u32,
    height: u32,
    type_: u32,
    // Discrete: [num, den, ..]; Stepwise/Continuous: [min_num, min_den, max_num, max_den, step_num, step_den].
    data: [u32; 6],
    reserved: [u32; 2],
}

#[repr(C)]
#[derive(Clone, Copy)]
struct V4l2PixFormat {
    width: u32,
    height: u32,
    pixelformat: u32,
    field: u32,
    bytesperline: u32,
    sizeimage: u32,
    colorspace: u32,
    priv_: u32,
    flags: u32,
    ycbcr_enc: u32,
    quantization: u32,
    xfer_func: u32,
}

/// 8-byte aligned to match `struct v4l2_window` (which holds pointers) inside
/// C's `union fmt` on 64-bit Linux, placing `fmt` at offset 8 (total 208 bytes).
#[repr(C, align(8))]
#[derive(Clone, Copy)]
union V4l2FormatUnion {
    pix: V4l2PixFormat,
    raw: [u8; 200],
}

#[repr(C)]
#[derive(Clone, Copy)]
struct V4l2Format {
    type_: u32,
    fmt: V4l2FormatUnion,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct V4l2Fract {
    numerator: u32,
    denominator: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct V4l2CaptureParm {
    capability: u32,
    capturemode: u32,
    timeperframe: V4l2Fract,
    extendedmode: u32,
    readbuffers: u32,
    reserved: [u32; 4],
}

#[repr(C)]
#[derive(Clone, Copy)]
union V4l2StreamParmUnion {
    capture: V4l2CaptureParm,
    raw: [u8; 200],
}

#[repr(C)]
#[derive(Clone, Copy)]
struct V4l2StreamParm {
    type_: u32,
    parm: V4l2StreamParmUnion,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct V4l2RequestBuffers {
    count: u32,
    type_: u32,
    memory: u32,
    capabilities: u32,
    flags: u8,
    reserved: [u8; 3],
}

#[repr(C)]
#[derive(Clone, Copy)]
struct V4l2Timecode {
    type_: u32,
    flags: u32,
    frames: u8,
    seconds: u8,
    minutes: u8,
    hours: u8,
    userbits: [u8; 4],
}

#[repr(C)]
#[derive(Clone, Copy)]
struct V4l2Timeval {
    tv_sec: i64,
    tv_usec: i64,
}

#[repr(C)]
#[derive(Clone, Copy)]
union V4l2BufferM {
    offset: u32,
    userptr: usize,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct V4l2Buffer {
    index: u32,
    type_: u32,
    bytesused: u32,
    flags: u32,
    field: u32,
    timestamp: V4l2Timeval,
    timecode: V4l2Timecode,
    sequence: u32,
    memory: u32,
    m: V4l2BufferM,
    length: u32,
    reserved2: u32,
    request_fd: i32,
}

// ---- Pure classification, mode selection and pixel conversion ----

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Tier {
    BuiltIn = 0,
    External = 1,
    Virtual = 2,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Candidate {
    device: Device,
    node_path: String,
    node_index: u32,
    tier: Tier,
}

fn cstr_field(bytes: &[u8]) -> String {
    let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
    String::from_utf8_lossy(&bytes[..end]).trim().to_string()
}

/// True when the node offers single-planar streaming video capture (not a
/// metadata-only node such as UVC's paired `/dev/video1`).
fn is_video_capture_node(capabilities: u32, device_caps: u32) -> bool {
    let caps = if capabilities & V4L2_CAP_DEVICE_CAPS != 0 {
        device_caps
    } else {
        capabilities
    };
    let capture = caps & V4L2_CAP_VIDEO_CAPTURE != 0;
    let streaming = caps & V4L2_CAP_STREAMING != 0;
    let meta_only = (caps & V4L2_CAP_META_CAPTURE != 0) && !capture;
    capture && streaming && !meta_only
}

fn is_supported_fourcc(fmt: u32) -> bool {
    matches!(
        fmt,
        V4L2_PIX_FMT_YUYV
            | V4L2_PIX_FMT_NV12
            | V4L2_PIX_FMT_MJPEG
            | V4L2_PIX_FMT_JPEG
            | V4L2_PIX_FMT_RGB24
            | V4L2_PIX_FMT_BGR24
    )
}

fn classify_camera(driver: &str, card: &str, bus_info: &str, usb_removable: Option<&str>) -> Tier {
    let d = driver.to_ascii_lowercase();
    let c = card.to_ascii_lowercase();
    let b = bus_info.to_ascii_lowercase();

    if d.contains("loopback")
        || d.contains("vivid")
        || d.contains("vcam")
        || d.contains("akvcam")
        || b.contains("v4l2loopback")
        || b.contains("virtual")
        || c.contains("virtual")
        || c.contains("dummy")
    {
        return Tier::Virtual;
    }

    if usb_removable.is_some_and(|r| r.trim().eq_ignore_ascii_case("fixed"))
        || b.starts_with("platform:")
        || b.starts_with("ipu")
        || b.starts_with("acpi:")
        || b.starts_with("pci:")
        || c.contains("integrated")
        || c.contains("built-in")
        || c.contains("builtin")
        || c.contains("internal")
        || c.contains("facetime")
        || c.contains("hd user facing")
        || c.contains("laptop")
    {
        return Tier::BuiltIn;
    }

    Tier::External
}

fn sort_candidates(candidates: &mut [Candidate]) {
    candidates.sort_by(|a, b| {
        a.tier
            .cmp(&b.tier)
            .then_with(|| a.node_index.cmp(&b.node_index))
    });
}

/// Picks the requested device when still present, otherwise the automatic
/// choice: built-in first, then real external, then virtual only if no real
/// camera exists (matching macOS, Windows, and `BRIEF.md`).
fn select_candidate<'a>(
    candidates: &'a [Candidate],
    requested: Option<&str>,
) -> Option<&'a Candidate> {
    if let Some(id) = requested
        && let Some(found) = candidates.iter().find(|c| c.device.id == id)
    {
        return Some(found);
    }
    candidates
        .iter()
        .find(|c| c.tier != Tier::Virtual)
        .or_else(|| candidates.first())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Mode {
    pixelformat: u32,
    width: u32,
    height: u32,
    /// Chosen frame interval numerator/denominator (seconds per frame).
    interval_num: u32,
    interval_den: u32,
}

impl Mode {
    fn fps(self) -> f64 {
        if self.interval_num == 0 || self.interval_den == 0 {
            TARGET_FPS
        } else {
            self.interval_den as f64 / self.interval_num as f64
        }
    }
}

/// Lower score wins: prefer >= 24 fps (so USB 2.0 720p@30 MJPG beats 720p@10
/// YUYV), nearest to 1280x720, nearest to 30 fps, then uncompressed over MJPG.
fn mode_rank(mode: Mode) -> (u8, u64, u32, u8) {
    let fps = mode.fps();
    let slow_tier = if fps >= 24.0 { 0 } else { 1 };
    let dw = mode.width.abs_diff(TARGET_WIDTH) as u64;
    let dh = mode.height.abs_diff(TARGET_HEIGHT) as u64;
    let res_dist = dw * dw + dh * dh;
    let fps_dist = ((fps - TARGET_FPS).abs() * 100.0).round() as u32;
    let fmt_rank = match mode.pixelformat {
        V4L2_PIX_FMT_NV12 => 0,
        V4L2_PIX_FMT_YUYV => 1,
        V4L2_PIX_FMT_BGR24 | V4L2_PIX_FMT_RGB24 => 2,
        V4L2_PIX_FMT_MJPEG | V4L2_PIX_FMT_JPEG => 3,
        _ => 4,
    };
    (slow_tier, res_dist, fps_dist, fmt_rank)
}

fn pick_best_mode(modes: &[Mode]) -> Option<Mode> {
    modes.iter().copied().min_by_key(|&m| mode_rank(m))
}

fn clamp_step(target: u32, min: u32, max: u32, step: u32) -> u32 {
    if max <= min {
        return min;
    }
    let clamped = target.clamp(min, max);
    if step <= 1 {
        clamped
    } else {
        min + ((clamped - min) / step) * step
    }
}

#[inline]
fn yuv_to_bgra(y: u8, u: u8, v: u8) -> [u8; 4] {
    let c = (y as i32 - 16).max(0);
    let d = u as i32 - 128;
    let e = v as i32 - 128;
    let r = ((298 * c + 409 * e + 128) >> 8).clamp(0, 255) as u8;
    let g = ((298 * c - 100 * d - 208 * e + 128) >> 8).clamp(0, 255) as u8;
    let b = ((298 * c + 516 * d + 128) >> 8).clamp(0, 255) as u8;
    [b, g, r, 255]
}

fn yuy2_to_bgra(src: &[u8], width: usize, height: usize, stride: usize, out: &mut Vec<u8>) -> bool {
    let row_bytes = width.saturating_mul(2);
    let stride = stride.max(row_bytes);
    if width == 0 || height == 0 || stride.checked_mul(height).is_none_or(|n| src.len() < n) {
        return false;
    }
    out.resize(width * height * 4, 0);
    for y in 0..height {
        let srow = &src[y * stride..][..row_bytes];
        let drow = &mut out[y * width * 4..][..width * 4];
        let pairs = width / 2;
        for i in 0..pairs {
            let s = &srow[i * 4..][..4];
            let (y0, u, y1, v) = (s[0], s[1], s[2], s[3]);
            drow[i * 8..][..4].copy_from_slice(&yuv_to_bgra(y0, u, v));
            drow[i * 8 + 4..][..4].copy_from_slice(&yuv_to_bgra(y1, u, v));
        }
        if width % 2 == 1 {
            let base = pairs * 4;
            let (y0, u) = (srow[base], srow[base + 1]);
            drow[pairs * 8..][..4].copy_from_slice(&yuv_to_bgra(y0, u, 128));
        }
    }
    true
}

fn nv12_to_bgra(src: &[u8], width: usize, height: usize, stride: usize, out: &mut Vec<u8>) -> bool {
    let y_stride = stride.max(width);
    let uv_rows = height / 2;
    let y_len = match y_stride.checked_mul(height) {
        Some(n) if width > 0 && height > 0 => n,
        _ => return false,
    };
    let uv_len = match y_stride.checked_mul(uv_rows) {
        Some(n) => n,
        None => return false,
    };
    if src.len() < y_len.saturating_add(uv_len) {
        return false;
    }
    let y_plane = &src[..y_len];
    let uv_plane = &src[y_len..][..uv_len];
    out.resize(width * height * 4, 0);
    for row in 0..height {
        let y_row = &y_plane[row * y_stride..][..width];
        let uv_row = if uv_rows > 0 {
            &uv_plane[(row / 2).min(uv_rows - 1) * y_stride..][..y_stride]
        } else {
            &[]
        };
        let dst = &mut out[row * width * 4..][..width * 4];
        for (x, px) in dst.chunks_exact_mut(4).enumerate() {
            let uv_idx = x & !1;
            let (u, v) = if uv_idx + 1 < uv_row.len() {
                (uv_row[uv_idx], uv_row[uv_idx + 1])
            } else {
                (128, 128)
            };
            px.copy_from_slice(&yuv_to_bgra(y_row[x], u, v));
        }
    }
    true
}

/// Inserts a 9-byte `APP0 AVI1` marker right after `SOI` so `zune-jpeg` fills
/// the standard JPEG Annex K Huffman tables on DHT-less UVC MJPEG frames.
fn patch_mjpeg_avi1(src: &[u8]) -> Option<Vec<u8>> {
    if src.len() < 4 || src[0] != 0xFF || src[1] != 0xD8 {
        return None;
    }
    const AVI1: [u8; 9] = [0xFF, 0xE0, 0x00, 0x07, b'A', b'V', b'I', b'1', 0x00];
    let mut patched = Vec::with_capacity(src.len() + AVI1.len());
    patched.extend_from_slice(&src[..2]);
    patched.extend_from_slice(&AVI1);
    patched.extend_from_slice(&src[2..]);
    Some(patched)
}

fn mjpeg_to_bgra(src: &[u8], out: &mut Vec<u8>) -> Option<(usize, usize)> {
    let decoded = image::load_from_memory_with_format(src, image::ImageFormat::Jpeg)
        .or_else(|e| {
            let patched = patch_mjpeg_avi1(src).ok_or(e)?;
            image::load_from_memory_with_format(&patched, image::ImageFormat::Jpeg)
        })
        .ok()?;
    let rgb = decoded.to_rgb8();
    let (w, h) = (rgb.width() as usize, rgb.height() as usize);
    if w == 0 || h == 0 {
        return None;
    }
    out.resize(w * h * 4, 0);
    for (dst, src) in out.chunks_exact_mut(4).zip(rgb.as_raw().chunks_exact(3)) {
        dst.copy_from_slice(&[src[2], src[1], src[0], 255]);
    }
    Some((w, h))
}

fn rgb24_to_bgra(
    src: &[u8],
    width: usize,
    height: usize,
    stride: usize,
    bgr: bool,
    out: &mut Vec<u8>,
) -> bool {
    let row_bytes = width.saturating_mul(3);
    let stride = stride.max(row_bytes);
    if width == 0 || height == 0 || stride.checked_mul(height).is_none_or(|n| src.len() < n) {
        return false;
    }
    out.resize(width * height * 4, 0);
    for y in 0..height {
        let srow = &src[y * stride..][..row_bytes];
        let drow = &mut out[y * width * 4..][..width * 4];
        for (dst, px) in drow.chunks_exact_mut(4).zip(srow.chunks_exact(3)) {
            if bgr {
                dst.copy_from_slice(&[px[0], px[1], px[2], 255]);
            } else {
                dst.copy_from_slice(&[px[2], px[1], px[0], 255]);
            }
        }
    }
    true
}

fn convert_frame(
    pixelformat: u32,
    src: &[u8],
    width: usize,
    height: usize,
    bytesperline: usize,
    out: &mut Vec<u8>,
) -> Option<(usize, usize)> {
    match pixelformat {
        V4L2_PIX_FMT_YUYV => {
            yuy2_to_bgra(src, width, height, bytesperline, out).then_some((width, height))
        }
        V4L2_PIX_FMT_NV12 => {
            nv12_to_bgra(src, width, height, bytesperline, out).then_some((width, height))
        }
        V4L2_PIX_FMT_MJPEG | V4L2_PIX_FMT_JPEG => mjpeg_to_bgra(src, out),
        V4L2_PIX_FMT_RGB24 => {
            rgb24_to_bgra(src, width, height, bytesperline, false, out).then_some((width, height))
        }
        V4L2_PIX_FMT_BGR24 => {
            rgb24_to_bgra(src, width, height, bytesperline, true, out).then_some((width, height))
        }
        _ => None,
    }
}

fn parse_video_index(name: &str) -> Option<u32> {
    name.strip_prefix("video")?.parse::<u32>().ok()
}

// ---- Linux V4L2 runtime ----

#[cfg(target_os = "linux")]
mod linux {
    use super::*;

    /// A running V4L2 capture thread and its wakeup pipe write end. Dropping
    /// `wake_tx` closes the pipe and wakes `poll()` via `POLLHUP` without ever
    /// risking `SIGPIPE`. `Send` so the UI thread can close it.
    pub(in super::super) struct Handle {
        stop: Arc<AtomicBool>,
        wake_tx: Option<OwnedFd>,
        thread: Option<JoinHandle<()>>,
    }

    impl Handle {
        fn stop_and_join(&mut self) {
            self.stop.store(true, Ordering::SeqCst);
            // Closing the write end wakes `poll` on `wake_rx` with `POLLHUP`
            // without writing to a possibly-closed pipe (no SIGPIPE).
            drop(self.wake_tx.take());
            if let Some(thread) = self.thread.take() {
                let _ = thread.join();
            }
        }
    }

    impl Drop for Handle {
        fn drop(&mut self) {
            self.stop_and_join();
        }
    }

    fn xioctl<T>(fd: RawFd, request: u32, arg: &mut T) -> io::Result<()> {
        loop {
            // SAFETY: caller supplies a `#[repr(C)]` V4L2 struct matching `request`.
            let ret = unsafe { libc::ioctl(fd, request as libc::Ioctl, arg as *mut T) };
            if ret == 0 {
                return Ok(());
            }
            let err = io::Error::last_os_error();
            if err.raw_os_error() == Some(libc::EINTR) {
                continue;
            }
            return Err(err);
        }
    }

    fn open_video_fd(path: &str) -> io::Result<OwnedFd> {
        let cpath = CString::new(path).map_err(|_| io::Error::from_raw_os_error(libc::EINVAL))?;
        // SAFETY: `cpath` is NUL-terminated; O_NONBLOCK avoids hanging on probes.
        let fd = unsafe {
            libc::open(
                cpath.as_ptr(),
                libc::O_RDWR | libc::O_NONBLOCK | libc::O_CLOEXEC,
            )
        };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: `fd` was just returned by `open`.
        Ok(unsafe { OwnedFd::from_raw_fd(fd) })
    }

    fn is_permission_error(err: &io::Error) -> bool {
        matches!(err.raw_os_error(), Some(libc::EACCES | libc::EPERM))
    }

    fn is_disconnect_error(err: &io::Error) -> bool {
        matches!(
            err.raw_os_error(),
            Some(libc::ENODEV | libc::EIO | libc::ENXIO | libc::ENOENT)
        )
    }

    fn report_open_error(shared: &Shared, path: &str, err: &io::Error) {
        match err.raw_os_error() {
            Some(libc::EACCES | libc::EPERM) => shared.fail(State::Denied, DENIED_MESSAGE.into()),
            Some(libc::EBUSY) => shared.native_state(7),
            Some(libc::ENODEV | libc::ENOENT | libc::ENXIO) => shared.native_state(6),
            _ => shared.fail(State::Failed, format!("V4L2 camera ({path}): {err}")),
        }
    }

    /// Maps `/dev/videoN` paths to stable udev names from `/dev/v4l/by-id` or
    /// `/dev/v4l/by-path`.
    fn stable_udev_map(dir: &str) -> Vec<(PathBuf, String)> {
        let Ok(entries) = fs::read_dir(dir) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if let Ok(target) = fs::canonicalize(entry.path()) {
                out.push((target, name));
            }
        }
        out.sort_by(|a, b| a.1.cmp(&b.1));
        out
    }

    fn read_usb_removable(node_index: u32) -> Option<String> {
        let base = PathBuf::from(format!("/sys/class/video4linux/video{node_index}/device"));
        for rel in ["../removable", "../../removable"] {
            if let Ok(text) = fs::read_to_string(base.join(rel)) {
                return Some(text);
            }
        }
        None
    }

    fn has_supported_format(fd: RawFd) -> bool {
        for index in 0..64u32 {
            // SAFETY: V4l2FmtDesc is plain integer/byte fields.
            let mut desc: V4l2FmtDesc = unsafe { std::mem::zeroed() };
            desc.index = index;
            desc.type_ = V4L2_BUF_TYPE_VIDEO_CAPTURE;
            if xioctl(fd, VIDIOC_ENUM_FMT, &mut desc).is_err() {
                break;
            }
            if is_supported_fourcc(desc.pixelformat) {
                return true;
            }
        }
        false
    }

    #[derive(Clone, PartialEq, Eq, Hash)]
    struct NodeStamp {
        path: String,
        rdev: u64,
        sysfs_name: String,
    }

    #[derive(Clone)]
    struct ProbedCaps {
        driver: String,
        card: String,
        bus_info: String,
    }

    /// Cache of `VIDIOC_QUERYCAP` + `VIDIOC_ENUM_FMT` probes keyed by
    /// `(path, rdev, sysfs_name)` so the 2-second `devices()` poll never
    /// repeatedly opens or wakes sleeping cameras. Unplugged nodes are pruned.
    fn probe_cache() -> &'static Mutex<HashMap<NodeStamp, Option<ProbedCaps>>> {
        static CACHE: OnceLock<Mutex<HashMap<NodeStamp, Option<ProbedCaps>>>> = OnceLock::new();
        CACHE.get_or_init(|| Mutex::new(HashMap::new()))
    }

    fn node_stamp(node_index: u32, node_path: &str) -> Option<NodeStamp> {
        let meta = fs::metadata(node_path).ok()?;
        let sysfs_name =
            fs::read_to_string(format!("/sys/class/video4linux/video{node_index}/name"))
                .unwrap_or_default()
                .trim()
                .to_string();
        Some(NodeStamp {
            path: node_path.to_string(),
            rdev: meta.rdev(),
            sysfs_name,
        })
    }

    fn probe_node(node_path: &str) -> Result<Option<ProbedCaps>, io::Error> {
        let fd = open_video_fd(node_path)?;
        // SAFETY: V4l2Capability is plain integer/byte fields.
        let mut cap: V4l2Capability = unsafe { std::mem::zeroed() };
        if xioctl(fd.as_raw_fd(), VIDIOC_QUERYCAP, &mut cap).is_err() {
            return Ok(None);
        }
        if !is_video_capture_node(cap.capabilities, cap.device_caps)
            || !has_supported_format(fd.as_raw_fd())
        {
            return Ok(None);
        }
        Ok(Some(ProbedCaps {
            driver: cstr_field(&cap.driver),
            card: cstr_field(&cap.card),
            bus_info: cstr_field(&cap.bus_info),
        }))
    }

    struct ScanResult {
        candidates: Vec<Candidate>,
        saw_denied: bool,
        saw_busy: bool,
    }

    fn scan_candidates(use_cache: bool) -> ScanResult {
        let Ok(entries) = fs::read_dir("/dev") else {
            return ScanResult {
                candidates: Vec::new(),
                saw_denied: false,
                saw_busy: false,
            };
        };
        let mut nodes: Vec<(u32, String)> = entries
            .flatten()
            .filter_map(|e| {
                let name = e.file_name().to_string_lossy().into_owned();
                let idx = parse_video_index(&name)?;
                Some((idx, format!("/dev/{name}")))
            })
            .collect();
        nodes.sort_by_key(|(idx, _)| *idx);

        let stamps: Vec<(u32, String, Option<NodeStamp>)> = nodes
            .into_iter()
            .map(|(idx, path)| (idx, path.clone(), node_stamp(idx, &path)))
            .collect();

        // Prune unplugged nodes so replugging at the same /dev/videoN re-probes.
        {
            let mut cache = probe_cache().lock().unwrap_or_else(|e| e.into_inner());
            cache.retain(|k, _| stamps.iter().any(|(_, _, s)| s.as_ref() == Some(k)));
        }

        let by_id = stable_udev_map("/dev/v4l/by-id");
        let by_path = stable_udev_map("/dev/v4l/by-path");

        let mut candidates = Vec::new();
        let mut saw_denied = false;
        let mut saw_busy = false;
        let mut used_ids: Vec<String> = Vec::new();

        for (node_index, node_path, stamp) in stamps {
            let cached = if use_cache {
                stamp.as_ref().and_then(|s| {
                    probe_cache()
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .get(s)
                        .cloned()
                })
            } else {
                None
            };
            let probed = match cached {
                Some(entry) => entry,
                None => match probe_node(&node_path) {
                    Ok(entry) => {
                        if let Some(s) = stamp {
                            probe_cache()
                                .lock()
                                .unwrap_or_else(|e| e.into_inner())
                                .insert(s, entry.clone());
                        }
                        entry
                    }
                    Err(err) => {
                        if is_permission_error(&err) {
                            saw_denied = true;
                        } else if err.raw_os_error() == Some(libc::EBUSY) {
                            saw_busy = true;
                        }
                        continue;
                    }
                },
            };
            let Some(ProbedCaps {
                driver,
                card,
                bus_info,
            }) = probed
            else {
                continue;
            };
            let canon = Path::new(&node_path).to_path_buf();

            let mut id = by_id
                .iter()
                .find(|(target, _)| *target == canon)
                .or_else(|| by_path.iter().find(|(target, _)| *target == canon))
                .map(|(_, name)| name.clone())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| {
                    if !bus_info.is_empty() {
                        bus_info.clone()
                    } else {
                        node_path.clone()
                    }
                });
            if used_ids.iter().any(|existing| existing == &id) {
                id = format!("{id}:video{node_index}");
            }
            used_ids.push(id.clone());

            let name = if !card.is_empty() {
                card.clone()
            } else {
                format!("Camera {node_index}")
            };
            let removable = read_usb_removable(node_index);
            let tier = classify_camera(&driver, &card, &bus_info, removable.as_deref());

            candidates.push(Candidate {
                device: Device { id, name },
                node_path,
                node_index,
                tier,
            });
        }

        sort_candidates(&mut candidates);
        ScanResult {
            candidates,
            saw_denied,
            saw_busy,
        }
    }

    fn best_interval_for(fd: RawFd, pixelformat: u32, width: u32, height: u32) -> (u32, u32) {
        let mut best: Option<(u32, u32, f64)> = None;
        for index in 0..32u32 {
            // SAFETY: V4l2FrmIvalEnum is plain integer fields.
            let mut ival: V4l2FrmIvalEnum = unsafe { std::mem::zeroed() };
            ival.index = index;
            ival.pixel_format = pixelformat;
            ival.width = width;
            ival.height = height;
            if xioctl(fd, VIDIOC_ENUM_FRAMEINTERVALS, &mut ival).is_err() {
                break;
            }
            let pair = match ival.type_ {
                V4L2_FRMIVAL_TYPE_DISCRETE => (ival.data[0], ival.data[1]),
                V4L2_FRMIVAL_TYPE_CONTINUOUS | V4L2_FRMIVAL_TYPE_STEPWISE => {
                    let (min_n, min_d, max_n, max_d) =
                        (ival.data[0], ival.data[1], ival.data[2], ival.data[3]);
                    let target_sec = 1.0 / TARGET_FPS;
                    let min_sec = if min_d > 0 {
                        min_n as f64 / min_d as f64
                    } else {
                        target_sec
                    };
                    let max_sec = if max_d > 0 {
                        max_n as f64 / max_d as f64
                    } else {
                        target_sec
                    };
                    if target_sec < min_sec {
                        (min_n, min_d)
                    } else if target_sec > max_sec {
                        (max_n, max_d)
                    } else {
                        (1, TARGET_FPS as u32)
                    }
                }
                _ => break,
            };
            if pair.0 > 0 && pair.1 > 0 {
                let fps = pair.1 as f64 / pair.0 as f64;
                let dist = (fps - TARGET_FPS).abs();
                if best.is_none_or(|(_, _, bdist)| dist < bdist) {
                    best = Some((pair.0, pair.1, dist));
                }
            }
            if ival.type_ != V4L2_FRMIVAL_TYPE_DISCRETE {
                break;
            }
        }
        best.map(|(n, d, _)| (n, d))
            .unwrap_or((1, TARGET_FPS as u32))
    }

    fn enumerate_modes(fd: RawFd) -> Vec<Mode> {
        let mut modes = Vec::new();
        for fmt_idx in 0..64u32 {
            // SAFETY: V4l2FmtDesc is plain integer/byte fields.
            let mut desc: V4l2FmtDesc = unsafe { std::mem::zeroed() };
            desc.index = fmt_idx;
            desc.type_ = V4L2_BUF_TYPE_VIDEO_CAPTURE;
            if xioctl(fd, VIDIOC_ENUM_FMT, &mut desc).is_err() {
                break;
            }
            if !is_supported_fourcc(desc.pixelformat) {
                continue;
            }
            let mut found_size = false;
            for size_idx in 0..64u32 {
                // SAFETY: V4l2FrmSizeEnum is plain integer fields.
                let mut fsize: V4l2FrmSizeEnum = unsafe { std::mem::zeroed() };
                fsize.index = size_idx;
                fsize.pixel_format = desc.pixelformat;
                if xioctl(fd, VIDIOC_ENUM_FRAMESIZES, &mut fsize).is_err() {
                    break;
                }
                match fsize.type_ {
                    V4L2_FRMSIZE_TYPE_DISCRETE => {
                        let (w, h) = (fsize.data[0], fsize.data[1]);
                        if w > 0 && h > 0 {
                            found_size = true;
                            let (num, den) = best_interval_for(fd, desc.pixelformat, w, h);
                            modes.push(Mode {
                                pixelformat: desc.pixelformat,
                                width: w,
                                height: h,
                                interval_num: num,
                                interval_den: den,
                            });
                        }
                    }
                    V4L2_FRMSIZE_TYPE_CONTINUOUS | V4L2_FRMSIZE_TYPE_STEPWISE => {
                        let w =
                            clamp_step(TARGET_WIDTH, fsize.data[0], fsize.data[1], fsize.data[2]);
                        let h =
                            clamp_step(TARGET_HEIGHT, fsize.data[3], fsize.data[4], fsize.data[5]);
                        if w > 0 && h > 0 {
                            found_size = true;
                            let (num, den) = best_interval_for(fd, desc.pixelformat, w, h);
                            modes.push(Mode {
                                pixelformat: desc.pixelformat,
                                width: w,
                                height: h,
                                interval_num: num,
                                interval_den: den,
                            });
                        }
                        break;
                    }
                    _ => break,
                }
            }
            if !found_size {
                modes.push(Mode {
                    pixelformat: desc.pixelformat,
                    width: TARGET_WIDTH,
                    height: TARGET_HEIGHT,
                    interval_num: 1,
                    interval_den: TARGET_FPS as u32,
                });
            }
        }
        modes
    }

    struct NegotiatedFormat {
        pixelformat: u32,
        width: usize,
        height: usize,
        bytesperline: usize,
    }

    fn negotiate_format(fd: RawFd) -> io::Result<NegotiatedFormat> {
        let mut modes = enumerate_modes(fd);
        if modes.is_empty() {
            for pixelformat in [V4L2_PIX_FMT_MJPEG, V4L2_PIX_FMT_YUYV, V4L2_PIX_FMT_NV12] {
                modes.push(Mode {
                    pixelformat,
                    width: TARGET_WIDTH,
                    height: TARGET_HEIGHT,
                    interval_num: 1,
                    interval_den: TARGET_FPS as u32,
                });
            }
        }
        modes.sort_by_key(|&m| mode_rank(m));

        let mut last_err = io::Error::from_raw_os_error(libc::EINVAL);
        for mode in modes {
            // SAFETY: V4l2Format is plain integer/byte fields.
            let mut fmt: V4l2Format = unsafe { std::mem::zeroed() };
            fmt.type_ = V4L2_BUF_TYPE_VIDEO_CAPTURE;
            fmt.fmt.pix = V4l2PixFormat {
                width: mode.width,
                height: mode.height,
                pixelformat: mode.pixelformat,
                field: V4L2_FIELD_ANY,
                bytesperline: 0,
                sizeimage: 0,
                colorspace: 0,
                priv_: 0,
                flags: 0,
                ycbcr_enc: 0,
                quantization: 0,
                xfer_func: 0,
            };
            if let Err(err) = xioctl(fd, VIDIOC_S_FMT, &mut fmt) {
                if err.raw_os_error() == Some(libc::EBUSY) || is_disconnect_error(&err) {
                    return Err(err);
                }
                last_err = err;
                continue;
            }
            // SAFETY: `type_` is `V4L2_BUF_TYPE_VIDEO_CAPTURE`, so `fmt.pix` is active.
            let pix = unsafe { fmt.fmt.pix };
            if !is_supported_fourcc(pix.pixelformat) || pix.width == 0 || pix.height == 0 {
                continue;
            }
            // Ask for the chosen frame rate (best-effort; not every driver supports S_PARM).
            // SAFETY: V4l2StreamParm is plain integer/byte fields.
            let mut parm: V4l2StreamParm = unsafe { std::mem::zeroed() };
            parm.type_ = V4L2_BUF_TYPE_VIDEO_CAPTURE;
            parm.parm.capture.timeperframe = V4l2Fract {
                numerator: mode.interval_num.max(1),
                denominator: mode.interval_den.max(1),
            };
            let _ = xioctl(fd, VIDIOC_S_PARM, &mut parm);
            return Ok(NegotiatedFormat {
                pixelformat: pix.pixelformat,
                width: pix.width as usize,
                height: pix.height as usize,
                bytesperline: pix.bytesperline as usize,
            });
        }
        Err(last_err)
    }

    struct MappedBuffer {
        ptr: *mut libc::c_void,
        len: usize,
    }

    struct MmapStream {
        fd: OwnedFd,
        buffers: Vec<MappedBuffer>,
        streaming: bool,
    }

    impl MmapStream {
        fn start(fd: OwnedFd) -> io::Result<Self> {
            // SAFETY: plain integer fields.
            let mut req: V4l2RequestBuffers = unsafe { std::mem::zeroed() };
            req.count = 4;
            req.type_ = V4L2_BUF_TYPE_VIDEO_CAPTURE;
            req.memory = V4L2_MEMORY_MMAP;
            xioctl(fd.as_raw_fd(), VIDIOC_REQBUFS, &mut req)?;
            if req.count == 0 {
                return Err(io::Error::from_raw_os_error(libc::ENOMEM));
            }

            let mut stream = Self {
                fd,
                buffers: Vec::with_capacity(req.count as usize),
                streaming: false,
            };
            for index in 0..req.count {
                // SAFETY: plain integer fields.
                let mut buf: V4l2Buffer = unsafe { std::mem::zeroed() };
                buf.type_ = V4L2_BUF_TYPE_VIDEO_CAPTURE;
                buf.memory = V4L2_MEMORY_MMAP;
                buf.index = index;
                xioctl(stream.fd.as_raw_fd(), VIDIOC_QUERYBUF, &mut buf)?;
                // SAFETY: `memory` is `V4L2_MEMORY_MMAP`, so `m.offset` is active.
                let offset = unsafe { buf.m.offset } as libc::off_t;
                let len = buf.length as usize;
                // SAFETY: mapping the kernel-supplied V4L2 buffer offset for `stream.fd`.
                let ptr = unsafe {
                    libc::mmap(
                        std::ptr::null_mut(),
                        len,
                        libc::PROT_READ | libc::PROT_WRITE,
                        libc::MAP_SHARED,
                        stream.fd.as_raw_fd(),
                        offset,
                    )
                };
                if ptr == libc::MAP_FAILED {
                    return Err(io::Error::last_os_error());
                }
                stream.buffers.push(MappedBuffer { ptr, len });
                xioctl(stream.fd.as_raw_fd(), VIDIOC_QBUF, &mut buf)?;
            }

            let mut kind = V4L2_BUF_TYPE_VIDEO_CAPTURE as i32;
            xioctl(stream.fd.as_raw_fd(), VIDIOC_STREAMON, &mut kind)?;
            stream.streaming = true;
            Ok(stream)
        }
    }

    impl Drop for MmapStream {
        fn drop(&mut self) {
            if self.streaming {
                let mut kind = V4L2_BUF_TYPE_VIDEO_CAPTURE as i32;
                let _ = xioctl(self.fd.as_raw_fd(), VIDIOC_STREAMOFF, &mut kind);
            }
            for buf in self.buffers.drain(..) {
                // SAFETY: `buf.ptr` and `buf.len` came from `libc::mmap` in `start`.
                unsafe {
                    libc::munmap(buf.ptr, buf.len);
                }
            }
            // SAFETY: plain integer fields; releasing kernel MMAP buffers before close.
            let mut req: V4l2RequestBuffers = unsafe { std::mem::zeroed() };
            req.count = 0;
            req.type_ = V4L2_BUF_TYPE_VIDEO_CAPTURE;
            req.memory = V4L2_MEMORY_MMAP;
            let _ = xioctl(self.fd.as_raw_fd(), VIDIOC_REQBUFS, &mut req);
        }
    }

    fn make_wake_pipe() -> io::Result<(OwnedFd, OwnedFd)> {
        let mut fds = [-1i32; 2];
        // SAFETY: `fds` is a valid 2-int buffer.
        if unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_NONBLOCK | libc::O_CLOEXEC) } != 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: both descriptors were created by `pipe2`.
        Ok(unsafe { (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1])) })
    }

    /// Maximum time without a decodable frame before treating a stalled or
    /// corrupt stream as failed instead of hanging forever.
    const STALL_LIMIT: std::time::Duration = std::time::Duration::from_secs(10);

    fn capture_loop(
        fd: OwnedFd,
        path: String,
        wake_rx: OwnedFd,
        stop: Arc<AtomicBool>,
        shared: Arc<Shared>,
        started: std::sync::mpsc::SyncSender<bool>,
    ) {
        let format = match negotiate_format(fd.as_raw_fd()) {
            Ok(format) => format,
            Err(err) => {
                report_open_error(&shared, &path, &err);
                let _ = started.send(false);
                return;
            }
        };
        let stream = match MmapStream::start(fd) {
            Ok(stream) => stream,
            Err(err) => {
                report_open_error(&shared, &path, &err);
                let _ = started.send(false);
                return;
            }
        };
        let _ = started.send(true);

        let mut bgra = Vec::new();
        let mut pollfds = [
            libc::pollfd {
                fd: stream.fd.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            },
            libc::pollfd {
                fd: wake_rx.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            },
        ];
        let mut last_good_frame = std::time::Instant::now();

        while !stop.load(Ordering::SeqCst) && !shared.done() {
            pollfds[0].revents = 0;
            pollfds[1].revents = 0;
            // SAFETY: `pollfds` holds 2 valid descriptors.
            let ready = unsafe { libc::poll(pollfds.as_mut_ptr(), 2, 2000) };
            if ready < 0 {
                let err = io::Error::last_os_error();
                if err.raw_os_error() == Some(libc::EINTR) {
                    continue;
                }
                shared.fail(State::Failed, format!("V4L2 poll: {err}"));
                break;
            }
            if stop.load(Ordering::SeqCst)
                || shared.done()
                || (pollfds[1].revents
                    & (libc::POLLIN | libc::POLLHUP | libc::POLLERR | libc::POLLNVAL))
                    != 0
            {
                break;
            }
            if (pollfds[0].revents & (libc::POLLERR | libc::POLLHUP | libc::POLLNVAL)) != 0 {
                shared.native_state(6);
                break;
            }
            if ready == 0 {
                // Probe device presence so a silent USB disconnect never hangs.
                // SAFETY: plain integer/byte fields.
                let mut cap: V4l2Capability = unsafe { std::mem::zeroed() };
                if let Err(err) = xioctl(stream.fd.as_raw_fd(), VIDIOC_QUERYCAP, &mut cap)
                    && is_disconnect_error(&err)
                {
                    shared.native_state(6);
                    break;
                }
                if last_good_frame.elapsed() >= STALL_LIMIT {
                    shared.fail(
                        State::Failed,
                        format!("V4L2 camera ({path}) stopped delivering frames."),
                    );
                    break;
                }
                continue;
            }

            // SAFETY: plain integer fields.
            let mut buf: V4l2Buffer = unsafe { std::mem::zeroed() };
            buf.type_ = V4L2_BUF_TYPE_VIDEO_CAPTURE;
            buf.memory = V4L2_MEMORY_MMAP;
            if let Err(err) = xioctl(stream.fd.as_raw_fd(), VIDIOC_DQBUF, &mut buf) {
                if err.raw_os_error() == Some(libc::EAGAIN) {
                    continue;
                }
                if is_disconnect_error(&err) {
                    shared.native_state(6);
                } else {
                    shared.fail(State::Failed, format!("V4L2 dequeue: {err}"));
                }
                break;
            }

            let idx = buf.index as usize;
            let converted = if (buf.flags & V4L2_BUF_FLAG_ERROR) == 0 && idx < stream.buffers.len()
            {
                let mapped = &stream.buffers[idx];
                let used = (buf.bytesused as usize).min(mapped.len);
                if used > 0 {
                    // SAFETY: dequeued buffer belongs to user space until `VIDIOC_QBUF`.
                    let raw = unsafe { std::slice::from_raw_parts(mapped.ptr.cast::<u8>(), used) };
                    convert_frame(
                        format.pixelformat,
                        raw,
                        format.width,
                        format.height,
                        format.bytesperline,
                        &mut bgra,
                    )
                } else {
                    None
                }
            } else {
                None
            };

            if let Err(err) = xioctl(stream.fd.as_raw_fd(), VIDIOC_QBUF, &mut buf) {
                if is_disconnect_error(&err) {
                    shared.native_state(6);
                } else {
                    shared.fail(State::Failed, format!("V4L2 queue: {err}"));
                }
                break;
            }

            if let Some((w, h)) = converted {
                last_good_frame = std::time::Instant::now();
                if !stop.load(Ordering::SeqCst) && !shared.done() {
                    shared.store_frame(&bgra, w, h, w * 4);
                }
            } else if last_good_frame.elapsed() >= STALL_LIMIT {
                shared.fail(
                    State::Failed,
                    format!("V4L2 camera ({path}) frames could not be decoded."),
                );
                break;
            }
        }
    }

    pub(in super::super) fn devices() -> Vec<Device> {
        scan_candidates(true)
            .candidates
            .into_iter()
            .map(|c| c.device)
            .collect()
    }

    pub(in super::super) fn open(shared: &Arc<Shared>, device: Option<&str>) -> Option<Handle> {
        let scan = scan_candidates(false);
        let Some(chosen) = select_candidate(&scan.candidates, device) else {
            if scan.saw_busy {
                shared.native_state(7);
            } else if scan.saw_denied {
                shared.fail(State::Denied, DENIED_MESSAGE.into());
            } else {
                shared.native_state(3);
            }
            return None;
        };
        let path = chosen.node_path.clone();
        let fd = match open_video_fd(&path) {
            Ok(fd) => fd,
            Err(err) => {
                report_open_error(shared, &path, &err);
                return None;
            }
        };
        let (wake_rx, wake_tx) = match make_wake_pipe() {
            Ok(pair) => pair,
            Err(err) => {
                shared.fail(State::Failed, format!("V4L2 wake pipe: {err}"));
                return None;
            }
        };

        let (started_tx, started_rx) = std::sync::mpsc::sync_channel(1);
        let stop = Arc::new(AtomicBool::new(false));
        let thread_stop = stop.clone();
        let thread_shared = shared.clone();
        let thread = match std::thread::Builder::new()
            .name("hand-camera-v4l2".into())
            .spawn(move || capture_loop(fd, path, wake_rx, thread_stop, thread_shared, started_tx))
        {
            Ok(thread) => thread,
            Err(err) => {
                shared.fail(State::Failed, format!("V4L2 thread: {err}"));
                return None;
            }
        };
        if !started_rx.recv().unwrap_or(false) {
            drop(wake_tx);
            let _ = thread.join();
            return None;
        }
        Some(Handle {
            stop,
            wake_tx: Some(wake_tx),
            thread: Some(thread),
        })
    }

    pub(in super::super) fn close(mut handle: Handle) {
        handle.stop_and_join();
    }
}

#[cfg(target_os = "linux")]
pub(super) use linux::{Handle, close, devices, open};

#[cfg(not(target_os = "linux"))]
#[allow(dead_code)]
pub(super) struct Handle;

#[cfg(not(target_os = "linux"))]
#[allow(dead_code)]
pub(super) fn devices() -> Vec<Device> {
    Vec::new()
}

#[cfg(not(target_os = "linux"))]
#[allow(dead_code)]
pub(super) fn open(shared: &Arc<Shared>, _device: Option<&str>) -> Option<Handle> {
    shared.fail(State::Failed, "V4L2 is Linux-only.".into());
    None
}

#[cfg(not(target_os = "linux"))]
#[allow(dead_code)]
pub(super) fn close(_handle: Handle) {}

#[cfg(test)]
mod tests {
    use super::*;
    use std::mem::{offset_of, size_of};

    #[test]
    fn v4l2_abi_struct_sizes_and_offsets_match_64bit_linux() {
        assert_eq!(size_of::<V4l2Capability>(), 104);
        assert_eq!(size_of::<V4l2FmtDesc>(), 64);
        assert_eq!(size_of::<V4l2FrmSizeEnum>(), 44);
        assert_eq!(size_of::<V4l2FrmIvalEnum>(), 52);
        assert_eq!(size_of::<V4l2PixFormat>(), 48);
        assert_eq!(size_of::<V4l2Format>(), 208);
        assert_eq!(offset_of!(V4l2Format, fmt), 8);
        assert_eq!(size_of::<V4l2StreamParm>(), 204);
        assert_eq!(offset_of!(V4l2StreamParm, parm), 4);
        assert_eq!(size_of::<V4l2RequestBuffers>(), 20);
        assert_eq!(size_of::<V4l2Buffer>(), 88);
        assert_eq!(offset_of!(V4l2Buffer, timestamp), 24);
        assert_eq!(offset_of!(V4l2Buffer, m), 64);
        assert_eq!(VIDIOC_QUERYCAP, 0x8068_5600);
        assert_eq!(VIDIOC_S_FMT, 0xC0D0_5605);
        assert_eq!(VIDIOC_REQBUFS, 0xC014_5608);
        assert_eq!(VIDIOC_DQBUF, 0xC058_5611);
        assert_eq!(VIDIOC_STREAMON, 0x4004_5612);
    }

    #[test]
    fn metadata_nodes_are_filtered_out() {
        // Real UVC video node: VIDEO_CAPTURE | STREAMING | DEVICE_CAPS.
        assert!(is_video_capture_node(
            V4L2_CAP_VIDEO_CAPTURE
                | V4L2_CAP_META_CAPTURE
                | V4L2_CAP_STREAMING
                | V4L2_CAP_DEVICE_CAPS,
            V4L2_CAP_VIDEO_CAPTURE | V4L2_CAP_STREAMING,
        ));
        // Paired UVC metadata node (/dev/video1): device_caps has META_CAPTURE only.
        assert!(!is_video_capture_node(
            V4L2_CAP_VIDEO_CAPTURE
                | V4L2_CAP_META_CAPTURE
                | V4L2_CAP_STREAMING
                | V4L2_CAP_DEVICE_CAPS,
            V4L2_CAP_META_CAPTURE | V4L2_CAP_STREAMING,
        ));
        // Non-streaming node.
        assert!(!is_video_capture_node(
            V4L2_CAP_VIDEO_CAPTURE | V4L2_CAP_DEVICE_CAPS,
            V4L2_CAP_VIDEO_CAPTURE
        ));
    }

    #[test]
    fn virtual_cameras_rank_last_and_are_excluded_from_automatic_choice() {
        assert_eq!(
            classify_camera(
                "v4l2 loopback",
                "OBS Virtual Camera",
                "platform:v4l2loopback-000",
                None
            ),
            Tier::Virtual
        );
        assert_eq!(
            classify_camera(
                "uvcvideo",
                "Integrated Camera",
                "usb-0000:00:14.0-4",
                Some("fixed\n")
            ),
            Tier::BuiltIn
        );
        assert_eq!(
            classify_camera(
                "uvcvideo",
                "Logitech BRIO",
                "usb-0000:00:14.0-2",
                Some("removable\n")
            ),
            Tier::External
        );
        assert_eq!(
            classify_camera("ipu6", "Intel MIPI Camera", "pci:0000:00:05.0", None),
            Tier::BuiltIn
        );

        let mut list = vec![
            Candidate {
                device: Device {
                    id: "obs".into(),
                    name: "OBS".into(),
                },
                node_path: "/dev/video0".into(),
                node_index: 0,
                tier: Tier::Virtual,
            },
            Candidate {
                device: Device {
                    id: "brio".into(),
                    name: "BRIO".into(),
                },
                node_path: "/dev/video2".into(),
                node_index: 2,
                tier: Tier::External,
            },
            Candidate {
                device: Device {
                    id: "builtin".into(),
                    name: "Built-in".into(),
                },
                node_path: "/dev/video4".into(),
                node_index: 4,
                tier: Tier::BuiltIn,
            },
        ];
        sort_candidates(&mut list);
        assert_eq!(
            list.iter()
                .map(|c| c.device.id.as_str())
                .collect::<Vec<_>>(),
            ["builtin", "brio", "obs"]
        );
        // Automatic choice picks built-in first, then external; never virtual while any real camera exists.
        assert_eq!(
            select_candidate(&list, None).map(|c| c.device.id.as_str()),
            Some("builtin")
        );
        assert_eq!(
            select_candidate(&list, Some("gone")).map(|c| c.device.id.as_str()),
            Some("builtin")
        );
        assert_eq!(
            select_candidate(&list[1..], None).map(|c| c.device.id.as_str()),
            Some("brio")
        );
        // Explicit selection of a virtual camera works.
        assert_eq!(
            select_candidate(&list, Some("obs")).map(|c| c.device.id.as_str()),
            Some("obs")
        );
        // Only when no physical camera exists does automatic choice fall back to the virtual camera.
        assert_eq!(
            select_candidate(&list[2..], None).map(|c| c.device.id.as_str()),
            Some("obs")
        );
    }

    #[test]
    fn mode_selection_prefers_30fps_720p_mjpg_over_10fps_yuyv() {
        let slow_yuyv = Mode {
            pixelformat: V4L2_PIX_FMT_YUYV,
            width: 1280,
            height: 720,
            interval_num: 1,
            interval_den: 10,
        };
        let fast_mjpg = Mode {
            pixelformat: V4L2_PIX_FMT_MJPEG,
            width: 1280,
            height: 720,
            interval_num: 1,
            interval_den: 30,
        };
        let fast_vga = Mode {
            pixelformat: V4L2_PIX_FMT_YUYV,
            width: 640,
            height: 480,
            interval_num: 1,
            interval_den: 30,
        };
        assert_eq!(
            pick_best_mode(&[slow_yuyv, fast_vga, fast_mjpg]),
            Some(fast_mjpg)
        );

        // When uncompressed also hits 30 fps at 720p, prefer it over MJPG.
        let fast_nv12 = Mode {
            pixelformat: V4L2_PIX_FMT_NV12,
            width: 1280,
            height: 720,
            interval_num: 1,
            interval_den: 30,
        };
        assert_eq!(pick_best_mode(&[fast_mjpg, fast_nv12]), Some(fast_nv12));
    }

    #[test]
    fn yuy2_converts_top_down_with_row_padding_to_bgra() {
        // 2x2 frame: white (Y=235,U=128,V=128), black (Y=16,U=128,V=128), with 2 bytes row padding.
        let src = [
            235, 128, 16, 128, 99, 99, // row 0 (stride 6)
            16, 128, 235, 128, 88, 88, // row 1
        ];
        let mut out = Vec::new();
        assert!(yuy2_to_bgra(&src, 2, 2, 6, &mut out));
        assert_eq!(
            out,
            [
                255, 255, 255, 255, 0, 0, 0, 255, 0, 0, 0, 255, 255, 255, 255, 255
            ]
        );
        assert!(
            !yuy2_to_bgra(&src[..4], 2, 2, 6, &mut out),
            "short buffer rejected"
        );
    }

    #[test]
    fn nv12_converts_to_bgra() {
        // 2x2 pure red-ish chroma (Y=81, U=90, V=240 -> R~255, G~0, B~0).
        let src = [
            81, 81, 0, // Y row 0 (stride 3)
            81, 81, 0, // Y row 1
            90, 240, 0, // UV row 0
        ];
        let mut out = Vec::new();
        assert!(nv12_to_bgra(&src, 2, 2, 3, &mut out));
        assert_eq!(out.len(), 16);
        for px in out.chunks_exact(4) {
            assert!(
                px[2] > 240 && px[1] < 10 && px[0] < 10 && px[3] == 255,
                "expected red BGRA, got {px:?}"
            );
        }
        assert!(!nv12_to_bgra(&src[..5], 2, 2, 3, &mut out));
    }

    #[test]
    fn mjpeg_decodes_standard_and_dhtless_frames_to_bgra() {
        let img = image::RgbImage::from_fn(8, 8, |_, _| image::Rgb([20, 180, 240]));
        let mut jpeg = Vec::new();
        let mut enc = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 95);
        enc.encode_image(&img).unwrap();

        let mut bgra = Vec::new();
        assert_eq!(mjpeg_to_bgra(&jpeg, &mut bgra), Some((8, 8)));
        assert_eq!(bgra.len(), 8 * 8 * 4);
        // RGB (20, 180, 240) -> BGRA (240, 180, 20, 255).
        assert!(
            bgra[0] > 220 && bgra[1] > 160 && bgra[2] < 40 && bgra[3] == 255,
            "{:?}",
            &bgra[..4]
        );

        // Strip every DHT (0xFF 0xC4) and APP0 (0xFF 0xE0) marker to simulate a bare UVC MJPEG frame.
        let mut bare = vec![jpeg[0], jpeg[1]];
        let mut i = 2;
        while i + 3 < jpeg.len() && jpeg[i] == 0xFF {
            let marker = jpeg[i + 1];
            if marker == 0xDA {
                bare.extend_from_slice(&jpeg[i..]);
                break;
            }
            let len = u16::from_be_bytes([jpeg[i + 2], jpeg[i + 3]]) as usize;
            if marker != 0xC4 && marker != 0xE0 {
                bare.extend_from_slice(&jpeg[i..i + 2 + len]);
            }
            i += 2 + len;
        }
        bgra.clear();
        assert_eq!(mjpeg_to_bgra(&bare, &mut bgra), Some((8, 8)));
        assert!(bgra[0] > 220 && bgra[1] > 160 && bgra[2] < 40 && bgra[3] == 255);
    }

    #[test]
    fn denied_message_names_video_group() {
        assert!(DENIED_MESSAGE.contains("video group"));
        assert!(DENIED_MESSAGE.contains("/dev/video"));
    }

    #[test]
    fn video_index_parses_numeric_suffix_only() {
        assert_eq!(parse_video_index("video0"), Some(0));
        assert_eq!(parse_video_index("video12"), Some(12));
        assert_eq!(parse_video_index("video"), None);
        assert_eq!(parse_video_index("video0a"), None);
    }

    #[test]
    fn stepwise_sizes_and_rgb_bgr_convert_cleanly() {
        assert_eq!(clamp_step(1280, 320, 1920, 16), 1280);
        assert_eq!(clamp_step(1280, 320, 640, 16), 640);
        assert_eq!(clamp_step(1280, 320, 1285, 16), 1280);
        assert_eq!(cstr_field(b"USB Camera \0garbage"), "USB Camera");

        let mut out = Vec::new();
        assert_eq!(
            convert_frame(V4L2_PIX_FMT_RGB24, &[10, 20, 30], 1, 1, 3, &mut out),
            Some((1, 1))
        );
        assert_eq!(out, [30, 20, 10, 255]);
        assert_eq!(
            convert_frame(V4L2_PIX_FMT_BGR24, &[10, 20, 30], 1, 1, 3, &mut out),
            Some((1, 1))
        );
        assert_eq!(out, [10, 20, 30, 255]);
        assert_eq!(
            convert_frame(fourcc(b'G', b'R', b'E', b'Y'), &[0; 4], 2, 2, 2, &mut out),
            None
        );
    }
}
