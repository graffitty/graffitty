//! Bounded multi-size LRU target pool for `layer_pass_wgpu`.
//!
//! Pure CPU logic (no `wgpu` dependency) so selection, retention safety,
//! device/format invalidation and memory bounds are unit-testable directly.
//!
//! Cached pixels never exceed `max(max_pixels, (min_outputs + 1) * S)`, where
//! `S` is the largest requested target: under pixel pressure only the
//! requested size's in-flight floor (`min_outputs` outputs + 1 temp) survives.
use std::rc::Rc;
use std::time::{Duration, Instant};

pub(crate) const IDLE: Duration = Duration::from_secs(30);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Policy {
    /// Outputs of the requested size kept under pixel pressure, so
    /// same-size in-flight passes never churn even on high-DPI tablets.
    pub min_outputs: usize,
    /// Hard upper bound on cached output textures across all sizes.
    pub max_outputs: usize,
    /// Hard upper bound on cached intermediate (`temp`) textures across all sizes.
    pub max_temps: usize,
    /// Pixel budget across cached outputs + temps. Entries outside the
    /// requested size's floor are evicted least-recently-used first.
    pub max_pixels: u64,
}

/// One 3840x2160 frame.
const UHD_PIXELS: u64 = 3840 * 2160;

impl Policy {
    /// Mobile (iOS / Android): up to 4 sizes resident within ~8M px (~32 MB
    /// at 4 Bpp, ~2 full-screen iPhone Pro Max frames). Worst case on a 13"
    /// iPad (2064x2752) is the floor: 2 outputs + 1 temp, ~17M px.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) const MOBILE: Self = Self {
        min_outputs: 2,
        max_outputs: 4,
        max_temps: 2,
        max_pixels: 8_000_000,
    };

    /// Desktop: up to 8 same-size outputs in flight (the previous ring), but
    /// stale sizes from a window resize are evicted beyond ~4 UHD frames.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) const DESKTOP: Self = Self {
        min_outputs: 8,
        max_outputs: 8,
        max_temps: 4,
        max_pixels: 4 * UHD_PIXELS,
    };

    pub(crate) const CURRENT: Self = {
        #[cfg(any(target_os = "android", target_os = "ios"))]
        {
            Self::MOBILE
        }
        #[cfg(not(any(target_os = "android", target_os = "ios")))]
        {
            Self::DESKTOP
        }
    };

    fn floor(&self, kind: Kind) -> usize {
        match kind {
            Kind::Output => self.min_outputs,
            Kind::Temp => 1,
        }
    }

    fn cap(&self, kind: Kind) -> usize {
        match kind {
            Kind::Output => self.max_outputs,
            Kind::Temp => self.max_temps,
        }
    }
}

/// Outputs leave the pool as shared layers; temps stay inside one submission.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    Output,
    Temp,
}

struct Entry<T, V> {
    kind: Kind,
    size: [u32; 2],
    texture: Rc<T>,
    view: V,
    last_used: u64,
    acquired: Instant,
}

impl<T, V> Entry<T, V> {
    fn pixels(&self) -> u64 {
        u64::from(self.size[0]) * u64::from(self.size[1])
    }
}

pub(crate) struct TargetPool<K, T, V> {
    policy: Policy,
    key: Option<K>,
    entries: Vec<Entry<T, V>>,
    tick: u64,
}

impl<K: PartialEq + Clone, T, V> TargetPool<K, T, V> {
    pub(crate) fn new(policy: Policy) -> Self {
        debug_assert!(policy.min_outputs >= 1);
        debug_assert!(policy.min_outputs <= policy.max_outputs);
        debug_assert!(policy.max_temps >= 1);
        Self {
            policy,
            key: None,
            entries: Vec::new(),
            tick: 0,
        }
    }

    pub(crate) fn clear(&mut self) {
        self.key = None;
        self.entries.clear();
    }

    pub(crate) fn cached_pixels(&self) -> u64 {
        self.entries
            .iter()
            .fold(0u64, |acc, entry| acc.saturating_add(entry.pixels()))
    }

