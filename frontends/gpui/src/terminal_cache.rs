//! Retain terminal ink and patch small row changes on the render queue. The world filter, clip, and camera still run every frame.
use super::*;
use graffitty_protocol::Frame;
use graffitty_terminal_core::screen::Decorations;
use std::{ops::Range, rc::Weak};

#[derive(Clone)]
pub(super) struct Ink {
    pub frame: Weak<Frame>,
    pub fonts: Weak<terminal_fonts::FontSet>,
    pub decorations: Option<Weak<Decorations>>,
    pub metrics: ([f32; 2], Option<f32>, f32),
    pub look: terminal::Look,
    pub focused: bool,
}

impl Ink {
    fn matches(&self, other: &Self) -> bool {
        self.frame.ptr_eq(&other.frame)
            && self.fonts.ptr_eq(&other.fonts)
            && self.metrics == other.metrics
            && self.look == other.look
            && self.focused == other.focused
            && match (&self.decorations, &other.decorations) {
                (Some(a), Some(b)) => a.ptr_eq(b),
                (None, None) => true,
                _ => false,
            }
    }
}

struct Entry {
    ink: Ink,
    window: WindowId,
    density: f32,
    backing: f32,
    extent: [u64; 2],
    texture: LayerTexture,
    dirty: Option<Range<usize>>,
    /// Names `texture`'s contents. Every capture or patch takes a new one, so
    /// a spare's trail never matches a front it did not come from.
    generation: u64,
}

/// A spare that is its entry's front except in `rows` (device pixels): the
/// front is the spare plus the last patch's strip.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(native_metal, allow(dead_code))]
struct Trail {
    front: u64,
    rows: Range<u64>,
}

/// Where a patch of a front that a drawn frame still holds goes: the reusable
/// spare, or `fresh`. Also returns whether the whole front must be copied in
/// before the strip. A spare trailing this `front` by rows the strip covers
/// needs only the strip.
#[cfg_attr(native_metal, allow(dead_code))]
fn patch_destination<T>(
    spare: Option<(T, Option<Trail>)>,
    front: u64,
    strip: &Range<u64>,
    fresh: impl FnOnce() -> T,
) -> (T, bool) {
    match spare {
        Some((texture, trail)) => {
            let covered = trail.is_some_and(|t| {
                t.front == front && strip.start <= t.rows.start && t.rows.end <= strip.end
            });
            (texture, !covered)
        }
        None => (fresh(), true),
    }
}

fn next_generation() -> u64 {
    GENERATION.with(|n| {
        n.set(n.get() + 1);
        n.get()
    })
}
// The most recently used suffix belongs to this draw. Evicting any of it
// makes a sequential pass over an oversized workspace miss on every frame.
struct Layers<T> {
    entries: std::collections::VecDeque<(T, u64)>,
    pixels: u64,
    limit: u64,
    protected: usize,
}

impl<T> Default for Layers<T> {
    fn default() -> Self {
        Self {
            entries: Default::default(),
            pixels: 0,
            limit: PIXELS,
            protected: 0,
        }
    }
}

/// Cached ink across all panes. Phones and tablets share memory with the
/// app, so they keep about two full-screen terminals; the rest paint directly.
const fn budget(mobile: bool) -> u64 {
    if mobile { 8_000_000 } else { 32 * 1024 * 1024 }
}
const PIXELS: u64 = budget(cfg!(any(target_os = "ios", target_os = "android")));
const MAX_LAYERS: usize = 256;
/// Larger terminals paint directly instead of allocating a layer.
const LAYER_PIXELS: u64 = 4_000_000;
/// Experimental Android ink: retained only while the camera moves and
/// released once navigation idles.
pub(super) const NAVIGATION_ONLY: bool = cfg!(target_os = "android");
/// Phones and tablets count `SPARE` in the budget, so the cache never owns
/// more than [`PIXELS`]. Desktops keep it outside their larger budget.
/// Native Metal recycles no spare.
#[cfg_attr(native_metal, allow(dead_code))]
const COUNT_SPARE: bool = cfg!(any(target_os = "ios", target_os = "android"));
/// A longer side paints directly. Android stays within GPUs limited to 4096.
const MAX_SIDE: u64 = if NAVIGATION_ONLY { 4096 } else { 8189 };
/// Navigation that stops and restarts within this reuses its layers.
#[cfg(any(test, target_os = "android"))]
const IDLE_RELEASE: std::time::Duration = std::time::Duration::from_millis(1500);
/// After a memory warning, phones and tablets paint directly for this long
/// instead of recapturing what the warning just released. Direct paint is
/// Android's default and what an inactive iOS window already does.
#[cfg(any(test, target_os = "android", target_os = "ios"))]
const PRESSURE_HOLD: std::time::Duration = std::time::Duration::from_secs(10);

impl<T> Layers<T> {
    fn retain(&mut self, mut keep: impl FnMut(&T) -> bool) {
        self.entries.retain(|(item, cost)| {
            if keep(item) {
                return true;
            }
            self.pixels -= cost;
            false
        });
        self.protected = 0;
    }

