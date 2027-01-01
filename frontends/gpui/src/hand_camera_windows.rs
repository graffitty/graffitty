//! Media Foundation camera capture. All source and reader calls stay on one
//! MTA thread. The async callback only sends owned bytes, never a COM pointer
//! or a reference to the tracker. One outstanding read bounds frame buffering.
use super::{Device, Shared, State};
use std::{
    sync::{
        Arc, Mutex,
        mpsc::{self, Receiver, Sender},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Devices::{DeviceAndDriverInstallation::*, Properties::*},
        Foundation::{
            E_ACCESSDENIED, E_FAIL, E_INVALIDARG, ERROR_ACCESS_DISABLED_BY_POLICY, ERROR_BUSY,
            ERROR_DEVICE_NOT_CONNECTED, ERROR_SHARING_VIOLATION,
        },
        Media::MediaFoundation::*,
        System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoTaskMemFree, CoUninitialize},
    },
    core::{GUID, HRESULT, Interface, PCWSTR, Ref, Result, implement},
};

const VIDEO: u32 = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;

struct Runtime;
impl Runtime {
    fn start(flags: u32) -> Result<Self> {
        // SAFETY: paired on this thread, including S_FALSE and startup failure.
        unsafe {
            CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
            if let Err(e) = MFStartup(MF_VERSION, flags) {
                CoUninitialize();
                return Err(e);
            }
        }
        Ok(Self)
    }
}
impl Drop for Runtime {
    fn drop(&mut self) {
        unsafe {
            let _ = MFShutdown();
            CoUninitialize();
        }
    }
}

fn attributes() -> Result<IMFAttributes> {
    let mut value = None;
    unsafe { MFCreateAttributes(&mut value, 2)? };
    value.ok_or_else(|| E_FAIL.into())
}

fn text(item: &IMFActivate, key: &GUID) -> Result<String> {
    let len = unsafe { item.GetStringLength(key)? } as usize;
    let mut buf = vec![0; len + 1];
    unsafe { item.GetString(key, &mut buf, None)? };
    Ok(String::from_utf16_lossy(&buf[..len]))
}

// Integrated devices belong to the machine's own device container. Use the
// PnP property rather than assuming a USB connection means an external lens.
fn integrated(link: &str) -> bool {
    let link: Vec<_> = link.encode_utf16().chain([0]).collect();
    let mut id = [0u16; 256];
    let mut size = std::mem::size_of_val(&id) as u32;
    let mut kind = DEVPROPTYPE::default();
    let mut node = 0;
    let mut local = 0u8;
    // SAFETY: both property calls receive the byte capacity of the output.
    unsafe {
        if CM_Get_Device_Interface_PropertyW(
            PCWSTR(link.as_ptr()),
            &DEVPKEY_Device_InstanceId,
            &mut kind,
            Some(id.as_mut_ptr().cast()),
            &mut size,
            0,
        ) != CR_SUCCESS
            || kind != DEVPROP_TYPE_STRING
            || !id.contains(&0)
            || CM_Locate_DevNodeW(&mut node, PCWSTR(id.as_ptr()), CM_LOCATE_DEVNODE_NORMAL)
                != CR_SUCCESS
        {
            return false;
        }
        size = 1;
        CM_Get_DevNode_PropertyW(
            node,
            &DEVPKEY_Device_InLocalMachineContainer,
            &mut kind,
            Some(&mut local),
            &mut size,
            0,
        ) == CR_SUCCESS
            && kind == DEVPROP_TYPE_BOOLEAN
            && local != 0
    }
}

fn priority(name: &str, hardware: bool, local: bool) -> u8 {
    let name = name.to_lowercase();
    if !hardware
        || ["virtual", "obs camera", "manycam", "snap camera"]
            .iter()
            .any(|s| name.contains(s))
    {
        2
    } else if local
        || ["integrated", "built-in", "built in"]
            .iter()
            .any(|s| name.contains(s))
    {
        0
    } else {
        1
    }
}

fn enumerate() -> Result<Vec<(Device, IMFActivate)>> {
    let attrs = attributes()?;
    let mut array = std::ptr::null_mut();
    let mut count = 0;
    // SAFETY: MF allocates count owned activations. Take each reference
    // exactly once before releasing the array with the COM task allocator.
    let items = unsafe {
        attrs.SetGUID(
            &MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE,
            &MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_GUID,
        )?;
        MFEnumDeviceSources(&attrs, &mut array, &mut count)?;
        let mut items = Vec::new();
        if !array.is_null() {
            for item in std::slice::from_raw_parts_mut(array, count as usize) {
                items.extend(item.take());
            }
            CoTaskMemFree(Some(array.cast()));
        }
        items
    };
    let mut devices = Vec::new();
    for item in items {
        let Ok(id) = text(
            &item,
            &MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_SYMBOLIC_LINK,
        ) else {
            continue;
        };
        let Ok(name) = text(&item, &MF_DEVSOURCE_ATTRIBUTE_FRIENDLY_NAME) else {
            continue;
        };
        let hw = unsafe { item.GetUINT32(&MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_HW_SOURCE) }
            .unwrap_or(0)
            != 0;
        devices.push((
            priority(&name, hw, hw && integrated(&id)),
            Device { id, name },
            item,
        ));
    }
    devices.sort_by_key(|d| d.0);
    Ok(devices
        .into_iter()
        .map(|(_, device, item)| (device, item))
        .collect())
}