    fn len(&self, kind: Kind) -> usize {
        self.entries.iter().filter(|e| e.kind == kind).count()
    }

    #[cfg(test)]
    pub(crate) fn output_len(&self) -> usize {
        self.len(Kind::Output)
    }

    #[cfg(test)]
    pub(crate) fn temp_len(&self) -> usize {
        self.len(Kind::Temp)
    }

    /// Acquires an unretained `kind` texture of exact `size` valid for `key`.
    /// Never returns a slot still retained externally (`Rc::strong_count > 1`);
    /// evicting a retained slot only drops the pool's handle.
    pub(crate) fn acquire(
        &mut self,
        kind: Kind,
        key: &K,
        size: [u32; 2],
        alloc: impl FnOnce([u32; 2]) -> (T, V),
    ) -> (&Rc<T>, &V) {
        self.acquire_at(kind, key, size, Instant::now(), alloc)
    }

    /// Keep scene and snapshot references intact. Return whether a free
    /// texture still needs a later check if painting stops.
    pub(crate) fn sweep(&mut self, now: Instant) -> bool {
        let mut pending = false;
        self.entries.retain(|entry| {
            if Rc::strong_count(&entry.texture) != 1 {
                return true;
            }
            let recent = now.saturating_duration_since(entry.acquired) < IDLE;
            pending |= recent;
            recent
        });
        pending
    }

    fn acquire_at(
        &mut self,
        kind: Kind,
        key: &K,
        size: [u32; 2],
        now: Instant,
        alloc: impl FnOnce([u32; 2]) -> (T, V),
    ) -> (&Rc<T>, &V) {
        let size = size.map(|v| v.max(1));
        if self.key.as_ref() != Some(key) {
            self.entries.clear();
            self.key = Some(key.clone());
        }
        self.tick += 1;
        let tick = self.tick;

        let idle = self
            .entries
            .iter_mut()
            .filter(|e| e.kind == kind && e.size == size && Rc::strong_count(&e.texture) == 1)
            .max_by_key(|e| e.last_used);
        if let Some(entry) = idle {
            entry.last_used = tick;
            entry.acquired = now;
        } else {
            let (texture, view) = alloc(size);
            self.entries.push(Entry { kind, size, texture: Rc::new(texture), view, last_used: tick, acquired: now });
            self.trim(kind, size);
        }

        // Refresh the chosen slot before expiring stale peers.
        if cfg!(any(test, all(wgpu_renderer, not(any(target_os = "android", target_os = "ios"))))) {
            self.sweep(now);
        }

        // `tick` is unique to the entry acquired by this call.
        let entry = self.entries.iter().find(|e| e.last_used == tick).unwrap();
        (&entry.texture, &entry.view)
    }

    /// Whether `entry` is in `size`'s in-flight floor: among the `floor(kind)`
    /// most recently used entries of its kind at exactly `size`.
    fn in_floor(&self, entry: &Entry<T, V>, size: [u32; 2]) -> bool {
        entry.size == size
            && self
                .entries
                .iter()
                .filter(|e| e.kind == entry.kind && e.size == size && e.last_used > entry.last_used)
                .count()
                < self.policy.floor(entry.kind)
    }

