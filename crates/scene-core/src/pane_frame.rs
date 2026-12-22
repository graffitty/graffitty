//! Retained sheet geometry. Camera motion only changes how the sheet is projected.
use crate::pane_stack::{PaneLayer, PaneStack};
use glam::{Affine2, Vec2};
use std::{collections::HashMap, hash::Hash};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PaneSample<K> {
    pub key: K,
    pub z: i32,
    pub size: Vec2,
    pub transform: Affine2,
}

impl<K> PaneSample<K> {
    pub fn bounds(&self) -> [f32; 4] {
        let x = self.transform.matrix2.x_axis * self.size.x;
        let y = self.transform.matrix2.y_axis * self.size.y;
        let lo = self.transform.translation + x.min(Vec2::ZERO) + y.min(Vec2::ZERO);
        let extent = x.abs() + y.abs();
        [lo.x, lo.y, extent.x, extent.y]
    }
}

pub struct PaneFrame<K> {
    samples: Vec<PaneSample<K>>,
    indices: HashMap<K, usize>,
    stack: PaneStack<K>,
    generation: u64,
}

impl<K> Default for PaneFrame<K> {
    fn default() -> Self {
        Self {
            samples: vec![],
            indices: HashMap::new(),
            stack: PaneStack::new(vec![]),
            generation: 0,
        }
    }
}

impl<K: Copy + Eq + Hash> PaneFrame<K> {
    /// Samples arrive in sibling order. Keep the inverse transforms and paint
    /// order until a pane moves, changes depth, appears or disappears.
    pub fn update(&mut self, samples: impl IntoIterator<Item = PaneSample<K>>) -> bool {
        let mut changed = false;
        let mut count = 0;
        for sample in samples {
            if let Some(previous) = self.samples.get_mut(count) {
                if *previous != sample {
                    *previous = sample;
                    changed = true;
                }
            } else {
                self.samples.push(sample);
                changed = true;
            }
            count += 1;
        }
        if !changed && count == self.samples.len() {
            return false;
        }
        self.samples.truncate(count);
        self.indices.clear();
        self.stack
            .replace(self.samples.iter().enumerate().filter_map(|(i, s)| {
                self.indices.insert(s.key, i);
                PaneLayer::new(s.key, s.z, s.size, s.transform)
            }));
        self.generation = self.generation.wrapping_add(1);
        true
    }
    pub fn generation(&self) -> u64 {
        self.generation
    }
    pub fn samples(&self) -> &[PaneSample<K>] {
        &self.samples
    }
    pub fn sample(&self, key: K) -> Option<&PaneSample<K>> {
        self.indices.get(&key).map(|&i| &self.samples[i])
    }
    pub fn stack(&self) -> &PaneStack<K> {
        &self.stack
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unchanged_frames_reuse_geometry_and_same_frame_mutations_are_visible() {
        let mut frame = PaneFrame::default();
        let a = PaneSample {
            key: 1,
            z: 0,
            size: Vec2::splat(50.),
            transform: Affine2::IDENTITY,
        };
        let b = PaneSample { key: 2, ..a };
        assert!(frame.update([a, b]));
        for _ in 0..100 {
            assert!(!frame.update([a, b]));
        }
        assert_eq!(frame.generation(), 1);
        assert_eq!(frame.stack().pick(Vec2::ONE), Some(&2));
        assert!(frame.update([b, a]));
        assert_eq!(frame.stack().pick(Vec2::ONE), Some(&1));
        let moved = PaneSample {
            transform: Affine2::from_translation(Vec2::new(50., 0.)),
            ..a
        };
        assert!(frame.update([b, moved]));
        assert_eq!(frame.sample(1).unwrap().bounds(), [50., 0., 50., 50.]);
        assert_eq!(frame.stack().pick(Vec2::ONE), Some(&2));
        assert!(frame.update([moved]));
        assert!(frame.sample(2).is_none());
        assert_eq!(frame.stack().pick(Vec2::ONE), None);
    }

    #[test]
    fn bounds_cover_flipped_and_rotated_axes() {
        let sample = PaneSample {
            key: 0,
            z: 0,
            size: Vec2::new(10., 20.),
            transform: Affine2::from_cols(Vec2::Y, -Vec2::X, Vec2::new(50., 60.)),
        };
        assert_eq!(sample.bounds(), [30., 60., 20., 10.]);
    }
}