    fn find(&mut self, matches: impl Fn(&T) -> bool) -> Option<&mut T> {
        let pos = self.entries.iter().position(|(entry, _)| matches(entry))?;
        if pos < self.entries.len() - self.protected {
            self.protected += 1;
        }
        let entry = self.entries.remove(pos)?;
        self.entries.push_back(entry);
        Some(&mut self.entries.back_mut()?.0)
    }

    fn reserve(&mut self, cost: u64) -> bool {
        while self.pixels + cost > self.limit || self.entries.len() >= MAX_LAYERS {
            if self.entries.len() == self.protected {
                return false;
            }
            let (_, retired) = self.entries.pop_front().unwrap();
            self.pixels -= retired;
        }
        true
    }

    /// Room for a `cost` layer while a counted `spare` of that many pixels is
    /// held. The spare is only a recycled patch destination, so it goes before
    /// any live layer. Returns whether the layer fits and whether to release
    /// the spare.
    fn reserve_beside_spare(&mut self, cost: u64, spare: u64) -> (bool, bool) {
        if spare > 0 && self.pixels + cost + spare > self.limit {
            let fits = self.reserve(cost);
            return (fits, fits);
        }
        (self.reserve(cost + spare), false)
    }

    fn insert(&mut self, entry: T, cost: u64) {
        self.entries.push_back((entry, cost));
        self.pixels += cost;
        self.protected += 1;
    }
}

thread_local! {
    /// The last frame that drew retained ink, and whether a release timer runs.
    #[cfg(target_os = "android")]
    static IDLE: std::cell::Cell<(Option<std::time::Instant>, bool)> = const { std::cell::Cell::new((None, false)) };
    /// When the last memory warning arrived.
    #[cfg(any(test, target_os = "android", target_os = "ios"))]
    static PRESSURE: std::cell::Cell<Option<std::time::Instant>> = const { std::cell::Cell::new(None) };
    static ENTRIES: std::cell::RefCell<Layers<Entry>> = Default::default();
    static GENERATION: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    // wgpu scenes display ink directly. Recycle the previous destination
    // only after every frame and transition snapshot has released it.
    #[cfg(not(native_metal))]
    static SPARE: std::cell::RefCell<Option<Spare>> = const { std::cell::RefCell::new(None) };
}

/// The previous patch destination. It holds no reference to the front it
/// trails, only that front's generation.
#[cfg(not(native_metal))]
struct Spare {
    window: WindowId,
    texture: LayerTexture,
    trail: Option<Trail>,
}

pub(super) fn begin_frame() {
    ENTRIES.with_borrow_mut(|layers| {
        layers.retain(|e| {
            #[cfg(not(native_metal))]
            if e.texture.get::<gpui_wgpu::WgpuLayer>().is_none_or(|layer| layer.device_lost()) {
                return false;
            }
            e.ink.frame.strong_count() > 0 && e.ink.fonts.strong_count() > 0
        })
    });
    #[cfg(not(native_metal))]
    SPARE.with_borrow_mut(|slot| {
        slot.take_if(|s| s.texture.get::<gpui_wgpu::WgpuLayer>().is_none_or(|layer| layer.device_lost()));
    });
}

/// The recycled patch destination, when the budget counts it.
fn spare_pixels() -> u64 {
    #[cfg(not(native_metal))]
    if COUNT_SPARE {
        return SPARE.with_borrow(|slot| {
            slot.as_ref().and_then(|s| s.texture.get::<gpui_wgpu::WgpuLayer>()).map_or(0, |layer| {
                let [w, h] = layer.extent();
                u64::from(w) * u64::from(h)
            })
        });
    }
    0
}

/// How long idle navigation ink may stay after its last use; `None`: release it now.
#[cfg(any(test, target_os = "android"))]
fn idle_wait(last: Option<std::time::Instant>, now: std::time::Instant) -> Option<std::time::Duration> {
    let idle = now.saturating_duration_since(last?);
    (idle < IDLE_RELEASE).then(|| IDLE_RELEASE - idle)
}

/// Releases Android's navigation ink once it idles. Returns how long to wait
/// before asking again, or `None` once nothing is held.
#[cfg(target_os = "android")]
fn release_idle(now: std::time::Instant) -> Option<std::time::Duration> {
    let held = ENTRIES.with_borrow(|layers| !layers.entries.is_empty()) || SPARE.with_borrow(Option::is_some);
    if !held {
        return None;
    }
    let wait = idle_wait(IDLE.get().0, now);
    if wait.is_none() {
        release_all();
    }
    wait
}

#[cfg(any(test, target_os = "android", target_os = "ios"))]
fn release_all() {
    #[cfg(not(native_metal))]
    SPARE.with(|slot| {
        if let Ok(mut slot) = slot.try_borrow_mut() {
            *slot = None;
        }
    });
    ENTRIES.with(|layers| {
        if let Ok(mut layers) = layers.try_borrow_mut() {
            layers.retain(|_| false);
        }
    });
    #[cfg(target_os = "android")]
    IDLE.set((None, IDLE.get().1));
}

