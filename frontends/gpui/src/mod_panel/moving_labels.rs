//! Keep a fixed glyph raster through motion and rest. Only its transform changes.
use super::*;
use graffitty_workspace_renderer::{Cache, LabelKey};
use std::sync::Arc;

const WINDOW_CAPACITY: usize = 512;
const WINDOW_BYTES: usize = 32 << 20;

#[derive(Clone, Hash, PartialEq, Eq)]
struct Key(LabelKey, [u32; 4], u32);
#[derive(Clone)]
struct Label {
    image: Arc<RenderImage>,
    extent: [f32; 2],
    advance: f32,
}

struct WindowCache<K, V> {
    labels: Cache<K, V>,
    pending_retire: Vec<V>,
    retire_scheduled: bool,
    observer_armed: bool,
}

struct WindowStore<W, K, V> {
    windows: std::collections::HashMap<W, WindowCache<K, V>>,
    capacity: usize,
    limit: usize,
}

impl<W: Eq + std::hash::Hash, K: Eq + std::hash::Hash + Clone, V: Clone> WindowStore<W, K, V> {
    fn new(capacity: usize, limit: usize) -> Self {
        Self {
            windows: std::collections::HashMap::new(),
            capacity,
            limit,
        }
    }

    fn get(&mut self, window: &W, key: &K) -> Option<V> {
        self.windows.get_mut(window)?.labels.get(key).cloned()
    }

    /// Insert a label into `window`'s cache and queue any evicted entries for retirement.
    /// Returns `true` when the caller should schedule a next-frame cleanup callback.
    fn insert(&mut self, window: W, key: K, value: V, bytes: usize) -> bool {
        let (capacity, limit) = (self.capacity, self.limit);
        let entry = self.windows.entry(window).or_insert_with(|| WindowCache {
            labels: Cache::new(capacity, limit),
            pending_retire: Vec::new(),
            retire_scheduled: false,
            observer_armed: false,
        });
        let retired = entry.labels.insert(key, value, bytes);
        if !retired.is_empty() {
            entry.pending_retire.extend(retired);
        }
        let need_schedule = (!entry.pending_retire.is_empty() && !entry.retire_scheduled)
            || !entry.observer_armed;
        if need_schedule {
            entry.retire_scheduled = true;
            entry.observer_armed = true;
        }
        need_schedule
    }

    fn take_pending_retire(&mut self, window: &W) -> Vec<V> {
        let Some(entry) = self.windows.get_mut(window) else {
            return Vec::new();
        };
        entry.retire_scheduled = false;
        std::mem::take(&mut entry.pending_retire)
    }

    fn close_window(&mut self, window: &W) {
        self.windows.remove(window);
    }

    fn retain_windows(&mut self, mut keep: impl FnMut(&W) -> bool) {
        self.windows.retain(|id, _| keep(id));
    }
}

struct CloseObserver;
impl gpui::Global for CloseObserver {}

thread_local! {
    static LABELS: std::cell::RefCell<WindowStore<WindowId, Key, Label>> =
        std::cell::RefCell::new(WindowStore::new(WINDOW_CAPACITY, WINDOW_BYTES));
}

fn close_window(id: WindowId) {
    LABELS.with_borrow_mut(|store| store.close_window(&id));
}

fn ensure_close_observer(cx: &mut gpui::App) {
    if cx.try_global::<CloseObserver>().is_none() {
        cx.set_global(CloseObserver);
        let open = cx.windows();
        LABELS.with_borrow_mut(|store| {
            store.retain_windows(|id| open.iter().any(|h| h.window_id() == *id));
        });
        cx.on_window_closed(|_, id| close_window(id)).detach();
    }
}

fn retire_pending(win: &mut Window) {
    let window_id = win.window_handle().window_id();
    let retired = LABELS.with_borrow_mut(|store| store.take_pending_retire(&window_id));
    for old in retired {
        let _ = win.drop_image(old.image);
    }
}

