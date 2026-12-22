//! Cache embedded Mac glyphs at the exact FreeType strike used for drawing.

/// The Apple grid renderer calls set_char_size in 1/64 pixel units at 72 dpi.
/// Keep the original density for positioning and use this size for the mask.
pub(crate) fn strike_pixels(font_size: f32, density: f32) -> f32 {
    (font_size * density * 64.).round() / 64.
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn zoom_reuses_identical_strikes_without_changing_the_freetype_size() {
        for backing in [1., 1.5, 2., 3.] {
            let mut original = HashSet::new();
            let mut masks = HashSet::new();
            let mut sizes = HashSet::new();
            for step in 1..=1600 {
                let zoom = step as f32 / 400.;
                let density = (backing * zoom * 2.).ceil().max(2.) / (2. * zoom);
                let font = 15. * zoom;
                let strike = strike_pixels(font, density);
                let units = (font * density * 64.).round() as isize;
                assert_eq!((strike * 64.).round() as isize, units);
                original.insert((font.to_bits(), density.to_bits()));
                masks.insert(strike.to_bits());
                sizes.insert(units);
            }
            assert_eq!(masks.len(), sizes.len());
            assert_eq!(masks.len(), (backing * 8.) as usize - 1);
            eprintln!(
                "{backing}x backing: {} input pairs, {} strikes",
                original.len(),
                masks.len()
            );
        }
    }

    #[test]
    fn adjacent_fractional_sizes_stay_distinct() {
        assert_eq!(strike_pixels(12., 2.), 24.);
        assert_eq!(strike_pixels(12. + 1. / 128., 2.), 24. + 1. / 64.);
        assert_eq!(strike_pixels(12. + 1. / 256., 2.), 24. + 1. / 64.);
    }
}