/// Whether a memory warning at `warned` still holds retained ink back at `now`.
#[cfg(any(test, target_os = "android", target_os = "ios"))]
fn under_pressure(warned: Option<std::time::Instant>, now: std::time::Instant) -> bool {
    warned.is_some_and(|at| now.saturating_duration_since(at) < PRESSURE_HOLD)
}

/// A memory warning (iOS `didReceiveMemoryWarning`, Android `onLowMemory`):
/// release retained ink and paint directly for [`PRESSURE_HOLD`].
#[cfg(any(test, target_os = "android", target_os = "ios"))]
pub(super) fn release_for_memory_warning() {
    PRESSURE.set(Some(std::time::Instant::now()));
    release_all();
}

#[cfg(any(test, target_os = "android"))]
pub(super) fn release_for_surface_loss() {
    release_all();
}

/// Called after painting retained ink: keeps one timer that releases it once
/// navigation idles, without waiting for another frame.
#[cfg(target_os = "android")]
pub(super) fn arm_release(cx: &App) {
    let (last, running) = IDLE.get();
    if running || release_idle(std::time::Instant::now()).is_none() {
        return;
    }
    IDLE.set((last, true));
    cx.spawn(async move |cx| {
        while let Some(wait) = release_idle(std::time::Instant::now()) {
            cx.background_executor().timer(wait).await;
        }
        IDLE.set((IDLE.get().0, false));
    })
    .detach();
}

pub(super) fn close_window(window: WindowId) {
    #[cfg(not(native_metal))]
    SPARE.with_borrow_mut(|slot| { slot.take_if(|s| s.window == window); });
    ENTRIES.with_borrow_mut(|layers| layers.retain(|e| e.window != window));
}

pub(super) fn small_update(rows: &Range<usize>, height: u16) -> bool {
    (rows.len() + 2) * 2 <= usize::from(height)
}

/// Combine terminal transactions that arrive before the next paint.
/// Native Metal projects a separate image. wgpu preserves shared ink on write.
pub(super) fn advance(
    old: &Rc<Frame>,
    frame: &Rc<Frame>,
    previous: Option<&Rc<Decorations>>,
    decorations: &Rc<Decorations>,
    damage: Option<Range<usize>>,
) {
    // The benchmark control rebuilds changed ink at the exact same density
    // and through the same projection as a patched frame.
    #[cfg(feature = "terminal-bench")]
    if crate::terminal_bench::FULL_REDRAW.get() && damage.is_some() {
        return;
    }
    ENTRIES.with_borrow_mut(|layers| {
        for (entry, _) in &mut layers.entries {
            if entry.ink.frame.as_ptr() != Rc::as_ptr(old)
                || entry.ink.decorations.as_ref().map(Weak::as_ptr) != previous.map(Rc::as_ptr)
            {
                continue;
            }
            if let Some(range) = &damage {
                let combined = match &entry.dirty {
                    Some(prior) => prior.start.min(range.start)..prior.end.max(range.end),
                    None => range.clone(),
                };
                if !small_update(&combined, frame.rows) || (cfg!(native_metal) && !entry.texture.is_unique()) {
                    continue;
                }
                entry.dirty = Some(combined);
            }
            entry.ink.frame = Rc::downgrade(frame);
            entry.ink.decorations = Some(Rc::downgrade(decorations));
        }
    });
}

fn patch_span(rows: Range<usize>, pitch: f32, height: u64) -> (Range<usize>, Range<u64>) {
    // Include overhanging glyphs from both sides of the changed strip. Integer
    // pixel translation keeps the original grid's subpixel phase.
    let top = (rows.start.saturating_sub(1) as f32 * pitch).floor() as u64;
    let bottom = ((rows.end + 1) as f32 * pitch).ceil() as u64;
    (
        rows.start.saturating_sub(2)..rows.end + 2,
        top..bottom.min(height),
    )
}

/// Both cache hits and fresh text must project the same texel grid.
pub(crate) fn grid_extent(size: [u16; 2], cell: [f32; 2], density: f32) -> Option<[u64; 2]> {
    let extent = std::array::from_fn(|i| (size[i] as f32 * cell[i] * density).ceil() as u64);
    (extent.iter().all(|&n| n > 0 && n <= MAX_SIDE) && extent[0] * extent[1] <= LAYER_PIXELS)
        .then_some(extent)
}

pub(crate) fn grid_bounds([width, height]: [u64; 2], backing: f32) -> Bounds<Pixels> {
    Bounds::new(
        Point::default(),
        gpui::size(px(width as f32 / backing), px(height as f32 / backing)),
    )
}

