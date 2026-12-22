use crate::AppleTextSystem;
use gpui::{GlyphTreatment, PlatformTextSystem, Point, RenderGlyphParams, TextSystem, font, px};
use std::{borrow::Cow, collections::HashSet, sync::Arc};

#[test]
fn terminal_zoom_reuses_masks_with_identical_pixels_and_bearings() {
    let apple = Arc::new(AppleTextSystem::new());
    let system = TextSystem::new(apple.clone());
    let face = include_bytes!(
        "../../../frontends/godot/extension/fonts/JetBrainsMonoNerdFont-Regular.ttf"
    );
    system.add_fonts(vec![Cow::Borrowed(face)]).unwrap();
    let font_id = apple.font_id(&font("JetBrainsMono Nerd Font")).unwrap();
    assert!(apple.has_grid_mask(font_id));
    for ch in ['A', 'é', 'j'] {
        let glyph_id = apple.glyph_for_char(font_id, ch).unwrap();
        let mut strikes = HashSet::new();
        for i in 1..=400 {
            let zoom = i as f32 / 100.;
            let font_size = px(15. * zoom);
            let density = (4. * zoom).ceil().max(2.) / (2. * zoom);
            let original = RenderGlyphParams {
                font_id,
                glyph_id,
                font_size,
                scale_factor: density,
                subpixel_variant: Point::default(),
                is_emoji: false,
                subpixel_rendering: false,
                dilation: 0,
                grid_mask: true,
                treatment: GlyphTreatment::Fill,
            };
            let bounds = apple.glyph_raster_bounds(&original).unwrap();
            let raw = apple.rasterize_glyph(&original, bounds).unwrap().1;
            let (actual, mask) = system
                .grid_glyph_mask(font_id, glyph_id, font_size, density)
                .unwrap();
            assert_eq!(bounds, actual);
            assert_eq!(raw.as_slice(), &*mask);
            strikes.insert(mask.as_ptr());
        }
        // On a 2x display the sheet densities range from 1 to 8 in half steps.
        assert_eq!(strikes.len(), 15);
    }
}
