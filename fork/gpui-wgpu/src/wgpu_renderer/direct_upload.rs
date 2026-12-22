//! Graffitty: on macOS unified-memory GPUs, write scene instances straight
//! into mapped storage buffers (`MAPPABLE_PRIMARY_BUFFERS`), like native
//! Metal's pooled instance buffers, instead of wgpu staging + copy.
//!
//! On by default only for Metal on an integrated (unified-memory) GPU.
//! Other targets never request the feature, so the ring stays off and every
//! upload uses staging. Bench builds (`render-counts`) can force staging with
//! `GPUI_WGPU_DIRECT_UPLOAD=0` for paired A/B runs.
//!
//! Direct slots keep their own cursor: the staging instance buffer's offsets
//! and capacity never change, so any upload can fall back to it, even
//! mid-submission.
//!
//! Slot lifetime: mapped and free → open (written this submission) →
//! unmapped at `Captures::submit` → `map_async` after it → free again.
//! A slot is only written while mapped, so the GPU never reads a slot
//! the CPU is writing.
//!
//! Failure: a slot that cannot be mapped or written turns the ring off for
//! this device. Open slots still leave with their submission; the rest are
//! dropped after it, and staging takes every later upload.

use super::{
    Clock, InstanceArray, InstanceBinding, Profile, WgpuRendererCore, profile::profile,
};
use smallvec::SmallVec;
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};

pub(super) const IN_FLIGHT: u8 = 0;
pub(super) const FREE: u8 = 1;
pub(super) const FAILED: u8 = 2;

/// Bench builds may force staging with `GPUI_WGPU_DIRECT_UPLOAD=0`.
fn allowed() -> bool {
    #[cfg(feature = "render-counts")]
    {
        static ALLOWED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        *ALLOWED.get_or_init(|| !std::env::var("GPUI_WGPU_DIRECT_UPLOAD").is_ok_and(|value| value == "0"))
    }
    #[cfg(not(feature = "render-counts"))]
    true
}

/// Whether the device should be created with `MAPPABLE_PRIMARY_BUFFERS`:
/// Metal on macOS with unified memory (wgpu reports it as integrated).
pub(crate) fn supported(adapter: &wgpu::Adapter) -> bool {
    if !cfg!(target_os = "macos") {
        return false;
    }
    let info = adapter.get_info();
    info.backend == wgpu::Backend::Metal
        && info.device_type == wgpu::DeviceType::IntegratedGpu
        && adapter.features().contains(wgpu::Features::MAPPABLE_PRIMARY_BUFFERS)
}

/// Whether this renderer uploads directly.
pub(super) fn available(adapter: &wgpu::Adapter, device: &wgpu::Device, uses_texture_instances: bool) -> bool {
    !uses_texture_instances
        && supported(adapter)
        && device.features().contains(wgpu::Features::MAPPABLE_PRIMARY_BUFFERS)
        && allowed()
}

pub(super) struct Slot {
    pub(super) buffer: wgpu::Buffer,
    bind_group: wgpu::BindGroup,
    pub(super) capacity: u64,
    /// `IN_FLIGHT`, `FREE` (mapped) or `FAILED`; set by the map callback.
    pub(super) state: Arc<AtomicU8>,
    /// Written in the open submission; unmapped at its submit.
    pub(super) open: bool,
}

impl Slot {
    fn state(&self) -> u8 {
        self.state.load(Ordering::Acquire)
    }
}

pub(super) type Closed = SmallVec<[(wgpu::Buffer, Arc<AtomicU8>); 3]>;

pub(super) struct DirectRing {
    pub(super) enabled: bool,
    pub(super) slots: Vec<Slot>,
    /// Open slot taking the next upload, and its write cursor.
    active: Option<usize>,
    cursor: u64,
    /// Smallest slot; tests lower it to force several slots per submission.
    pub(super) slot_bytes: u64,
}

impl Default for DirectRing {
    fn default() -> Self {
        Self::new(false)
    }
}

impl DirectRing {
    pub(super) const MAX_SLOTS: usize = 3;
    /// Per-slot cap, so the ring never holds more than 3 x 4 MiB.
    pub(super) const MAX_SLOT_BYTES: u64 = 4 << 20;
    pub(super) const SLOT_BYTES: u64 = 256 << 10;

    pub(super) fn new(enabled: bool) -> Self {
        Self { enabled, slots: Vec::new(), active: None, cursor: 0, slot_bytes: Self::SLOT_BYTES }
    }

    pub(super) fn has_open(&self) -> bool {
        self.active.is_some()
    }

    /// Before `queue.submit`: unmaps the open slots. Call [`Self::reopen`] after it.
    pub(super) fn close(&mut self) -> Closed {
        self.active = None;
        self.cursor = 0;
        let mut closed = SmallVec::new();
        for slot in self.slots.iter_mut().filter(|slot| slot.open) {
            slot.open = false;
            slot.state.store(IN_FLIGHT, Ordering::Release);
            slot.buffer.unmap();
            closed.push((slot.buffer.clone(), slot.state.clone()));
        }
        closed
    }