pub(super) fn capture(
    ink: Ink,
    density: f32,
    win: &mut Window,
    mut paint: impl FnMut(Range<usize>, Bounds<Pixels>, f32, &mut Window),
) -> Option<LayerTexture> {
    let frame = ink.frame.upgrade()?;
    #[cfg(any(target_os = "android", target_os = "ios"))]
    if under_pressure(PRESSURE.get(), std::time::Instant::now()) {
        return None;
    }
    #[cfg(target_os = "android")]
    IDLE.set((Some(std::time::Instant::now()), IDLE.get().1));
    let backing = win.scale_factor();
    let window = win.window_handle().window_id();
    let extent = grid_extent([frame.columns, frame.rows], ink.metrics.0, density)?;
    let hit = ENTRIES.with_borrow_mut(|entries| {
        entries
            .find(|e| {
                e.window == window
                    && e.extent == extent
                    && e.density == density
                    && e.backing == backing
                    && e.ink.matches(&ink)
            })
            .map(|e| (e.texture.is_unique(), e.texture.clone(), e.dirty.clone(), e.generation))
    });
    let bounds = grid_bounds(extent, backing);
    if let Some((_unique, texture, dirty, _front)) = hit {
        let Some(dirty) = dirty else {
            return Some(texture);
        };
        // The patched texture's contents, whichever path writes them.
        let generation = next_generation();
        let (rows, pixels) = patch_span(dirty, ink.metrics.0[1] * density, extent[1]);
        let mut strip = bounds;
        strip.origin.y -= px(pixels.start as f32 / backing);
        let height = pixels.end - pixels.start;
        let patched = win.capture_filtered_layer(
            Some([extent[0], height]),
            |_, win| paint(rows.clone(), strip, density / backing, win),
            #[cfg(native_metal)]
            crate::objc2_bridge::layer_filter(|patch, commands| {
                let dest = crate::objc2_bridge::texture(&texture)?;
                // Empty scenes use a shared transparent pixel. Never write into it.
                if dest.width() != extent[0]
                    || dest.height() != extent[1]
                    || patch.width() != extent[0]
                    || patch.height() != height
                    || dest.pixel_format() != patch.pixel_format()
                    || !std::ptr::eq(dest.device(), patch.device())
                {
                    return None;
                }
                let blit = commands.new_blit_command_encoder();
                blit.set_label("Terminal row update");
                blit.copy_from_texture(
                    patch,
                    0,
                    0,
                    metal::MTLOrigin { x: 0, y: 0, z: 0 },
                    metal::MTLSize {
                        width: extent[0],
                        height,
                        depth: 1,
                    },
                    dest,
                    0,
                    0,
                    metal::MTLOrigin {
                        x: 0,
                        y: pixels.start,
                        z: 0,
                    },
                );
                blit.end_encoding();
                Some(texture.clone())
            }),
            #[cfg(not(native_metal))]
            crate::gpu_canvas::backend(|patch, commands| {
                use gpui_wgpu::wgpu;
                let src = commands.texture(patch)?;
                let dest = commands.texture(&texture)?;
                if [src.width() as u64, src.height() as u64] != [extent[0], height]
                    || [dest.width() as u64, dest.height() as u64] != extent
                    || src.format() != dest.format()
                    || !dest.usage().contains(wgpu::TextureUsages::COPY_DST)
                {
                    return None;
                }
                // The last submitted frame or a departing session may still
                // hold this texture. Never overwrite their pixels in place.
                let output = if _unique {
                    texture.clone()
                } else {
                    let reusable = SPARE.with_borrow_mut(Option::take)
                        .filter(|spare| spare.window == window && spare.texture.is_unique())
                        .filter(|spare| commands.texture(&spare.texture).is_some_and(|t|
                            t.size() == dest.size() && t.format() == dest.format()))
                        .map(|spare| (spare.texture, spare.trail));
                    let (replacement, copy_front) = patch_destination(reusable, _front, &pixels, || commands.layer(
                        commands.device().create_texture(&wgpu::TextureDescriptor {
                            label: Some("Terminal patch destination"),
                            size: dest.size(),
                            mip_level_count: 1,
                            sample_count: 1,
                            dimension: wgpu::TextureDimension::D2,
                            format: dest.format(),
                            usage: dest.usage(),
                            view_formats: &[],
                        })
                    ));
                    // A spare one patch behind this front differs only in rows
                    // this strip rewrites.
                    if copy_front {
                        commands.copy_rows_before_draw(dest, commands.texture(&replacement)?, 0);
                    }
                    #[cfg(all(target_os = "macos", feature = "terminal-bench"))]
                    crate::terminal_bench::note_shared_patch((!copy_front).then_some(extent[1]));
                    // A counted spare must fit beside the layers, and a memory warning keeps
                    // queued patches from repopulating it; otherwise it goes.
                    let pixels_total = extent[0] * extent[1];
                    #[cfg(any(target_os = "android", target_os = "ios"))]
                    let pressured = under_pressure(PRESSURE.get(), std::time::Instant::now());
                    #[cfg(not(any(target_os = "android", target_os = "ios")))]
                    let pressured = false;
                    if !pressured && (!COUNT_SPARE || ENTRIES.with_borrow(|l| l.pixels + pixels_total <= l.limit)) {
                        SPARE.set(Some(Spare {
                            window,
                            texture: texture.clone(),
                            trail: Some(Trail { front: generation, rows: pixels.clone() }),
                        }));
                    }
                    replacement
                };
                commands.copy_patch_before_draw(patch, commands.texture(&output)?, pixels.start as u32)?;
                Some(output)
            }),
        );
        ENTRIES.with_borrow_mut(|entries| {
            // No cache borrow is held while calling back into the painter.
            if let Some(entry) = entries.find(|e| {
                e.window == window
                    && e.extent == extent
                    && e.density == density
                    && e.backing == backing
                    && e.ink.matches(&ink)
            }) {
                if let Some(output) = &patched {
                    entry.texture = output.clone();
                    entry.dirty = None;
                    entry.generation = generation;
                } else {
                    entry.ink.frame = Weak::new();
                }
            }
        });
        if let Some(output) = patched {
            #[cfg(all(target_os = "macos", feature = "terminal-bench"))]
            {
                crate::terminal_bench::note_patch(height, extent[1]);
                if crate::terminal_bench::VERIFY.get() {
                    crate::terminal_bench::compare_ink(win, &output, extent, |win| {
                        paint(0..usize::MAX, bounds, density / backing, win)
                    });
                }
            }
            return Some(output);
        }
    }
    let cost = extent[0] * extent[1];
    let (fits, release_spare) =
        ENTRIES.with_borrow_mut(|layers| layers.reserve_beside_spare(cost, spare_pixels()));
    if release_spare {
        // Only the cache's handle goes; a frame or snapshot still holding the
        // texture keeps it alive until it is done.
        #[cfg(not(native_metal))]
        SPARE.set(None);
    }
    if !fits {
        return None;
    }
    #[cfg(feature = "terminal-bench")]
    crate::terminal_bench::CAPTURES.with(|n| n.set(n.get() + 1));
    let texture = win.capture_layer(Some(extent), |_, win| {
        paint(0..usize::MAX, bounds, density / backing, win)
    })?;
    ENTRIES.with_borrow_mut(|entries| {
        entries.insert(
            Entry {
                ink,
                window,
                density,
                backing,
                extent,
                texture: texture.clone(),
                dirty: None,
                generation: next_generation(),
            },
            cost,
        );
    });
    Some(texture)
}