pub(super) fn text(
    win: &Window,
    card: [f32; 2],
    rect: Rect,
    text: SharedString,
    font_size: f32,
    weight: u16,
    color: Color,
    scale: f32,
    fit: bool,
) -> Option<AnyElement> {
    let density = win.scale_factor().max(1.).ceil().min(4.);
    let tint = ink(color);
    let window_id = win.window_handle().window_id();
    let key = Key(
        LabelKey::new(&text, font_size, weight, 0.),
        [tint.r, tint.g, tint.b, tint.a].map(f32::to_bits),
        density.to_bits(),
    );
    let cached = LABELS.with_borrow_mut(|store| store.get(&window_id, &key));
    let label = if let Some(label) = cached {
        label
    } else {
        let system = win.text_system();
        let mut face = font(STRIP_FONT);
        face.weight = FontWeight(weight as f32);
        let run = TextRun {
            len: text.len(),
            font: face,
            color: tint.into(),
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let line = system.shape_line(text, px(font_size), &[run], None);
        let advance = f32::from(line.width);
        if fit && advance * scale > rect.w {
            return None;
        }
        let width = (advance * density).ceil() as usize + 4;
        let height = (f32::from(line.ascent + line.descent) * density).ceil() as usize + 6;
        if width > 8192 || height > 8192 || width * height > 4_000_000 {
            return None;
        }
        let byte = |c: f32| (c * 255.).round() as u8;
        // RenderImage accepts straight BGRA. Atlas upload premultiplies
        // each texel before filtering, including transparent padding.
        let mut raster = image::RgbaImage::from_pixel(
            width as u32, height as u32,
            image::Rgba([byte(tint.b), byte(tint.g), byte(tint.r), 0]),
        );
        let baseline = f32::from(line.ascent).ceil();
        for run in &line.runs {
            for glyph in &run.glyphs {
                if glyph.is_emoji {
                    return None;
                }
                let (bounds, mask) =
                    system.label_glyph_mask(run.font_id, glyph.id, px(font_size), density)?;
                let x =
                    2 + (f32::from(glyph.position.x) * density).round() as i32 + bounds.origin.x.0;
                let y = 2
                    + ((baseline + f32::from(glyph.position.y)) * density).round() as i32
                    + bounds.origin.y.0;
                let stride = bounds.size.width.0;
                if stride <= 0 {
                    continue;
                }
                for (i, &a) in mask.iter().enumerate() {
                    if a == 0 {
                        continue;
                    }
                    if let Some(out) = raster.get_pixel_mut_checked(
                        (x + i as i32 % stride) as u32,
                        (y + i as i32 / stride) as u32,
                    ) {
                        let coverage = a as f32 / 255. * tint.a;
                        out.0 = [
                            byte(tint.b),
                            byte(tint.g),
                            byte(tint.r),
                            byte(coverage + (1. - coverage) * out[3] as f32 / 255.),
                        ];
                    }
                }
            }
        }
        let label = Label {
            image: Arc::new(RenderImage::new(vec![image::Frame::new(raster)])),
            extent: [width as f32 / density, height as f32 / density],
            advance,
        };
        let schedule_cleanup = LABELS.with_borrow_mut(|store| {
            store.insert(window_id, key, label.clone(), width * height * 4)
        });
        if schedule_cleanup {
            win.on_next_frame(|win, cx| {
                ensure_close_observer(cx);
                retire_pending(win);
            });
        }
        label
    };
    if fit && label.advance * scale > rect.w {
        return None;
    }
    let at = point(
        px(card[0] + rect.x - 2. * scale / density),
        px(card[1] + rect.y - 2. * scale / density),
    );
    let bounds = Bounds::new(
        at,
        size(px(label.extent[0] * scale), px(label.extent[1] * scale)),
    );
    Some(
        canvas(
            |_, _, _| (),
            move |_, _, win, cx| {
                ensure_close_observer(cx);
                let clip = if fit {
                    bounds
                } else {
                    Bounds::new(
                        point(px(card[0] + rect.x), px(card[1] + rect.y)),
                        size(px(rect.w), px(rect.h)),
                    )
                };
                let _ = win.paint_transformed_image(clip, bounds, label.image);
            },
        )
        .absolute()
        .size_full()
        .into_any_element(),
    )
}

#[cfg(test)]
mod tests {
    use super::WindowStore;

    #[test]
    fn evictions_stay_isolated_per_window_and_queue_without_paint() {
        let mut store = WindowStore::<u64, u32, u32>::new(2, 64);

        // First insert per window arms the close observer once.
        assert!(store.insert(1, 10, 100, 16));
        assert!(store.insert(2, 20, 200, 16));
        assert!(store.take_pending_retire(&1).is_empty());
        assert!(store.take_pending_retire(&2).is_empty());

        // Filling and overflowing window 1 evicts only window 1's labels and schedules once.
        assert!(!store.insert(1, 11, 101, 16));
        assert!(store.insert(1, 12, 102, 16));
        assert!(!store.insert(1, 13, 103, 16));

        // Idle window 2 retains its cached entry and has nothing queued to retire.
        assert_eq!(store.get(&2, &20), Some(200));
        assert!(store.take_pending_retire(&2).is_empty());

        // Draining window 1 yields all evicted entries even when no canvas painted.
        assert_eq!(store.take_pending_retire(&1), vec![100, 101]);
        assert!(store.take_pending_retire(&1).is_empty());

        // Subsequent eviction schedules again after draining.
        assert!(store.insert(1, 14, 104, 16));
        assert_eq!(store.take_pending_retire(&1), vec![102]);
    }

    #[test]
    fn closing_or_pruning_windows_frees_only_closed_window_state() {
        let mut store = WindowStore::<u64, u32, u32>::new(2, 64);
        assert!(store.insert(1, 1, 10, 16));
        assert!(store.insert(2, 2, 20, 16));
        assert!(store.insert(3, 3, 30, 16));

        store.close_window(&2);
        assert_eq!(store.get(&2, &2), None);
        assert_eq!(store.get(&1, &1), Some(10));
        assert_eq!(store.get(&3, &3), Some(30));

        store.retain_windows(|&id| id == 3);
        assert_eq!(store.get(&1, &1), None);
        assert_eq!(store.get(&3, &3), Some(30));
    }
}