    /// After `queue.submit`: maps the closed slots again once the GPU is
    /// done, or drops every slot once the ring is off.
    pub(super) fn reopen(&mut self, closed: Closed) {
        if !self.enabled {
            self.clear();
            return;
        }
        for (buffer, state) in closed {
            buffer.slice(..).map_async(wgpu::MapMode::Write, move |result| {
                state.store(if result.is_ok() { FREE } else { FAILED }, Ordering::Release);
            });
        }
    }

    /// Drops every slot (memory trim, surface release, GPU errors). Call
    /// with none open; the GPU keeps submitted buffers alive.
    pub(super) fn clear(&mut self) {
        debug_assert!(!self.has_open());
        self.slots.clear();
    }

    /// Staging takes every later upload on this device.
    fn disable(&mut self) {
        log::warn!("direct instance uploads failed; using staging uploads");
        self.enabled = false;
    }

    /// A free slot of at least `need` bytes, opened for this submission.
    fn take(&mut self, device: &wgpu::Device, layout: &wgpu::BindGroupLayout, need: u64) -> Option<usize> {
        let fits = |slot: &Slot| !slot.open && slot.capacity >= need && slot.state() == FREE;
        let mut found = self.slots.iter().position(fits);
        if found.is_none() {
            // Map callbacks run during submit or poll.
            let _ = device.poll(wgpu::PollType::Poll);
            found = self.slots.iter().position(fits);
        }
        // Mapping fails only on a lost or broken device.
        if self.slots.iter().any(|slot| slot.state() == FAILED) {
            self.disable();
            return None;
        }
        let index = match found {
            Some(index) => index,
            None => {
                let capacity = need.max(self.slot_bytes).next_power_of_two();
                if capacity > Self::MAX_SLOT_BYTES {
                    return None;
                }
                // Indices of open slots must not move until submit.
                if !self.has_open() && self.slots.len() >= Self::MAX_SLOTS {
                    let free = self.slots.iter().position(|slot| slot.state() == FREE)?;
                    self.slots.remove(free);
                }
                if self.slots.len() >= Self::MAX_SLOTS {
                    return None;
                }
                let buffer = device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("direct_instances"),
                    size: capacity,
                    usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::MAP_WRITE,
                    mapped_at_creation: true,
                });
                let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("direct_instances"),
                    layout,
                    entries: &[wgpu::BindGroupEntry { binding: 0, resource: buffer.as_entire_binding() }],
                });
                // Not a render count: slots are pooled, not made per frame.
                let state = Arc::new(AtomicU8::new(FREE));
                self.slots.push(Slot { buffer, bind_group, capacity, state, open: false });
                self.slots.len() - 1
            }
        };
        self.slots[index].open = true;
        Some(index)
    }
}

impl WgpuRendererCore {
    /// Writes `arrays` into an open direct slot. `None` means use the
    /// staging buffer: off, empty, too large, no free slot, or failed.
    pub(super) fn direct_upload<const N: usize>(
        &self,
        arrays: [InstanceArray<'_>; N],
    ) -> Option<[InstanceBinding; N]> {
        if self.uses_texture_instances {
            return None;
        }
        let resources = &self.resources;
        let mut ring = resources.captures.direct.borrow_mut();
        if !ring.enabled {
            return None;
        }
        // Mapped ranges start at MAP_ALIGNMENT; records at multiples of their stride.
        let layout = |start: u64| {
            let mut end = start;
            let offsets = arrays.map(|array| array.reserve(&mut end, wgpu::MAP_ALIGNMENT));
            (offsets, end)
        };
        let (_, need) = layout(0);
        // Staging reports scenes above the device maximum.
        if need == 0 || need > self.max_instance_data_size {
            return None;
        }
        let current = ring.active.and_then(|index| {
            let (offsets, end) = layout(ring.cursor);
            (end <= ring.slots[index].capacity).then_some((index, ring.cursor, offsets, end))
        });
        let reused = current.is_some();
        let (index, start, offsets, end) = match current {
            Some(found) => found,
            None => {
                let index = ring.take(&resources.device, &resources.bind_group_layouts.instances, need)?;
                let (offsets, end) = layout(0);
                (index, 0, offsets, end)
            }
        };
        let write = Clock::start();
        let mapped = ring.slots[index].buffer.slice(start..end).get_mapped_range_mut();
        let mut view = match mapped {
            Ok(view) => view,
            Err(_) => {
                // A slot taken just now leaves the submission, so `close`
                // skips it; a reused one still holds earlier uploads.
                if !reused {
                    ring.slots[index].open = false;
                    ring.slots[index].state.store(FAILED, Ordering::Release);
                }
                ring.disable();
                return None;
            }
        };
        let slot = &ring.slots[index];
        for (array, offset) in arrays.iter().zip(offsets) {
            if !array.bytes.is_empty() {
                let from = (offset - start) as usize;
                view.slice(from..from + array.bytes.len()).copy_from_slice(array.bytes);
            }
        }
        drop(view);
        write.stop(Profile::WriteNanos);
        profile(Profile::UploadBytes, end - start);
        profile(Profile::DirectUploads, 1);
        let bind_group = slot.bind_group.clone();
        ring.active = Some(index);
        ring.cursor = end;
        Some(std::array::from_fn(|i| InstanceBinding {
            bind_group: bind_group.clone(),
            // Slots are at most MAX_SLOT_BYTES, far below u32::MAX records.
            first_instance: (offsets[i] / arrays[i].stride) as u32,
        }))
    }
}