#[cfg(test)]
mod tests {
    use super::{Decorations, Frame, Ink, terminal_fonts};
    use std::rc::Rc;

    #[test]
    fn grid_extent_rounds_once_and_enforces_both_texture_limits() {
        use super::grid_extent;
        assert_eq!(grid_extent([81, 25], [8.25, 16.5], 1.5), Some([1003, 619]));
        assert_eq!(grid_extent([0, 25], [8., 16.], 1.), None);
        assert_eq!(grid_extent([2000, 2000], [1., 1.], 1.), Some([2000, 2000]));
        assert_eq!(grid_extent([2001, 2000], [1., 1.], 1.), None);
        assert_eq!(grid_extent([8192, 1], [1., 1.], 1.), None);
    }

    #[test]
    fn patch_covers_overhang_and_clamps_at_grid_edges() {
        assert_eq!(super::patch_span(0..1, 16., 384), (0..3, 0..32));
        assert_eq!(super::patch_span(23..24, 16., 384), (21..26, 352..384));
        assert_eq!(super::patch_span(4..6, 16.5, 396), (2..8, 49..116));
    }

    /// Models one shared front and the single spare slot as rows of pixel
    /// values, and drives them through `patch_destination` as `capture` does.
    struct Model {
        truth: Vec<Vec<u32>>,
        fronts: Vec<(Vec<u32>, u64)>,
        spare: Option<(Vec<u32>, Option<super::Trail>)>,
        generation: u64,
        full_copies: u32,
    }

    impl Model {
        fn new(entries: usize, rows: usize) -> Self {
            let mut model = Self { truth: vec![], fronts: vec![], spare: None, generation: 0, full_copies: 0 };
            for _ in 0..entries {
                model.generation += 1;
                model.truth.push(vec![0; rows]);
                model.fronts.push((vec![0; rows], model.generation));
            }
            model
        }

        /// `shared`: a drawn frame holds the front, so it cannot be written in place.
        fn patch(&mut self, entry: usize, strip: std::ops::Range<u64>, shared: bool) {
            self.generation += 1;
            let (generation, value) = (self.generation, self.generation as u32);
            let range = strip.start as usize..strip.end as usize;
            self.truth[entry][range.clone()].fill(value);
            let (front, front_generation) = std::mem::take(&mut self.fronts[entry]);
            let mut output = if shared {
                let rows = front.len();
                let (mut destination, copy_front) =
                    super::patch_destination(self.spare.take(), front_generation, &strip, || vec![u32::MAX; rows]);
                if copy_front {
                    self.full_copies += 1;
                    destination.clone_from(&front);
                }
                self.spare = Some((front, Some(super::Trail { front: generation, rows: strip })));
                destination
            } else {
                front
            };
            output[range].fill(value);
            self.fronts[entry] = (output, generation);
            assert_eq!(self.fronts[entry].0, self.truth[entry], "entry {entry} differs from a fresh redraw");
        }
    }