    /// Restores the count caps and pixel budget after inserting a `kind`
    /// entry of `size` (the most recent entry, which is never evicted).
    fn trim(&mut self, kind: Kind, size: [u32; 2]) {
        loop {
            let over_cap = self.len(kind) > self.policy.cap(kind);
            if !over_cap && self.cached_pixels() <= self.policy.max_pixels {
                return;
            }
            let victim = self
                .entries
                .iter()
                .enumerate()
                .filter(|(_, e)| e.last_used != self.tick)
                .filter(|(_, e)| if over_cap { e.kind == kind } else { !self.in_floor(e, size) })
                .min_by_key(|(_, e)| e.last_used)
                .map(|(idx, _)| idx);
            let Some(victim) = victim else { return };
            self.entries.swap_remove(victim);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    struct Key {
        device: u32,
        format: u32,
    }

    #[derive(Debug, PartialEq, Eq)]
    struct FakeTex {
        id: usize,
        key: Key,
        size: [u32; 2],
    }

    struct Harness {
        pool: TargetPool<Key, FakeTex, usize>,
        output_allocs: usize,
        temp_allocs: usize,
        next_id: usize,
    }

    impl Harness {
        fn new(policy: Policy) -> Self {
            Self {
                pool: TargetPool::new(policy),
                output_allocs: 0,
                temp_allocs: 0,
                next_id: 0,
            }
        }

        fn acquire(&mut self, kind: Kind, key: Key, size: [u32; 2]) -> Rc<FakeTex> {
            let mut allocated = false;
            let next_id = &mut self.next_id;
            let (tex, view) = self.pool.acquire(kind, &key, size, |norm| {
                allocated = true;
                *next_id += 1;
                let id = *next_id;
                (FakeTex { id, key, size: norm }, id)
            });
            assert_eq!(tex.id, *view);
            assert_eq!(tex.key, key);
            assert_eq!(tex.size, size.map(|v| v.max(1)));
            if allocated {
                match kind {
                    Kind::Output => self.output_allocs += 1,
                    Kind::Temp => self.temp_allocs += 1,
                }
            }
            tex.clone()
        }

        fn output(&mut self, key: Key, size: [u32; 2]) -> Rc<FakeTex> {
            self.acquire(Kind::Output, key, size)
        }

        /// Temps never leave a submission, so the clone is dropped here.
        fn temp(&mut self, key: Key, size: [u32; 2]) -> (usize, [u32; 2], Key) {
            let tex = self.acquire(Kind::Temp, key, size);
            (tex.id, tex.size, tex.key)
        }

        /// Whole-pool invariant: within budget, or only the requested size's
        /// floor (min_outputs outputs + 1 temp) remains.
        fn assert_bounded(&self, size: [u32; 2]) {
            let p = self.pool.policy;
            let floor = (p.min_outputs as u64 + 1) * u64::from(size[0]) * u64::from(size[1]);
            assert!(self.pool.output_len() <= p.max_outputs);
            assert!(self.pool.temp_len() <= p.max_temps);
            assert!(
                self.pool.cached_pixels() <= p.max_pixels.max(floor),
                "cached {} > max({}, {floor})",
                self.pool.cached_pixels(),
                p.max_pixels
            );
        }
    }

    const K1: Key = Key { device: 1, format: 1 };

    #[test]
    fn busy_frames_release_the_transition_peak() {
        let mut pool = TargetPool::new(Policy::DESKTOP);
        let start = Instant::now();
        let mut allocations = 0;
        let mut draw = |pool: &mut TargetPool<Key, usize, ()>, now| {
            let (texture, _) = pool.acquire_at(Kind::Output, &K1, [3840, 2160], now, |_| {
                allocations += 1;
                (allocations, ())
            });
            texture.clone()
        };
        let peak: Vec<_> = (0..8).map(|_| draw(&mut pool, start)).collect();
        assert_eq!(pool.output_len(), 8);
        drop(peak);
        let mut previous = draw(&mut pool, start);
        for frame in 1..=1_876 {
            let next = draw(&mut pool, start + Duration::from_millis(frame * 16));
            assert_ne!(next, previous);
            previous = next;
            if frame == 407 {
                assert_eq!(pool.output_len(), 8, "keep the peak through a short pause");
            }
        }
        assert_eq!(pool.output_len(), 2);
        assert_eq!(allocations, 8);
    }

    #[test]
    fn idle_sweep_respects_the_deadline_and_held_layers() {
        let mut pool = TargetPool::new(Policy::DESKTOP);
        let start = Instant::now();
        let size = [1920, 1080];
        let held = pool.acquire_at(Kind::Output, &K1, size, start, |_| (1, ())).0.clone();
        pool.acquire_at(Kind::Temp, &K1, size, start, |_| (2, ()));
        assert!(pool.sweep(start + IDLE - Duration::from_millis(1)));
        assert_eq!(pool.temp_len(), 1);
        assert!(!pool.sweep(start + IDLE));
        assert_eq!(pool.temp_len(), 0);
        assert!(!pool.sweep(start + Duration::from_secs(86400)));
        assert_eq!(Rc::strong_count(&held), 2);
        drop(held);
        let later = start + Duration::from_secs(86401);
        pool.acquire_at(Kind::Output, &K1, size, later, |_| panic!("reuse the free slot"));
        assert_eq!(pool.output_len(), 1);
        assert!(!pool.sweep(later + IDLE));
        assert_eq!(pool.cached_pixels(), 0);
    }

    #[test]
    fn single_size_reuses_without_regression_mobile_and_desktop() {
        for (policy, simultaneous) in [(Policy::MOBILE, 2), (Policy::DESKTOP, 8)] {
            let mut h = Harness::new(policy);
            // High-DPI iPad Pro full-screen: 2 * 5.68M > MOBILE.max_pixels,
            // yet min_outputs = 2 must preserve 2-in-flight reuse at one size.
            let size = [2064, 2752];
            for _ in 0..20 {
                let retained: Vec<_> = (0..simultaneous).map(|_| h.output(K1, size)).collect();
                for i in 0..retained.len() {
                    for j in (i + 1)..retained.len() {
                        assert_ne!(retained[i].id, retained[j].id);
                    }
                }
                drop(retained);
            }
            assert_eq!(h.output_allocs, simultaneous);
            assert_eq!(h.pool.output_len(), simultaneous);
        }
    }

    #[test]
    fn alternating_two_sizes_in_same_frame_eliminates_churn() {
        for policy in [Policy::MOBILE, Policy::DESKTOP] {
            let mut h = Harness::new(policy);
            // Two distinct iPhone Pro Max / split-pane sizes alternating every frame.
            let a = [1320, 2868];
            let b = [1320, 2600];
            let mut ids_a = None;
            let mut ids_b = None;
            for _ in 0..30 {
                let ta = h.output(K1, a);
                let tb = h.output(K1, b);
                assert_ne!(ta.id, tb.id);
                assert_eq!(*ids_a.get_or_insert(ta.id), ta.id);
                assert_eq!(*ids_b.get_or_insert(tb.id), tb.id);
                drop((ta, tb));
            }
            assert_eq!(h.output_allocs, 2);
            assert_eq!(h.pool.output_len(), 2);
        }
    }

    #[test]
    fn alternating_four_pane_sizes_on_mobile_reuses_within_budget() {
        let mut h = Harness::new(Policy::MOBILE);
        let sizes = [[1100, 700], [1100, 680], [900, 700], [820, 640]];
        for _ in 0..25 {
            let frame: Vec<_> = sizes.iter().map(|&s| h.output(K1, s)).collect();
            assert_eq!(frame.len(), 4);
            drop(frame);
        }
        assert_eq!(h.output_allocs, 4);
        assert_eq!(h.pool.output_len(), 4);
        assert!(h.pool.cached_pixels() <= Policy::MOBILE.max_pixels);
    }

    #[test]
    fn mobile_memory_stays_bounded_under_resize_spam() {
        // Large full-screen sizes: pixel budget keeps cache at min_outputs (2).
        let mut large = Harness::new(Policy::MOBILE);
        for i in 0..15u32 {
            let out = large.output(K1, [1320 - i * 2, 2868]);
            assert!(large.pool.output_len() <= Policy::MOBILE.max_outputs);
            assert!(
                large.pool.output_len() <= Policy::MOBILE.min_outputs
                    || large.pool.cached_pixels() <= Policy::MOBILE.max_pixels
            );
            assert_eq!(large.pool.output_len(), (i as usize + 1).min(2));
            assert!(large.pool.cached_pixels() <= Policy::MOBILE.max_pixels);
            drop(out);
        }

        // Small sizes: slot cap keeps cache bounded at max_outputs (4).
        let mut small = Harness::new(Policy::MOBILE);
        for i in 0..15u32 {
            let out = small.output(K1, [128 + i, 128]);
            assert!(small.pool.output_len() <= Policy::MOBILE.max_outputs);
            drop(out);
        }
        assert_eq!(small.pool.output_len(), Policy::MOBILE.max_outputs);
    }

    #[test]
    fn never_overwrites_retained_outputs_and_evicts_stale_retained_slot() {
        let mut h = Harness::new(Policy::MOBILE);
        let a = [400, 300];
        let b = [500, 300];
        let c = [600, 300];
        let d = [700, 300];
        let e = [800, 300];

        // Retain `held_a` across many frames; no later call may return its id.
        let held_a = h.output(K1, a);
        let second_a = h.output(K1, a);
        assert_ne!(held_a.id, second_a.id);
        drop(second_a);

        // Fill and exceed max_outputs (4) so `held_a` (LRU, retained) is evicted
        // from the pool while remaining alive externally.
        for _ in 0..10 {
            let tb = h.output(K1, b);
            let tc = h.output(K1, c);
            let td = h.output(K1, d);
            let te = h.output(K1, e);
            for t in [&tb, &tc, &td, &te] {
                assert_ne!(t.id, held_a.id);
            }
            drop((tb, tc, td, te));
        }
        // After initial warmup (held_a, second_a, b, c, d, e = 6), b/c/d/e reuse cleanly!
        assert_eq!(h.output_allocs, 6);
        assert_eq!(Rc::strong_count(&held_a), 1);
        assert_eq!(held_a.size, a);
    }

    #[test]
    fn device_and_format_changes_invalidate_cached_targets() {
        let mut h = Harness::new(Policy::MOBILE);
        let size = [640, 480];
        let k_fmt = Key { device: 1, format: 2 };
        let k_dev = Key { device: 2, format: 2 };

        let t1 = h.output(K1, size);
        let (temp1, _, _) = h.temp(K1, size);
        drop(t1);

        // Same size, same device, different format -> must allocate fresh.
        let t2 = h.output(k_fmt, size);
        let (temp2, _, _) = h.temp(k_fmt, size);
        assert_eq!(h.output_allocs, 2);
        assert_eq!(h.temp_allocs, 2);
        assert_ne!(temp1, temp2);

        // Retain t2 while switching device -> t2 stays intact, new device gets fresh.
        let t3 = h.output(k_dev, size);
        let (temp3, _, _) = h.temp(k_dev, size);
        assert_ne!(t2.id, t3.id);
        assert_ne!(temp2, temp3);
        assert_eq!(t2.key, k_fmt);
        assert_eq!(t3.key, k_dev);
        assert_eq!(h.output_allocs, 3);
        assert_eq!(h.temp_allocs, 3);
    }

    #[test]
    fn exact_dimensions_preserved_and_zero_clamped() {
        let mut h = Harness::new(Policy::DESKTOP);
        let t1 = h.output(K1, [400, 200]);
        drop(t1);
        let t2 = h.output(K1, [200, 400]);
        let t3 = h.output(K1, [400, 201]);
        let t4 = h.output(K1, [399, 200]);
        let t5 = h.output(K1, [0, 50]);
        assert_eq!(t5.size, [1, 50]);
        assert_eq!(h.output_allocs, 5);
        drop((t2, t3, t4, t5));

        // Re-requesting [1, 50] hits the clamped [0, 50] entry.
        let t6 = h.output(K1, [1, 50]);
        assert_eq!(h.output_allocs, 5);
        drop(t6);
    }

    #[test]
    fn two_pass_alternating_sizes_reuses_temp_and_output_with_bounds() {
        let mut h = Harness::new(Policy::MOBILE);
        // Half-res iPhone Pro Max blur targets (~0.95M px each).
        let a = [660, 1434];
        let b = [660, 1200];
        for _ in 0..20 {
            let _ta = h.temp(K1, a);
            let oa = h.output(K1, a);
            let _tb = h.temp(K1, b);
            let ob = h.output(K1, b);
            drop((oa, ob));
        }
        assert_eq!(h.temp_allocs, 2);
        assert_eq!(h.output_allocs, 2);
        assert_eq!(h.pool.temp_len(), 2);
        assert_eq!(h.pool.output_len(), 2);
        assert!(h.pool.cached_pixels() <= Policy::MOBILE.max_pixels);

        // Single-size two-pass allocates only 1 temp.
        let mut single = Harness::new(Policy::MOBILE);
        for _ in 0..10 {
            let _t = single.temp(K1, a);
            let o1 = single.output(K1, a);
            let _t2 = single.temp(K1, a);
            let o2 = single.output(K1, a);
            drop((o1, o2));
        }
        assert_eq!(single.temp_allocs, 1);
        assert_eq!(single.output_allocs, 2);
        assert_eq!(single.pool.temp_len(), 1);

        // Huge full-res two-pass alternating sizes on mobile: only the newest
        // size's temp + output stay cached instead of 4 full-screen targets.
        // `o1` stays alive outside the pool after its slot is evicted.
        let mut huge = Harness::new(Policy::MOBILE);
        let big_a = [1320, 2868];
        let big_b = [1320, 2800];
        let _t1 = huge.temp(K1, big_a);
        let o1 = huge.output(K1, big_a);
        let _t2 = huge.temp(K1, big_b);
        let o2 = huge.output(K1, big_b);
        assert_eq!(huge.pool.temp_len(), 1);
        assert_eq!(huge.pool.output_len(), 1);
        assert!(huge.pool.cached_pixels() <= Policy::MOBILE.max_pixels);
        assert_eq!((Rc::strong_count(&o1), o1.size), (1, big_a));
        drop((o1, o2));
    }

    #[test]
    fn mru_idle_selection_evicts_redundant_burst_copy_first() {
        let policy = Policy {
            min_outputs: 2,
            max_outputs: 3,
            max_temps: 1,
            max_pixels: u64::MAX,
        };
        let mut h = Harness::new(policy);
        let a = [400, 300];
        let b = [500, 300];
        let c = [600, 300];

        // Frame 1 burst: 2 simultaneous outputs of A -> [A1, A2].
        let a1 = h.output(K1, a);
        let a2 = h.output(K1, a);
        drop((a1, a2));

        // Frame 2: B then A (hits MRU A2, leaving A1 as LRU).
        let b1 = h.output(K1, b);
        let a_hit = h.output(K1, a);
        drop((b1, a_hit));

        // Frame 3: A (hits MRU A2 again!), then C arrives -> evicts stale A1, keeps A2/B1/C1!
        let a_hit2 = h.output(K1, a);
        let c1 = h.output(K1, c);
        drop((a_hit2, c1));

        let allocs_after_warmup = h.output_allocs;
        assert_eq!(allocs_after_warmup, 4); // A1, A2, B1, C1

        // Steady frames alternating A, B, C now incur zero allocations.
        for _ in 0..10 {
            let ta = h.output(K1, a);
            let tb = h.output(K1, b);
            let tc = h.output(K1, c);
            drop((ta, tb, tc));
        }
        assert_eq!(h.output_allocs, allocs_after_warmup);
    }

    #[test]
    fn clear_releases_idle_targets_while_preserving_retained_outputs() {
        let mut h = Harness::new(Policy::MOBILE);
        let size = [1320, 2868];
        let retained = h.output(K1, size);
        let idle = h.output(K1, size);
        let _temp = h.temp(K1, size);
        drop(idle);
        assert_eq!(h.pool.output_len(), 2);
        assert_eq!(h.pool.temp_len(), 1);
        assert!(h.pool.cached_pixels() > 0);
        assert_eq!(Rc::strong_count(&retained), 2);

        h.pool.clear();
        assert_eq!(h.pool.output_len(), 0);
        assert_eq!(h.pool.temp_len(), 0);
        assert_eq!(h.pool.cached_pixels(), 0);
        assert_eq!(Rc::strong_count(&retained), 1);

        // Next animation allocates fresh targets and reuses them normally.
        let fresh = h.output(K1, size);
        assert_ne!(fresh.id, retained.id);
        let fresh_id = fresh.id;
        drop(fresh);
        let reused = h.output(K1, size);
        assert_eq!(reused.id, fresh_id);
        drop((retained, reused));
    }

    #[test]
    fn ipad_total_pixels_bounded_across_temps_and_outputs() {
        // 13" iPad full-screen and half-res blur sizes.
        let full = [2064, 2752];
        let half = [1032, 1376];
        let small = [900, 700];

        // Small outputs fill the budget, then a full-screen temp arrives:
        // idle small outputs must make room for it.
        let mut h = Harness::new(Policy::MOBILE);
        for s in [[900, 700], [880, 700], [860, 700], [840, 700]] {
            drop(h.output(K1, s));
        }
        h.temp(K1, full);
        h.assert_bounded(full);
        assert!(h.pool.cached_pixels() <= Policy::MOBILE.max_pixels);

        // Two half-res temps, then two full-screen in-flight outputs: the
        // stale half-res temps go; the 2 full outputs remain (the floor).
        let mut h = Harness::new(Policy::MOBILE);
        h.temp(K1, half);
        h.temp(K1, [1032, 1300]);
        assert_eq!(h.pool.temp_len(), 2);
        let o1 = h.output(K1, full);
        let o2 = h.output(K1, full);
        h.assert_bounded(full);
        assert_eq!((h.pool.output_len(), h.pool.temp_len()), (2, 0));
        drop((o1, o2));

        // Mixed resize/two-pass spam never exceeds the global bound.
        let mut h = Harness::new(Policy::MOBILE);
        let mut held = Vec::new();
        for i in 0..40u32 {
            let size = match i % 4 {
                0 => full,
                1 => half,
                2 => small,
                _ => [full[0] - i, full[1]],
            };
            h.temp(K1, size);
            h.assert_bounded(size);
            held.push(h.output(K1, size));
            h.assert_bounded(size);
            if held.len() > 2 {
                held.remove(0);
            }
        }
    }

    #[test]
    fn desktop_resize_spam_evicts_stale_4k_outputs() {
        let mut h = Harness::new(Policy::DESKTOP);
        // Live window resize near 4K: a new size every frame, previous frame's
        // output still in flight.
        let mut prev = None;
        let mut size = [3840, 2160];
        for i in 0..30u32 {
            size = [3840 - i * 7, 2160 - i * 3];
            h.temp(K1, size);
            let out = h.output(K1, size);
            h.assert_bounded(size);
            assert!(h.pool.output_len() <= 3, "frame {i}: {} outputs", h.pool.output_len());
            prev = Some(out);
        }
        assert!(h.pool.cached_pixels() <= Policy::DESKTOP.max_pixels);

        // Settled size with 2 in flight: one extra alloc, then zero.
        let mut prev = prev.unwrap();
        for _ in 0..2 {
            prev = h.output(K1, size);
        }
        let settled = h.output_allocs;
        for _ in 0..20 {
            let next = h.output(K1, size);
            assert_ne!(next.id, prev.id);
            prev = next;
        }
        assert_eq!(h.output_allocs, settled);
    }

    #[test]
    fn two_in_flight_same_size_survives_pixel_pressure() {
        // Full-screen 13" iPad and 4K desktop: 2 outputs + 1 temp exceed the
        // budget, yet steady two-pass frames with 2 in flight never allocate.
        for (policy, size) in [(Policy::MOBILE, [2064, 2752]), (Policy::DESKTOP, [3840, 2160])] {
            let mut h = Harness::new(policy);
            let mut prev: Option<Rc<FakeTex>> = None;
            for _ in 0..20 {
                h.temp(K1, size);
                let out = h.output(K1, size);
                if let Some(p) = &prev {
                    assert_ne!(out.id, p.id);
                }
                prev = Some(out);
            }
            assert_eq!((h.output_allocs, h.temp_allocs), (2, 1));
        }
    }

    #[test]
    fn current_policy_invariants_hold() {
        let p = Policy::CURRENT;
        assert!(p.min_outputs >= 2);
        assert!(p.min_outputs <= p.max_outputs);
        assert!(p.max_temps >= 2);
        assert!(p.max_pixels >= 8_000_000);
    }
}