pub(super) fn devices() -> Vec<Device> {
    // GPUI may dispatch this poll on a thread already initialized as STA.
    // Keep the MTA and all activation objects on a thread we own.
    thread::Builder::new()
        .name("hand-camera-list".into())
        .spawn(|| {
            let Ok(_runtime) = Runtime::start(MFSTARTUP_LITE) else {
                return Vec::new();
            };
            enumerate()
                .unwrap_or_default()
                .into_iter()
                .map(|(d, _)| d)
                .collect()
        })
        .ok()
        .and_then(|worker| worker.join().ok())
        .unwrap_or_default()
}

fn split(pair: u64) -> (u32, u32) {
    ((pair >> 32) as u32, pair as u32)
}

fn score((w, h): (u32, u32), (n, d): (u32, u32)) -> (bool, u32, u64) {
    let rate = (n as u64 * 1000).checked_div(d as u64).unwrap_or(0);
    // Prefer at least 24 fps for tracking before comparing resolution.
    (
        rate < 24_000,
        w.abs_diff(1280).saturating_add(h.abs_diff(720)),
        rate.abs_diff(30_000),
    )
}

#[derive(Clone, Copy)]
struct Layout {
    width: usize,
    height: usize,
    stride: i32,
}

fn configure(reader: &IMFSourceReader) -> Result<Layout> {
    let mut choices = Vec::new();
    // SAFETY: media types are used on the reader's own MTA thread.
    unsafe {
        for i in 0.. {
            let ty = match reader.GetNativeMediaType(VIDEO, i) {
                Ok(ty) => ty,
                Err(e) if e.code() == MF_E_NO_MORE_TYPES => break,
                Err(e) => return Err(e),
            };
            let Ok(size) = ty.GetUINT64(&MF_MT_FRAME_SIZE) else {
                continue;
            };
            let rate = ty.GetUINT64(&MF_MT_FRAME_RATE).unwrap_or(0);
            choices.push((score(split(size), split(rate)), ty));
        }
        choices.sort_by_key(|(key, _)| *key);
        // Source Reader selects the MJPG decoder and YUY2/NV12 color converter.
        let rgb = MFCreateMediaType()?;
        rgb.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
        rgb.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_RGB32)?;
        let extended: IMFSourceReaderEx = reader.cast()?;
        for (_, native) in choices {
            if extended.SetNativeMediaType(VIDEO, &native).is_err()
                || reader.SetCurrentMediaType(VIDEO, None, &rgb).is_err()
            {
                continue;
            }
            if let Ok(layout) = output_layout(reader) {
                return Ok(layout);
            }
        }
    }
    Err(E_FAIL.into())
}

fn output_layout(reader: &IMFSourceReader) -> Result<Layout> {
    unsafe {
        let actual = reader.GetCurrentMediaType(VIDEO)?;
        let (w, h) = split(actual.GetUINT64(&MF_MT_FRAME_SIZE)?);
        if actual.GetGUID(&MF_MT_SUBTYPE)? != MFVideoFormat_RGB32
            || w == 0
            || h == 0
            || w > 8192
            || h > 8192
        {
            return Err(E_INVALIDARG.into());
        }
        let stride = match actual.GetUINT32(&MF_MT_DEFAULT_STRIDE) {
            Ok(s) => s as i32,
            Err(_) => MFGetStrideForBitmapInfoHeader(MFVideoFormat_RGB32.data1, w)?,
        };
        Ok(Layout {
            width: w as usize,
            height: h as usize,
            stride,
        })
    }
}

struct Frame {
    pixels: Vec<u8>,
    width: usize,
    height: usize,
}

impl Layout {
    // SAFETY: the caller holds a read lock covering this buffer. Only copy
    // visible pixels, since row padding need not be initialized.
    unsafe fn copy(self, base: *const u8, len: u32, top: *const u8, pitch: i32) -> Result<Frame> {
        let row = self.width * 4;
        if base.is_null() || (pitch.unsigned_abs() as usize) < row {
            return Err(E_INVALIDARG.into());
        }
        let start = top.addr().checked_sub(base.addr()).ok_or(E_INVALIDARG)?;
        if row * self.height > len as usize {
            return Err(E_INVALIDARG.into());
        }
        let mut pixels = Vec::with_capacity(row * self.height);
        for y in 0..self.height {
            let offset = start
                .checked_add_signed(y as isize * pitch as isize)
                .ok_or(E_INVALIDARG)?;
            if offset > len as usize - row {
                return Err(E_INVALIDARG.into());
            }
            pixels.extend_from_slice(unsafe { std::slice::from_raw_parts(base.add(offset), row) });
        }
        Ok(Frame {
            pixels,
            width: self.width,
            height: self.height,
        })
    }