    #[test]
    fn a_spare_one_patch_behind_takes_only_the_strip() {
        let mut model = Model::new(1, 12);
        model.patch(0, 4..6, true);
        assert_eq!(model.full_copies, 1, "a fresh destination needs the whole front");
        for _ in 0..5 {
            model.patch(0, 4..6, true);
        }
        model.patch(0, 3..8, true);
        assert_eq!(model.full_copies, 1, "repeated and wider strips cover the trail");
    }

    #[test]
    fn strips_that_miss_the_previous_rows_copy_the_whole_front() {
        let mut model = Model::new(1, 12);
        model.patch(0, 4..6, true);
        model.patch(0, 4..6, true);
        let before = model.full_copies;
        // Alternating disjoint and overlapping spans never cover the last strip.
        for strip in [8..10, 4..6, 5..9, 4..6, 0..2, 1..3] {
            model.patch(0, strip, true);
        }
        assert_eq!(model.full_copies - before, 6);
        // Narrow, then wide: the wide strip covers the narrow trail.
        model.patch(0, 6..7, true);
        model.patch(0, 2..9, true);
        assert_eq!(model.full_copies - before, 7);
        // Wide, then narrow inside it: the narrow strip does not cover the trail.
        model.patch(0, 6..7, true);
        assert_eq!(model.full_copies - before, 8);
    }

    #[test]
    fn a_spare_never_trails_another_entry() {
        let mut model = Model::new(2, 12);
        // Both entries patch the same rows every frame through one spare slot.
        for _ in 0..4 {
            model.patch(0, 4..6, true);
            model.patch(1, 4..6, true);
        }
        assert_eq!(model.full_copies, 8);
    }

    #[test]
    fn writing_the_front_in_place_invalidates_its_trail() {
        let mut model = Model::new(1, 12);
        model.patch(0, 4..6, true);
        model.patch(0, 4..6, true);
        let before = model.full_copies;
        // An undrawn front takes a strip in place: the spare now lags it by more.
        model.patch(0, 9..11, false);
        model.patch(0, 4..6, true);
        assert_eq!(model.full_copies - before, 1);
        // A recaptured front has a new generation too.
        model.generation += 1;
        model.fronts[0].1 = model.generation;
        model.patch(0, 4..6, true);
        assert_eq!(model.full_copies - before, 2);
    }

    #[test]
    fn a_missing_trail_or_spare_copies_the_front() {
        let strip = 2..4;
        assert_eq!(super::patch_destination(None::<(u8, _)>, 1, &strip, || 9), (9, true));
        assert_eq!(super::patch_destination(Some((5u8, None)), 1, &strip, || 9), (5, true));
        let trail = |front, rows| Some(super::Trail { front, rows });
        assert_eq!(super::patch_destination(Some((5u8, trail(1, 2..4))), 1, &strip, || 9), (5, false));
        assert_eq!(super::patch_destination(Some((5u8, trail(2, 2..4))), 1, &strip, || 9), (5, true));
        assert_eq!(super::patch_destination(Some((5u8, trail(1, 1..4))), 1, &strip, || 9), (5, true));
        assert_eq!(super::patch_destination(Some((5u8, trail(1, 2..5))), 1, &strip, || 9), (5, true));
    }

    #[test]
    fn repeated_overviews_reuse_layers_even_over_budget() {
        for (count, cost, expected) in [(100, 150_000, 100), (100, 1 << 20, 32), (300, 100, 256)] {
            let mut layers = super::Layers { limit: super::budget(false), ..Default::default() };
            for pass in 0..3 {
                layers.retain(|_| true);
                let mut hits = 0;
                for pane in 0..count {
                    if layers.find(|id| *id == pane).is_some() {
                        hits += 1;
                    } else if layers.reserve(cost) {
                        layers.insert(pane, cost);
                    }
                }
                assert_eq!(hits, if pass == 0 { 0 } else { expected });
                assert!(layers.pixels <= layers.limit);
            }
            layers.retain(|_| false);
            assert_eq!(layers.pixels, 0);
        }
    }

    #[test]
    fn mobile_budget_bounds_ink_and_leaves_the_rest_to_direct_paint() {
        let limit = super::budget(true);
        assert!(limit <= 8_000_000 && limit >= 2 * super::LAYER_PIXELS);
        let mut layers = super::Layers { limit, ..Default::default() };
        // Three of the largest layers in one frame: the third paints directly.
        let fit: Vec<bool> = (0..3)
            .map(|pane| layers.reserve(super::LAYER_PIXELS) && { layers.insert(pane, super::LAYER_PIXELS); true })
            .collect();
        assert_eq!(fit, [true, true, false]);
        assert!(layers.pixels <= limit);
        // A later frame evicts the least recently drawn pane instead.
        layers.retain(|_| true);
        assert!(layers.find(|&pane| pane == 1).is_some());
        assert!(layers.reserve(super::LAYER_PIXELS));
        layers.insert(2, super::LAYER_PIXELS);
        assert_eq!(layers.entries.iter().map(|e| e.0).collect::<Vec<_>>(), [1, 2]);
        assert!(layers.pixels <= limit);
        // Losing the window or the foreground releases every layer.
        layers.retain(|_| false);
        assert_eq!((layers.pixels, layers.entries.len()), (0, 0));
    }

