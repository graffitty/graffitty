//! Resolve pane attachments and picking on the sheet before camera projection.
//! Pass visible panes in paint order. Equal z values keep their sibling order.
use glam::{Affine2, Vec2};

pub struct PaneLayer<K> {
    pub key: K,
    pub z: i32,
    size: Vec2,
    transform: Affine2,
    inverse: Affine2,
}

impl<K> PaneLayer<K> {
    pub fn new(key: K, z: i32, size: Vec2, transform: Affine2) -> Option<Self> {
        if !size.is_finite()
            || size.min_element() <= 0.
            || !transform.is_finite()
            || transform.matrix2.determinant() == 0.
        {
            return None;
        }
        let inverse = transform.inverse();
        inverse.is_finite().then_some(Self {
            key,
            z,
            size,
            transform,
            inverse,
        })
    }

    pub fn contains(&self, point: Vec2) -> bool {
        let local = self.inverse.transform_point2(point);
        local.cmpge(Vec2::ZERO).all() && local.cmplt(self.size).all()
    }

    pub fn header_center(&self, height: f32) -> Vec2 {
        self.transform
            .transform_point2(Vec2::new(self.size.x, height) * 0.5)
    }
}

pub struct PaneStack<K>(Vec<PaneLayer<K>>);

impl<K> PaneStack<K> {
    pub fn new(mut layers: Vec<PaneLayer<K>>) -> Self {
        layers.sort_by_key(|layer| layer.z);
        Self(layers)
    }

    pub(crate) fn replace(&mut self, layers: impl Iterator<Item = PaneLayer<K>>) {
        self.0.clear();
        self.0.extend(layers);
        self.0.sort_by_key(|layer| layer.z);
    }

    pub fn pick(&self, point: Vec2) -> Option<&K> {
        self.0
            .iter()
            .rev()
            .find(|layer| layer.contains(point))
            .map(|layer| &layer.key)
    }

    /// A strip belongs to its pane only while the header anchor is exposed.
    pub fn exposed_headers(&self, height: f32) -> impl Iterator<Item = &K> {
        self.0.iter().enumerate().filter_map(move |(index, layer)| {
            let anchor = layer.header_center(height);
            (layer.contains(anchor)
                && !self.0[index + 1..].iter().any(|over| over.contains(anchor)))
            .then_some(&layer.key)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn pane(id: u8, z: i32, at: Vec2) -> PaneLayer<u8> {
        PaneLayer::new(id, z, Vec2::splat(100.), Affine2::from_translation(at)).unwrap()
    }

    #[test]
    fn picking_and_header_visibility_follow_z_then_sibling_order() {
        let stack = PaneStack::new(vec![
            pane(1, 1, Vec2::ZERO),
            pane(2, 0, Vec2::ZERO),
            pane(3, 1, Vec2::X * 50.),
        ]);
        assert_eq!(stack.pick(Vec2::new(49., 10.)), Some(&1));
        assert_eq!(stack.pick(Vec2::new(50., 10.)), Some(&3));
        assert_eq!(stack.pick(Vec2::new(150., 10.)), None);
        assert_eq!(stack.exposed_headers(20.).copied().collect::<Vec<_>>(), [3]);
    }

    #[test]
    fn hiding_front_pages_reveals_the_newest_remaining_sibling() {
        let point = Vec2::new(50., 10.);
        let mut stack = PaneStack::new(vec![
            pane(0, 1, Vec2::ZERO), pane(1, 0, Vec2::ZERO), pane(2, 0, Vec2::ZERO),
        ]);
        for (front, remaining) in [(0, 2), (2, 1), (1, 0)] {
            assert_eq!(stack.pick(point), Some(&front));
            assert_eq!(stack.exposed_headers(20.).copied().collect::<Vec<_>>(), [front]);
            stack.replace((1..=remaining).map(|id| pane(id, 0, Vec2::ZERO)));
        }
        assert_eq!(stack.pick(point), None);
        assert_eq!(stack.exposed_headers(20.).count(), 0);
    }

    #[test]
    fn transformed_header_is_picked_in_local_coordinates() {
        let xf = Affine2::from_scale_angle_translation(Vec2::splat(1.5), 0.3, Vec2::new(50., 60.));
        let layer = PaneLayer::new(1, 0, Vec2::splat(100.), xf).unwrap();
        let anchor = layer.header_center(20.);
        let stack = PaneStack::new(vec![layer, pane(2, 0, anchor - Vec2::ONE)]);
        assert_eq!(stack.pick(anchor), Some(&2));
        assert_eq!(stack.exposed_headers(20.).copied().collect::<Vec<_>>(), [2]);
        assert!(PaneLayer::new(3, 0, Vec2::ONE, Affine2::from_scale(Vec2::ZERO)).is_none());
    }
}