    fn frame(self, sample: &IMFSample) -> Result<Frame> {
        let (mut base, mut len) = (std::ptr::null_mut(), 0);
        // SAFETY: every successful lock is paired with an unlock before
        // returning the copy or propagating a malformed-buffer error.
        unsafe {
            let buffer = sample.ConvertToContiguousBuffer()?;
            if let Ok(surface) = buffer.cast::<IMF2DBuffer2>() {
                let (mut top, mut pitch) = (std::ptr::null_mut(), 0);
                surface.Lock2DSize(
                    MF2DBuffer_LockFlags_Read,
                    &mut top,
                    &mut pitch,
                    &mut base,
                    &mut len,
                )?;
                let frame = self.copy(base, len, top, pitch);
                surface.Unlock2D()?;
                frame
            } else {
                buffer.Lock(&mut base, None, Some(&mut len))?;
                let top = if self.stride < 0 {
                    base.wrapping_add((self.height - 1) * self.stride.unsigned_abs() as usize)
                } else {
                    base
                };
                let frame = self.copy(base, len, top, self.stride);
                buffer.Unlock()?;
                frame
            }
        }
    }
}

enum Event {
    Stop,
    FormatChanged,
    Read(Result<Option<Frame>>),
}

#[implement(IMFSourceReaderCallback)]
struct Callback {
    tx: Sender<Event>,
    layout: Arc<Mutex<Option<Layout>>>,
}

impl IMFSourceReaderCallback_Impl for Callback_Impl {
    fn OnReadSample(
        &self,
        status: HRESULT,
        _: u32,
        flags: u32,
        _: i64,
        sample: Ref<IMFSample>,
    ) -> Result<()> {
        let result = status.ok().and_then(|_| {
            if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
                return Err(MF_E_VIDEO_RECORDING_DEVICE_INVALIDATED.into());
            }
            if flags & MF_SOURCE_READERF_ERROR.0 as u32 != 0 {
                return Err(E_FAIL.into());
            }
            if flags & MF_SOURCE_READERF_CURRENTMEDIATYPECHANGED.0 as u32 != 0 {
                // Discard this sample until the worker has queried the new stride.
                return Ok(Event::FormatChanged);
            }
            let layout = self.layout.lock().map_err(|_| E_FAIL)?.ok_or(E_FAIL)?;
            Ok(Event::Read(
                sample.as_ref().map(|s| layout.frame(s)).transpose(),
            ))
        });
        let _ = self.tx.send(result.unwrap_or_else(|e| Event::Read(Err(e))));
        Ok(())
    }
    fn OnFlush(&self, _: u32) -> Result<()> {
        Ok(())
    }
    fn OnEvent(&self, _: u32, event: Ref<IMFMediaEvent>) -> Result<()> {
        if let Some(event) = event.as_ref() {
            if let Err(e) = unsafe { event.GetStatus() }.and_then(|status| status.ok()) {
                let _ = self.tx.send(Event::Read(Err(e)));
            }
        }
        Ok(())
    }
}

fn read(
    source: &IMFMediaSource,
    shared: &Shared,
    tx: Sender<Event>,
    rx: Receiver<Event>,
) -> Result<()> {
    let layout = Arc::new(Mutex::new(None));
    let callback: IMFSourceReaderCallback = Callback {
        tx,
        layout: layout.clone(),
    }
    .into();
    let attrs = attributes()?;
    let reader = unsafe {
        attrs.SetUnknown(&MF_SOURCE_READER_ASYNC_CALLBACK, &callback)?;
        attrs.SetUINT32(&MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING, 1)?;
        MFCreateSourceReaderFromMediaSource(source, &attrs)?
    };
    let initial = configure(&reader)?;
    *layout.lock().map_err(|_| E_FAIL)? = Some(initial);
    let mut last = Instant::now();
    while !shared.done() {
        // Async reads allow Stop to wake us even if a camera stalls on unplug.
        if last.elapsed() >= Duration::from_secs(10) {
            return Err(MF_E_VIDEO_RECORDING_DEVICE_INVALIDATED.into());
        }
        unsafe { reader.ReadSample(VIDEO, 0, None, None, None, None)? };
        match rx.recv_timeout(Duration::from_secs(10).saturating_sub(last.elapsed())) {
            Ok(Event::Stop) => break,
            Ok(Event::FormatChanged) => {
                let changed = output_layout(&reader)?;
                *layout.lock().map_err(|_| E_FAIL)? = Some(changed);
            }
            Ok(Event::Read(result)) => {
                if let Some(frame) = result? {
                    if !shared.store_frame(
                        &frame.pixels,
                        frame.width,
                        frame.height,
                        frame.width * 4,
                    ) {
                        return Err(E_INVALIDARG.into());
                    }
                    last = Instant::now();
                }
            }
            Err(_) => return Err(MF_E_VIDEO_RECORDING_DEVICE_INVALIDATED.into()),
        }
    }
    unsafe { reader.Flush(VIDEO) }
}