    #[test]
    fn a_counted_spare_shares_the_mobile_budget() {
        // Every phone and tablet counts the spare, whatever its navigation policy.
        assert!(super::COUNT_SPARE || !super::NAVIGATION_ONLY);
        assert!(super::MAX_SIDE <= 8189);
        assert!(!super::NAVIGATION_ONLY || super::MAX_SIDE == 4096);
        let limit = super::budget(true);
        let mut layers = super::Layers { limit, ..Default::default() };
        let mut spare = 0;
        // Fill the budget frame by frame with full-size layers, one patch spare
        // kept whenever it fits: layers plus spare never pass the cap.
        for pane in 0..8 {
            layers.retain(|_| true);
            let (fits, release) = layers.reserve_beside_spare(super::LAYER_PIXELS, spare);
            if release {
                spare = 0;
            }
            if fits {
                layers.insert(pane, super::LAYER_PIXELS);
            }
            if layers.pixels + super::LAYER_PIXELS <= limit {
                spare = super::LAYER_PIXELS;
            }
            assert!(layers.pixels + spare <= limit, "pane {pane}: {} + {spare}", layers.pixels);
        }
    }

    #[test]
    fn a_new_layer_drops_the_spare_before_any_live_layer() {
        let limit = super::budget(true);
        let mut layers = super::Layers { limit, ..Default::default() };
        let spare = super::LAYER_PIXELS;
        assert_eq!(layers.reserve_beside_spare(super::LAYER_PIXELS, spare), (true, false), "both fit");
        layers.insert(0, super::LAYER_PIXELS);
        layers.retain(|_| true);
        // Layer 0 + spare + layer 1 would pass the cap: the spare goes, layer 0 stays.
        assert_eq!(layers.reserve_beside_spare(super::LAYER_PIXELS, spare), (true, true));
        layers.insert(1, super::LAYER_PIXELS);
        assert_eq!(layers.entries.iter().map(|e| e.0).collect::<Vec<_>>(), [0, 1]);
        assert!(layers.pixels <= limit);
        // Without a spare left, the next layer evicts the least recently drawn.
        layers.retain(|_| true);
        assert_eq!(layers.reserve_beside_spare(super::LAYER_PIXELS, 0), (true, false));
        layers.insert(2, super::LAYER_PIXELS);
        assert_eq!(layers.entries.iter().map(|e| e.0).collect::<Vec<_>>(), [1, 2]);
        assert!(layers.pixels <= limit);
    }

    #[test]
    fn the_spare_stays_when_the_layer_cannot_fit_anyway() {
        let limit = super::budget(true);
        let mut layers = super::Layers { limit, ..Default::default() };
        // Two layers drawn this frame are protected; a third paints directly,
        // so dropping the spare would free nothing it can use.
        for pane in 0..2 {
            assert!(layers.reserve(super::LAYER_PIXELS));
            layers.insert(pane, super::LAYER_PIXELS);
        }
        assert_eq!(layers.reserve_beside_spare(super::LAYER_PIXELS, 1_000), (false, false));
        assert_eq!(layers.entries.len(), 2);
    }

    #[test]
    fn desktop_budget_ignores_the_spare() {
        // Desktop counts no spare: a full desktop budget still takes a layer by eviction alone.
        let limit = super::budget(false);
        let mut layers = super::Layers { limit, ..Default::default() };
        let cost = 1 << 20;
        for pane in 0..(limit / cost) {
            assert_eq!(layers.reserve_beside_spare(cost, 0), (true, false));
            layers.insert(pane, cost);
        }
        layers.retain(|_| true);
        assert_eq!(layers.reserve_beside_spare(cost, 0), (true, false));
        assert_eq!(layers.pixels + cost, limit);
    }

    #[test]
    fn navigation_ink_survives_a_short_pause_and_goes_after_a_long_one() {
        let start = std::time::Instant::now();
        let at = |ms| start + std::time::Duration::from_millis(ms);
        assert_eq!(super::idle_wait(None, at(0)), None, "never used: release");
        assert_eq!(super::idle_wait(Some(at(0)), at(400)), Some(std::time::Duration::from_millis(1100)));
        // Navigation restarted at 1000: the timer waits again from there.
        assert_eq!(super::idle_wait(Some(at(1000)), at(1500)), Some(std::time::Duration::from_millis(1000)));
        assert_eq!(super::idle_wait(Some(at(1000)), at(2500)), None);
    }

    #[test]
    fn a_memory_warning_holds_ink_back_then_lets_it_return() {
        let start = std::time::Instant::now();
        let at = |ms| start + std::time::Duration::from_millis(ms);
        assert!(!super::under_pressure(None, at(0)), "no warning: retain as usual");
        assert!(super::under_pressure(Some(at(0)), at(0)));
        assert!(super::under_pressure(Some(at(0)), at(9_999)));
        assert!(!super::under_pressure(Some(at(0)), at(10_000)));
        // A later warning restarts the hold; a clock that stepped back holds too.
        assert!(super::under_pressure(Some(at(9_000)), at(12_000)));
        assert!(super::under_pressure(Some(at(5_000)), at(1_000)));
        // The hold outlasts an idle release, so a released cache is not refilled at once.
        assert!(super::PRESSURE_HOLD > super::IDLE_RELEASE);
    }