fn capture(
    shared: &Shared,
    device: Option<&str>,
    tx: Sender<Event>,
    rx: Receiver<Event>,
) -> Result<()> {
    let _runtime = Runtime::start(MFSTARTUP_FULL)?;
    let devices = enumerate()?;
    let (_, activation) = devices
        .iter()
        .find(|(d, _)| Some(d.id.as_str()) == device)
        .or_else(|| devices.first())
        .ok_or(MF_E_NO_CAPTURE_DEVICES_AVAILABLE)?;
    let source: IMFMediaSource = unsafe { activation.ActivateObject()? };
    let result = read(&source, shared, tx, rx);
    unsafe {
        let _ = activation.ShutdownObject();
    }
    result
}

pub(super) struct Handle {
    stop: Sender<Event>,
    worker: JoinHandle<()>,
}

pub(super) fn open(shared: &Arc<Shared>, device: Option<&str>) -> Option<Handle> {
    let shared = shared.clone();
    let device = device.map(str::to_owned);
    let (stop, rx) = mpsc::channel();
    let tx = stop.clone();
    let worker = thread::Builder::new()
        .name("hand-camera".into())
        .spawn(move || {
            if let Err(e) = capture(&shared, device.as_deref(), tx, rx) {
                if shared.done() {
                    return;
                }
                match e.code() {
                    E_ACCESSDENIED => shared.native_state(2),
                    code if code == ERROR_ACCESS_DISABLED_BY_POLICY.to_hresult() => {
                        shared.native_state(2)
                    }
                    code if code == ERROR_DEVICE_NOT_CONNECTED.to_hresult() => {
                        shared.native_state(6)
                    }
                    MF_E_NO_CAPTURE_DEVICES_AVAILABLE => shared.native_state(3),
                    MF_E_VIDEO_RECORDING_DEVICE_INVALIDATED => shared.native_state(6),
                    MF_E_VIDEO_RECORDING_DEVICE_PREEMPTED | MF_E_HW_MFT_FAILED_START_STREAMING => {
                        shared.native_state(7)
                    }
                    code if code == ERROR_SHARING_VIOLATION.to_hresult()
                        || code == ERROR_BUSY.to_hresult() =>
                    {
                        shared.native_state(7)
                    }
                    _ => shared.fail(State::Failed, format!("Media Foundation: {e}")),
                }
            }
        })
        .ok()?;
    Some(Handle { stop, worker })
}

pub(super) fn close(handle: Handle) {
    let _ = handle.stop.send(Event::Stop);
    let _ = handle.worker.join();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prefers_integrated_hardware_and_720p30() {
        assert!(priority("Camera", true, true) < priority("USB", true, false));
        assert!(priority("USB", true, false) < priority("OBS Virtual Camera", true, true));
        assert_eq!(priority("Camera", false, true), 2);
        assert!(score((1280, 720), (30000, 1001)) < score((1280, 720), (60, 1)));
        assert!(score((1280, 720), (30, 1)) < score((1920, 1080), (30, 1)));
    }

    #[test]
    fn prefers_tracking_frame_rates_before_resolution() {
        let vga = score((640, 480), (30, 1));
        assert!(vga < score((1280, 720), (10, 1)));
        assert!(vga < score((1280, 720), (24_000, 1001)));
        assert!(score((1280, 720), (24, 1)) < vga);
    }

    #[test]
    fn padded_rows_in_both_directions_and_short_input() {
        let layout = Layout {
            width: 1,
            height: 2,
            stride: 8,
        };
        let bytes = [1u8, 2, 3, 4, 0, 0, 0, 0, 5, 6, 7, 8];
        let base = bytes.as_ptr();
        unsafe {
            assert_eq!(
                layout.copy(base, 12, base, 8).unwrap().pixels,
                [1, 2, 3, 4, 5, 6, 7, 8]
            );
            assert_eq!(
                layout.copy(base, 12, base.add(8), -8).unwrap().pixels,
                [5, 6, 7, 8, 1, 2, 3, 4]
            );
            assert!(layout.copy(base, 11, base, 8).is_err());
            assert!(layout.copy(base, 12, base, -8).is_err());
        }
    }
}