    #[test]
    fn camera_only_changes_reuse_ink_but_frame_and_blink_changes_do_not() {
        let frame = Rc::new(Frame {
            columns: 1,
            rows: 1,
            foreground: "#ffffff".into(),
            background: "#000000".into(),
            title: String::new(),
            exited: false,
            font_size: 16,
            cursor: vec![0, 0],
            cursor_color: None,
            cursor_style: 0,
            input_modes: vec![],
            kitty_keys: 0,
            lines: vec![vec![]],
        });
        let fonts = Rc::new(terminal_fonts::FontSet::default());
        let ink = Ink {
            frame: Rc::downgrade(&frame),
            fonts: Rc::downgrade(&fonts),
            decorations: None,
            metrics: ([10., 20.], None, 1.),
            look: Default::default(),
            focused: true,
        };
        assert!(ink.matches(&ink.clone()));
        let next = Rc::new((*frame).clone());
        assert!(!ink.matches(&Ink {
            frame: Rc::downgrade(&next),
            ..ink.clone()
        }));
        let mut blink = ink.clone();
        blink.look.cursor_on = !blink.look.cursor_on;
        assert!(!ink.matches(&blink));
        let decorations = Rc::new(Decorations::new());
        assert!(!ink.matches(&Ink {
            decorations: Some(Rc::downgrade(&decorations)),
            ..ink.clone()
        }));
        assert!(!ink.matches(&Ink {
            focused: false,
            ..ink.clone()
        }));
    }

    fn test_entry(texture: super::LayerTexture) -> (Rc<Frame>, Rc<terminal_fonts::FontSet>, super::Entry) {
        let frame = Rc::new(Frame {
            columns: 1,
            rows: 1,
            foreground: "#ffffff".into(),
            background: "#000000".into(),
            title: String::new(),
            exited: false,
            font_size: 16,
            cursor: vec![0, 0],
            cursor_color: None,
            cursor_style: 0,
            input_modes: vec![],
            kitty_keys: 0,
            lines: vec![vec![]],
        });
        let fonts = Rc::new(terminal_fonts::FontSet::default());
        let entry = super::Entry {
            ink: Ink {
                frame: Rc::downgrade(&frame),
                fonts: Rc::downgrade(&fonts),
                decorations: None,
                metrics: ([10., 20.], None, 1.),
                look: Default::default(),
                focused: true,
            },
            window: super::WindowId::from(1),
            density: 1.,
            backing: 1.,
            extent: [10, 20],
            texture,
            dirty: None,
            generation: super::next_generation(),
        };
        (frame, fonts, entry)
    }

    #[test]
    fn memory_warning_releases_entries_and_spare_sets_pressure_and_keeps_generation() {
        super::PRESSURE.set(None);
        let held = super::LayerTexture::new(());
        let (_frame, _fonts, entry) = test_entry(held.clone());
        let gen_before = super::GENERATION.get();
        super::ENTRIES.with_borrow_mut(|layers| layers.insert(entry, 200));
        #[cfg(not(native_metal))]
        let spare_held = {
            let spare = super::LayerTexture::new(());
            super::SPARE.set(Some(super::Spare {
                window: super::WindowId::from(1),
                texture: spare.clone(),
                trail: None,
            }));
            spare
        };
        assert!(!held.is_unique(), "cache holds its own handle");

        super::release_for_memory_warning();

        super::ENTRIES.with_borrow(|layers| {
            assert!(layers.entries.is_empty());
            assert_eq!((layers.pixels, layers.protected), (0, 0));
        });
        assert!(held.is_unique(), "cache dropped its handle; in-flight frame keeps its own");
        #[cfg(not(native_metal))]
        {
            assert!(super::SPARE.with_borrow(Option::is_none));
            assert!(spare_held.is_unique());
        }
        assert_eq!(super::GENERATION.get(), gen_before, "monotonic generation is logical state");
        assert!(super::under_pressure(super::PRESSURE.get(), std::time::Instant::now()));
        super::PRESSURE.set(None);
    }

    #[test]
    fn surface_loss_releases_entries_without_starting_pressure_hold() {
        super::PRESSURE.set(None);
        let held = super::LayerTexture::new(());
        let (_frame, _fonts, entry) = test_entry(held.clone());
        let gen_before = super::GENERATION.get();
        super::ENTRIES.with_borrow_mut(|layers| layers.insert(entry, 200));

        super::release_for_surface_loss();

        super::ENTRIES.with_borrow(|layers| {
            assert!(layers.entries.is_empty());
            assert_eq!((layers.pixels, layers.protected), (0, 0));
        });
        assert!(held.is_unique());
        assert_eq!(super::GENERATION.get(), gen_before);
        assert!(super::PRESSURE.get().is_none(), "surface loss does not impose the memory-warning hold");
    }
}
