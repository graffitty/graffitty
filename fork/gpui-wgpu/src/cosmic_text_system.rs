use anyhow::{Context as _, Ok, Result};
use collections::HashMap;
use cosmic_text::{
    Attrs, AttrsList, Ellipsize, Family, Font as CosmicTextFont,
    FontFeatures as CosmicFontFeatures, FontSystem, ShapeBuffer, ShapeLine, Stretch, Style, Weight,
};
use gpui::{
    Bounds, DevicePixels, FallbackFontClass, Font, FontFallbacks, FontFeatures, FontId,
    FontMetrics, FontRun, FontVariations, GlyphId, IsZero as _, LineLayout, MissingGlyph,
    MissingGlyphSink, Pixels, PlatformTextSystem, RenderGlyphParams, SUBPIXEL_VARIANTS_X,
    SUBPIXEL_VARIANTS_Y, ShapedGlyph, ShapedRun, SharedString, Size, TextRenderingMode, point, size,
};

use itertools::Itertools;
use parking_lot::RwLock;
use smallvec::SmallVec;
use std::{borrow::Cow, ops::Range, sync::Arc};
use swash::{
    scale::{Render, ScaleContext, Source, StrikeWith},
    zeno::{Format, Vector},
};
use unicode_segmentation::UnicodeSegmentation;

pub struct CosmicTextSystem(RwLock<CosmicTextSystemState>);

/// Swash composites COLR layers over transparent black. Restore straight
/// color before the atlas applies alpha. Bitmap strikes already use it.
fn glyph_to_bgra(source: Source, data: &mut [u8]) {
    for pixel in data.chunks_exact_mut(4) {
        if matches!(source, Source::ColorOutline(_)) {
            gpui::swap_rgba_pa_to_bgra(pixel);
        } else {
            pixel.swap(0, 2);
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct FontKey {
    family: SharedString,
    features: FontFeatures,
    variations: FontVariations,
    fallbacks: Option<FontFallbacks>,
}

impl FontKey {
    fn new(
        family: SharedString,
        features: FontFeatures,
        variations: FontVariations,
        fallbacks: Option<FontFallbacks>,
    ) -> Self {
        Self {
            family,
            features,
            variations,
            fallbacks,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct LoadedFontKey {
    database_id: cosmic_text::fontdb::ID,
    font: FontKey,
}

// Cosmic shapes at font units before layout_to_buffer applies a pixel size.
// Keep the size-independent result for short, single-face terminal runs.
const SHAPE_SETS: usize = 512;
const SHAPE_WAYS: usize = 4;
const SHAPE_SET_BYTES: usize = 128;

struct RunShape {
    text: Box<str>,
    font: FontId,
    line: Arc<ShapeLine>,
}

struct CosmicTextSystemState {
    shapes: Vec<Option<RunShape>>,
    font_system: FontSystem,
    scratch: ShapeBuffer,
    swash_scale_context: ScaleContext,
    pending_glyph_images: HashMap<RenderGlyphParams, swash::scale::image::Image>,
    /// Contains all already loaded fonts, including all faces. Indexed by `FontId`.
    loaded_fonts: Vec<LoadedFont>,
    loaded_font_ids_by_key: HashMap<LoadedFontKey, FontId>,
    /// Caches the `FontId`s associated with a specific family to avoid iterating the font database
    /// for every font face in a family.
    font_ids_by_family_cache: HashMap<FontKey, SmallVec<[FontId; 4]>>,
    /// Fallback families may lack Latin `'m'` (emoji, symbol and script fonts);
    /// keep them cached separately from primary candidates.
    fallback_font_ids_by_family_cache: HashMap<FontKey, SmallVec<[FontId; 4]>>,
    system_font_fallback: String,
    missing_glyph_sink: Option<Arc<dyn MissingGlyphSink>>,
}

struct LoadedFont {
    font: Arc<CosmicTextFont>,
    features: CosmicFontFeatures,
    normalized_coords: SmallVec<[swash::NormalizedCoord; 4]>,
    is_known_emoji_font: bool,
    /// resolved at load time so `layout_line` shares one chain across faces.
    /// `Arc` keeps clone cheap on the per-run hot path.
    user_fallback_chain: Arc<[(FontId, SharedString)]>,
}

struct FontMatchProperties {
    primary_family_name: SharedString,
    stretch: Stretch,
    style: Style,
    weight: Weight,
    features: CosmicFontFeatures,
    fallback_chain: Arc<[(FontId, SharedString)]>,
}

impl FontMatchProperties {
    fn attributes<'a>(&'a self, font_id: FontId, family_name: &'a str) -> Attrs<'a> {
        Attrs::new()
            .metadata(font_id.0)
            .family(Family::Name(family_name))
            .stretch(self.stretch)
            .style(self.style)
            .weight(self.weight)
            .font_features(self.features.clone())
    }
}

impl CosmicTextSystem {
    /// Returns the selected face's weight and style, which may differ from the request.
    pub fn font_weight_and_style(
        &self,
        font_id: FontId,
    ) -> Result<(gpui::FontWeight, gpui::FontStyle)> {
        let state = self.0.read();
        let font = state
            .loaded_fonts
            .get(font_id.0)
            .context("invalid font ID")?;
        let face = state
            .font_system
            .db()
            .face(font.font.id())
            .context("font face not found")?;
        let style = match face.style {
            cosmic_text::Style::Normal => gpui::FontStyle::Normal,
            cosmic_text::Style::Italic => gpui::FontStyle::Italic,
            cosmic_text::Style::Oblique => gpui::FontStyle::Oblique,
        };
        Ok((gpui::FontWeight(face.weight.0 as f32), style))
    }

    /// Builds reports for unresolved source indices after an outer text system
    /// has applied its own fallback.
    pub fn missing_glyphs(
        &self,
        text: &str,
        font_runs: &[FontRun],
        missing_text_indices: impl IntoIterator<Item = usize>,
    ) -> Vec<MissingGlyph> {
        self.0
            .read()
            .missing_glyphs(text, font_runs, missing_text_indices)
    }

    /// Release cached shaping data without unloading the active fonts.
    pub fn clear_run_shapes(&self) {
        self.0.write().shapes = Vec::new();
    }

    pub fn new(system_font_fallback: &str) -> Self {
        let font_system = FontSystem::new();

        Self(RwLock::new(CosmicTextSystemState {
            font_system,
            shapes: Vec::new(),
            scratch: ShapeBuffer::default(),
            swash_scale_context: ScaleContext::new(),
            pending_glyph_images: HashMap::default(),
            loaded_fonts: Vec::new(),
            loaded_font_ids_by_key: HashMap::default(),
            font_ids_by_family_cache: HashMap::default(),
            fallback_font_ids_by_family_cache: HashMap::default(),
            system_font_fallback: system_font_fallback.to_string(),
            missing_glyph_sink: None,
        }))
    }

    pub fn new_without_system_fonts(system_font_fallback: &str) -> Self {
        let font_system = FontSystem::new_with_locale_and_db(
            "en-US".to_string(),
            cosmic_text::fontdb::Database::new(),
        );

        Self(RwLock::new(CosmicTextSystemState {
            font_system,
            shapes: Vec::new(),
            scratch: ShapeBuffer::default(),
            swash_scale_context: ScaleContext::new(),
            pending_glyph_images: HashMap::default(),
            loaded_fonts: Vec::new(),
            loaded_font_ids_by_key: HashMap::default(),
            font_ids_by_family_cache: HashMap::default(),
            fallback_font_ids_by_family_cache: HashMap::default(),
            system_font_fallback: system_font_fallback.to_string(),
            missing_glyph_sink: None,
        }))
    }
}

impl PlatformTextSystem for CosmicTextSystem {
    fn add_fonts(&self, fonts: Vec<Cow<'static, [u8]>>) -> Result<()> {
        self.0.write().add_fonts(fonts)
    }

    fn set_missing_glyph_sink(&self, sink: Option<Arc<dyn MissingGlyphSink>>) {
        self.0.write().missing_glyph_sink = sink;
    }

    fn all_font_names(&self) -> Vec<String> {
        let mut result = self
            .0
            .read()
            .font_system
            .db()
            .faces()
            .filter_map(|face| face.families.first().map(|family| family.0.clone()))
            .collect_vec();
        result.sort_unstable();
        result.dedup();
        result
    }

    fn font_id(&self, font: &Font) -> Result<FontId> {
        let mut state = self.0.write();
        let key = FontKey::new(
            font.family.clone(),
            font.features.clone(),
            font.variations.clone(),
            font.fallbacks.clone(),
        );
        let candidates = if let Some(font_ids) = state.font_ids_by_family_cache.get(&key) {
            font_ids.as_slice()
        } else {
            let font_ids = state.load_family(
                &font.family,
                &font.features,
                &font.variations,
                font.fallbacks.as_ref(),
            )?;
            state.font_ids_by_family_cache.insert(key.clone(), font_ids);
            state.font_ids_by_family_cache[&key].as_ref()
        };

        let ix = find_best_match(font, candidates, &state)?;

        Ok(candidates[ix])
    }

    fn prewarm_fonts(&self, font_ids: &[FontId]) {
        self.0.write().prewarm_fonts(font_ids);
    }

    fn font_metrics(&self, font_id: FontId) -> FontMetrics {
        let lock = self.0.read();
        let loaded = lock.loaded_font(font_id);
        let metrics = loaded.font.as_swash().metrics(&loaded.normalized_coords);

        FontMetrics {
            units_per_em: metrics.units_per_em as u32,
            ascent: metrics.ascent,
            descent: -metrics.descent,
            line_gap: metrics.leading,
            underline_position: metrics.underline_offset,
            underline_thickness: metrics.stroke_size,
            cap_height: metrics.cap_height,
            x_height: metrics.x_height,
            bounding_box: Bounds {
                origin: point(0.0, 0.0),
                size: size(metrics.max_width, metrics.ascent + metrics.descent),
            },
        }
    }

    fn typographic_bounds(&self, font_id: FontId, glyph_id: GlyphId) -> Result<Bounds<f32>> {
        let lock = self.0.read();
        let loaded = lock.loaded_font(font_id);
        let glyph_metrics = loaded.font.as_swash().glyph_metrics(&loaded.normalized_coords);
        let glyph_id = glyph_id.0 as u16;
        Ok(Bounds {
            origin: point(0.0, 0.0),
            size: size(
                glyph_metrics.advance_width(glyph_id),
                glyph_metrics.advance_height(glyph_id),
            ),
        })
    }

    fn advance(&self, font_id: FontId, glyph_id: GlyphId) -> Result<Size<f32>> {
        self.0.read().advance(font_id, glyph_id)
    }

    fn glyph_for_char(&self, font_id: FontId, ch: char) -> Option<GlyphId> {
        self.0.read().glyph_for_char(font_id, ch)
    }

    fn glyph_raster_bounds(&self, params: &RenderGlyphParams) -> Result<Bounds<DevicePixels>> {
        self.0.write().raster_bounds(params)
    }

    fn rasterize_glyph(
        &self,
        params: &RenderGlyphParams,
        raster_bounds: Bounds<DevicePixels>,
    ) -> Result<(Size<DevicePixels>, Vec<u8>)> {
        self.0.write().rasterize_glyph(params, raster_bounds)
    }

    fn layout_line(&self, text: &str, font_size: Pixels, runs: &[FontRun]) -> LineLayout {
        self.0.write().layout_line(text, font_size, runs)
    }

    fn recommended_rendering_mode(
        &self,
        _font_id: FontId,
        _font_size: Pixels,
    ) -> TextRenderingMode {
        TextRenderingMode::Subpixel
    }
}

impl CosmicTextSystemState {
    fn loaded_font(&self, font_id: FontId) -> &LoadedFont {
        &self.loaded_fonts[font_id.0]
    }

    fn font_match_properties(&self, font_id: FontId) -> Option<FontMatchProperties> {
        let loaded_font = self.loaded_font(font_id);
        let Some(face) = self.font_system.db().face(loaded_font.font.id()) else {
            log::warn!("font face not found in database for font_id {:?}", font_id);
            return None;
        };
        let Some(first_family) = face.families.first() else {
            log::warn!("font face has no family names for font_id {:?}", font_id);
            return None;
        };

        Some(FontMatchProperties {
            primary_family_name: first_family.0.clone().into(),
            stretch: face.stretch,
            style: face.style,
            weight: face.weight,
            features: loaded_font.features.clone(),
            fallback_chain: Arc::clone(&loaded_font.user_fallback_chain),
        })
    }

    fn prewarm_fonts(&mut self, font_ids: &[FontId]) {
        for &font_id in font_ids {
            let Some(properties) = self.font_match_properties(font_id) else {
                continue;
            };
            let primary_attributes =
                properties.attributes(font_id, &properties.primary_family_name);
            self.font_system.get_font_matches(&primary_attributes);

            for (fallback_id, fallback_name) in &*properties.fallback_chain {
                let fallback_attributes = properties.attributes(*fallback_id, fallback_name);
                self.font_system.get_font_matches(&fallback_attributes);
            }
        }
    }

    #[profiling::function]
    fn add_fonts(&mut self, fonts: Vec<Cow<'static, [u8]>>) -> Result<()> {
        self.shapes.clear();
        self.font_ids_by_family_cache.clear();
        self.fallback_font_ids_by_family_cache.clear();
        let db = self.font_system.db_mut();
        for bytes in fonts {
            let added = db.load_font_source(cosmic_text::fontdb::Source::Binary(Arc::new(bytes)));
            if added.is_empty() {
                anyhow::bail!("font database accepted no faces from font bytes");
            }
            // Replace any earlier face with the same family + style/weight/stretch
            // so a newly loaded server font (e.g. NotoColorEmoji.ttf) always takes
            // precedence over a preloaded system font of the same family name.
            let mut replace = Vec::new();
            for &new_id in &added {
                let Some(new_face) = db.face(new_id) else {
                    continue;
                };
                let new_families: SmallVec<[&str; 4]> =
                    new_face.families.iter().map(|(n, _)| n.as_str()).collect();
                let (weight, style, stretch) = (new_face.weight, new_face.style, new_face.stretch);
                for existing in db.faces() {
                    if added.contains(&existing.id) {
                        continue;
                    }
                    if existing.weight == weight
                        && existing.style == style
                        && existing.stretch == stretch
                        && existing
                            .families
                            .iter()
                            .any(|(n, _)| new_families.contains(&n.as_str()))
                    {
                        replace.push(existing.id);
                    }
                }
            }
            for old_id in replace {
                db.remove_face(old_id);
            }
        }
        Ok(())
    }

    #[profiling::function]
    fn load_family(
        &mut self,
        name: &str,
        features: &FontFeatures,
        variations: &FontVariations,
        fallbacks: Option<&FontFallbacks>,
    ) -> Result<SmallVec<[FontId; 4]>> {
        self.load_family_inner(name, features, variations, fallbacks, true)
    }

    fn load_family_inner(
        &mut self,
        name: &str,
        features: &FontFeatures,
        variations: &FontVariations,
        fallbacks: Option<&FontFallbacks>,
        require_latin_m: bool,
    ) -> Result<SmallVec<[FontId; 4]>> {
        let loaded_font_key = FontKey::new(
            SharedString::from(name.to_owned()),
            features.clone(),
            variations.clone(),
            fallbacks.cloned(),
        );

        // recurse with `fallbacks = None` so a fallback family cannot pull in
        // another chain. missing fallback families are dropped so a typo in
        // settings still lets the primary family load.
        let user_fallback_chain: Arc<[(FontId, SharedString)]> = match fallbacks {
            Some(fallbacks) if !fallbacks.fallback_list().is_empty() => {
                let mut chain: Vec<(FontId, SharedString)> = Vec::new();
                for fallback_name in fallbacks.fallback_list() {
                    let fb_key = FontKey::new(
                        SharedString::from(fallback_name.clone()),
                        features.clone(),
                        variations.clone(),
                        None,
                    );
                    let fb_ids = if let Some(cached) =
                        self.fallback_font_ids_by_family_cache.get(&fb_key)
                    {
                        cached.clone()
                    } else {
                        let loaded = self.load_family_inner(
                            fallback_name,
                            features,
                            variations,
                            None,
                            false,
                        )?;
                        self.fallback_font_ids_by_family_cache
                            .insert(fb_key.clone(), loaded.clone());
                        loaded
                    };
                    let Some(&fb_id) = fb_ids.first() else {
                        continue;
                    };
                    let db_id = self.loaded_fonts[fb_id.0].font.id();
                    if let Some(face) = self.font_system.db().face(db_id)
                        && let Some(family) = face.families.first()
                    {
                        chain.push((fb_id, SharedString::from(family.0.clone())));
                    }
                }
                Arc::from(chain)
            }
            _ => Arc::from(Vec::new()),
        };

        let name = gpui::font_name_with_fallbacks(name, &self.system_font_fallback);

        let families = self
            .font_system
            .db()
            .faces()
            .filter(|face| face.families.iter().any(|family| *name == family.0))
            .map(|face| (face.id, face.post_script_name.clone()))
            .collect::<SmallVec<[_; 4]>>();

        let cosmic_features = cosmic_font_features(features)?;

        let mut loaded_font_ids = SmallVec::new();
        for (database_id, postscript_name) in families {
            let key = LoadedFontKey {
                database_id,
                font: loaded_font_key.clone(),
            };
            if let Some(&font_id) = self.loaded_font_ids_by_key.get(&key) {
                self.loaded_fonts[font_id.0].user_fallback_chain = Arc::clone(&user_fallback_chain);
                loaded_font_ids.push(font_id);
                continue;
            }

            let cosmic_weight = variations
                .tag_value_list()
                .iter()
                .find(|(tag, _)| tag == "wght")
                .map_or(cosmic_text::Weight::NORMAL, |(_, v)| {
                    cosmic_text::Weight(v.round().clamp(1.0, 1000.0) as u16)
                });
            let font = self
                .font_system
                .get_font(database_id, cosmic_weight)
                .context("Could not load font")?;

            // HACK: To let the storybook run and render Windows caption icons. We should actually do better font fallback.
            let allowed_bad_font_names = [
                "SegoeFluentIcons", // NOTE: Segoe fluent icons postscript name is inconsistent
                "Segoe Fluent Icons",
            ];

            // This only decides whether a face can be a primary font. The
            // editor measures layout with the width of 'm' and would panic
            // without it.
            //
            // Don't remove the face from the font database. Arabic, Devanagari
            // and emoji fonts often have no Latin glyphs, and they are exactly
            // what cosmic-text falls back to when the primary font lacks a
            // glyph.
            if require_latin_m
                && font.as_swash().charmap().map('m') == 0
                && !allowed_bad_font_names.contains(&postscript_name.as_str())
            {
                continue;
            };

            let normalized_coords: SmallVec<[swash::NormalizedCoord; 4]> = if variations.is_empty() {
                SmallVec::new()
            } else {
                font.as_swash()
                    .variations()
                    .normalized_coords(variations.tag_value_list().iter().filter_map(|(t, v)| {
                        let bytes: [u8; 4] = t.as_bytes().try_into().ok()?;
                        Some((swash::Tag::from_be_bytes(bytes), *v))
                    }))
                    .collect()
            };
            let font_id = FontId(self.loaded_fonts.len());
            loaded_font_ids.push(font_id);
            let is_known_emoji_font = is_emoji_font(&font, &postscript_name);
            self.loaded_fonts.push(LoadedFont {
                font,
                features: cosmic_features.clone(),
                normalized_coords,
                is_known_emoji_font,
                user_fallback_chain: Arc::clone(&user_fallback_chain),
            });
            self.loaded_font_ids_by_key.insert(key, font_id);
        }

        Ok(loaded_font_ids)
    }

    fn advance(&self, font_id: FontId, glyph_id: GlyphId) -> Result<Size<f32>> {
        let loaded = self.loaded_font(font_id);
        let glyph_metrics = loaded.font.as_swash().glyph_metrics(&loaded.normalized_coords);
        Ok(Size {
            width: glyph_metrics.advance_width(glyph_id.0 as u16),
            height: glyph_metrics.advance_height(glyph_id.0 as u16),
        })
    }

    fn glyph_for_char(&self, font_id: FontId, ch: char) -> Option<GlyphId> {
        let glyph_id = self.loaded_font(font_id).font.as_swash().charmap().map(ch);
        if glyph_id == 0 {
            None
        } else {
            Some(GlyphId(glyph_id.into()))
        }
    }

    fn raster_bounds(&mut self, params: &RenderGlyphParams) -> Result<Bounds<DevicePixels>> {
        let image = self.render_glyph_image(params)?;
        let bounds = Bounds {
            origin: point(image.placement.left.into(), (-image.placement.top).into()),
            size: size(image.placement.width.into(), image.placement.height.into()),
        };
        if !bounds.is_zero() {
            self.pending_glyph_images.insert(params.clone(), image);
        }
        Ok(bounds)
    }

    #[profiling::function]
    fn rasterize_glyph(
        &mut self,
        params: &RenderGlyphParams,
        glyph_bounds: Bounds<DevicePixels>,
    ) -> Result<(Size<DevicePixels>, Vec<u8>)> {
        if glyph_bounds.size.width.0 == 0 || glyph_bounds.size.height.0 == 0 {
            anyhow::bail!("glyph bounds are empty");
        }

        let mut image = match self.pending_glyph_images.remove(params) {
            Some(image) => image,
            None => self.render_glyph_image(params)?,
        };
        let bitmap_size = glyph_bounds.size;
        match image.content {
            swash::scale::image::Content::Color | swash::scale::image::Content::SubpixelMask => {
                glyph_to_bgra(image.source, &mut image.data);
                Ok((bitmap_size, image.data))
            }
            swash::scale::image::Content::Mask => {
                if params.subpixel_rendering {
                    // We must always return RGBA data when subpixel rendering is requested.
                    let expanded = image.data.iter().flat_map(|&a| [a, a, a, a]).collect();
                    Ok((bitmap_size, expanded))
                } else {
                    Ok((bitmap_size, image.data))
                }
            }
        }
    }

    fn render_glyph_image(
        &mut self,
        params: &RenderGlyphParams,
    ) -> Result<swash::scale::image::Image> {
        let loaded_font = &self.loaded_fonts[params.font_id.0];
        let font_ref = loaded_font.font.as_swash();
        let pixel_size = f32::from(params.font_size);

        let subpixel_offset = Vector::new(
            params.subpixel_variant.x as f32 / SUBPIXEL_VARIANTS_X as f32 / params.scale_factor,
            params.subpixel_variant.y as f32 / SUBPIXEL_VARIANTS_Y as f32 / params.scale_factor,
        );

        // Unconditionally set normalized_coords so swash::ScaleContext never
        // leaks variation coordinates from an earlier glyph render.
        let mut scaler = self
            .swash_scale_context
            .builder(font_ref)
            .size(pixel_size * params.scale_factor)
            .normalized_coords(loaded_font.normalized_coords.iter().copied())
            .hint(true)
            .build();

        let sources: &[Source] = if params.is_emoji {
            &[
                Source::ColorOutline(0),
                Source::ColorBitmap(StrikeWith::BestFit),
                Source::Outline,
            ]
        } else if matches!(params.treatment, gpui::GlyphTreatment::Outline(_)) {
            &[Source::Outline]
        } else {
            &[Source::Bitmap(StrikeWith::ExactSize), Source::Outline]
        };

        let mut renderer = Render::new(sources);
        // Graffitty: an outline treatment strokes the glyph, its radius in
        // 1/64 device pixels, as the Apple text system's FreeType stroker.
        if let gpui::GlyphTreatment::Outline(radius) = params.treatment {
            renderer.style(swash::zeno::Stroke::new(f32::from(radius) / 32.));
        }
        if params.subpixel_rendering {
            // There seems to be a bug in Swash where the B and R values are swapped.
            renderer
                .format(Format::subpixel_bgra())
                .offset(subpixel_offset);
        } else {
            renderer.format(Format::Alpha).offset(subpixel_offset);
        }

        let glyph_id: u16 = params.glyph_id.0.try_into()?;
        renderer
            .render(&mut scaler, glyph_id)
            .with_context(|| format!("unable to render glyph via swash for {params:?}"))
    }

    /// This is used when cosmic_text has chosen a fallback font instead of using the requested
    /// font, typically to handle some unicode characters. When this happens, `loaded_fonts` may not
    /// yet have an entry for this fallback font, and so one is added.
    ///
    /// Note that callers shouldn't use this `FontId` somewhere that will retrieve the corresponding
    /// `LoadedFont.features`, as it will have an arbitrarily chosen or empty value. The only
    /// current use of this field is for the *input* of `layout_line`, and so it's fine to use
    /// `font_id_for_cosmic_id` when computing the *output* of `layout_line`.
    fn font_id_for_cosmic_id(&mut self, id: cosmic_text::fontdb::ID) -> Result<FontId> {
        if let Some(ix) = self
            .loaded_fonts
            .iter()
            .position(|loaded_font| loaded_font.font.id() == id)
        {
            Ok(FontId(ix))
        } else {
            let font = self
                .font_system
                .get_font(id, cosmic_text::Weight::NORMAL)
                .context("failed to get fallback font from cosmic-text font system")?;
            let face = self
                .font_system
                .db()
                .face(id)
                .context("fallback font face not found in cosmic-text database")?;

            let font_id = FontId(self.loaded_fonts.len());
            let is_known_emoji_font = is_emoji_font(&font, &face.post_script_name);
            self.loaded_fonts.push(LoadedFont {
                font,
                features: CosmicFontFeatures::new(),
                normalized_coords: SmallVec::new(),
                is_known_emoji_font,
                user_fallback_chain: Arc::from(Vec::new()),
            });

            Ok(font_id)
        }
    }

    #[profiling::function]
    fn layout_line(&mut self, text: &str, font_size: Pixels, font_runs: &[FontRun]) -> LineLayout {
        if contains_paragraph_separator(text) {
            self.layout_line_with_separators(text, font_size, font_runs)
        } else {
            self.layout_line_no_separators(text, font_size, font_runs)
        }
    }

    fn layout_line_with_separators(
        &mut self,
        text: &str,
        font_size: Pixels,
        font_runs: &[FontRun],
    ) -> LineLayout {
        let mut layout = LineLayout {
            font_size,
            len: text.len(),
            ..Default::default()
        };
        let mut paragraph_start = 0;

        for (separator_start, separator) in text
            .char_indices()
            .filter(|(_, character)| is_paragraph_separator(*character))
        {
            let separator_end = separator_start + separator.len_utf8();
            self.shape_segment(
                text,
                paragraph_start..separator_start,
                font_size,
                font_runs,
                &mut layout,
            );
            self.shape_segment(
                text,
                separator_start..separator_end,
                font_size,
                font_runs,
                &mut layout,
            );
            paragraph_start = separator_end;
        }

        self.shape_segment(
            text,
            paragraph_start..text.len(),
            font_size,
            font_runs,
            &mut layout,
        );

        layout
    }

    fn shape_segment(
        &mut self,
        text: &str,
        range: Range<usize>,
        font_size: Pixels,
        font_runs: &[FontRun],
        layout: &mut LineLayout,
    ) {
        if range.is_empty() {
            return;
        }

        let segment_font_runs = clip_font_runs(font_runs, range.clone());
        let segment =
            self.layout_line_no_separators(&text[range.clone()], font_size, &segment_font_runs);

        let mut segment_runs = segment.runs;
        for run in &mut segment_runs {
            for glyph in &mut run.glyphs {
                glyph.index += range.start;
                glyph.position.x += layout.width;
            }
        }

        for mut run in segment_runs {
            if let Some(same_run) = layout
                .runs
                .last_mut()
                .filter(|last| last.font_id == run.font_id)
            {
                same_run.glyphs.append(&mut run.glyphs);
            } else {
                layout.runs.push(run);
            }
        }

        layout.width += segment.width;
        layout.ascent = layout.ascent.max(segment.ascent);
        layout.descent = layout.descent.max(segment.descent);
    }

    fn shape_run(&mut self, text: &str, runs: &[FontRun]) -> Arc<ShapeLine> {
        use std::hash::{DefaultHasher, Hash, Hasher};
        let [run] = runs else {
            return Arc::new(self.shape_uncached(text, runs));
        };
        if text.is_empty() || text.len() > SHAPE_SET_BYTES || run.len != text.len() {
            return Arc::new(self.shape_uncached(text, runs));
        }
        let mut hash = DefaultHasher::new();
        (text, run.font_id).hash(&mut hash);
        let base = (hash.finish() as usize % SHAPE_SETS) * SHAPE_WAYS;
        if self.shapes.is_empty() {
            self.shapes.resize_with(SHAPE_SETS * SHAPE_WAYS, || None);
        }
        let set = &self.shapes[base..base + SHAPE_WAYS];
        for hit in set.iter().flatten() {
            if hit.font == run.font_id && hit.text.as_ref() == text {
                return hit.line.clone();
            }
        }
        // Keep four alternatives per bucket. On overflow, a stable victim
        // prevents a repeated scan from evicting every other line in the set.
        let victim = (hash.finish() >> 32) as usize % SHAPE_WAYS;
        // Share the original 64 KiB of source text among short runs. Long
        // runs can occupy a whole set without growing the per-window budget.
        let mut used: usize = set.iter().flatten().map(|s| s.text.len()).sum();
        let mut slot = set.iter().position(Option::is_none);
        for offset in 0..SHAPE_WAYS {
            if slot.is_some() && used + text.len() <= SHAPE_SET_BYTES {
                break;
            }
            let index = (victim + offset) % SHAPE_WAYS;
            if let Some(old) = self.shapes[base + index].take() {
                used -= old.text.len();
                slot = Some(index);
            }
        }
        let slot = base + slot.expect("one set always fits a single cacheable run");
        let line = Arc::new(self.shape_uncached(text, runs));
        self.shapes[slot] = Some(RunShape {
            text: text.into(),
            font: run.font_id,
            line: line.clone(),
        });
        line
    }

    fn shape_uncached(&mut self, text: &str, font_runs: &[FontRun]) -> ShapeLine {
        let mut attrs_list = AttrsList::new(&Attrs::new());
        let mut offs = 0;
        for run in font_runs {
            let run_end = offs + run.len;

            let Some(properties) = self.font_match_properties(run.font_id) else {
                offs = run_end;
                continue;
            };

            let primary_attrs = properties.attributes(run.font_id, &properties.primary_family_name);
            let fallback_attrs: SmallVec<[Attrs<'_>; 4]> = properties
                .fallback_chain
                .iter()
                .map(|(font_id, family_name)| properties.attributes(*font_id, family_name))
                .collect();

            let spans = if properties.fallback_chain.is_empty() {
                let mut spans = SmallVec::<[RunSpan; 4]>::new();
                spans.push(RunSpan {
                    start: offs,
                    end: run_end,
                    slot: None,
                    font_id: run.font_id,
                });
                spans
            } else {
                let loaded_fonts = &self.loaded_fonts;
                let covers = |id: FontId, ch: char| charmap_covers(loaded_fonts, id, ch);
                let is_emoji = |id: FontId| {
                    loaded_fonts
                        .get(id.0)
                        .is_some_and(|loaded| loaded.is_known_emoji_font)
                };
                compute_run_spans(
                    text,
                    offs,
                    run.len,
                    run.font_id,
                    &properties.fallback_chain,
                    &covers,
                    &is_emoji,
                )
            };

            for span in spans {
                let attrs = match span.slot {
                    None => &primary_attrs,
                    Some(ix) => &fallback_attrs[ix],
                };
                attrs_list.add_span(span.start..span.end, attrs);
            }
            offs = run_end;
        }

        ShapeLine::new(
            &mut self.font_system,
            text,
            &attrs_list,
            cosmic_text::Shaping::Advanced,
            4,
        )
    }

    fn layout_line_no_separators(
        &mut self,
        text: &str,
        font_size: Pixels,
        font_runs: &[FontRun],
    ) -> LineLayout {
        self.layout_run(text, font_size, font_runs, cfg!(any(test, target_os = "android")))
    }

    fn layout_run(
        &mut self,
        text: &str,
        font_size: Pixels,
        font_runs: &[FontRun],
        reuse: bool,
    ) -> LineLayout {
        let cached;
        let fresh;
        let line = if reuse {
            cached = self.shape_run(text, font_runs);
            cached.as_ref()
        } else {
            fresh = self.shape_uncached(text, font_runs);
            &fresh
        };
        let mut layout_lines = Vec::with_capacity(1);
        line.layout_to_buffer(
            &mut self.scratch,
            f32::from(font_size),
            None, // We do our own wrapping
            cosmic_text::Wrap::None,
            Ellipsize::None,
            None,
            &mut layout_lines,
            None,
            cosmic_text::Hinting::Disabled,
        );

        let Some(layout) = layout_lines.first() else {
            return LineLayout {
                font_size,
                width: Pixels::ZERO,
                ascent: Pixels::ZERO,
                descent: Pixels::ZERO,
                runs: Vec::new(),
                len: text.len(),
            };
        };

        let missing_glyphs = self.missing_glyph_sink.as_ref().map(|_| {
            self.missing_glyphs(
                text,
                font_runs,
                layout
                    .glyphs
                    .iter()
                    .filter(|glyph| glyph.glyph_id == 0)
                    .map(|glyph| glyph.start),
            )
        });

        let mut runs: Vec<ShapedRun> = Vec::new();
        for glyph in &layout.glyphs {
            let mut font_id = FontId(glyph.metadata);
            let mut loaded_font = self.loaded_font(font_id);
            if loaded_font.font.id() != glyph.font_id {
                match self.font_id_for_cosmic_id(glyph.font_id) {
                    std::result::Result::Ok(resolved_id) => {
                        font_id = resolved_id;
                        loaded_font = self.loaded_font(font_id);
                    }
                    Err(error) => {
                        log::warn!(
                            "failed to resolve cosmic font id {:?}: {error:#}",
                            glyph.font_id
                        );
                        continue;
                    }
                }
            }
            let is_emoji = loaded_font.is_known_emoji_font;

            // HACK: Prevent crash caused by variation selectors.
            if glyph.glyph_id == 3 && is_emoji {
                continue;
            }

            let shaped_glyph = ShapedGlyph {
                id: GlyphId(glyph.glyph_id as u32),
                position: point(glyph.x.into(), glyph.y.into()),
                index: glyph.start,
                is_emoji,
            };

            if let Some(last_run) = runs
                .last_mut()
                .filter(|last_run| last_run.font_id == font_id)
            {
                last_run.glyphs.push(shaped_glyph);
            } else {
                runs.push(ShapedRun {
                    font_id,
                    glyphs: vec![shaped_glyph],
                });
            }
        }

        if let Some((sink, missing_glyphs)) = self.missing_glyph_sink.as_ref().zip(missing_glyphs) {
            sink.report(missing_glyphs);
        }

        LineLayout {
            font_size,
            width: layout.w.into(),
            ascent: layout.max_ascent.into(),
            descent: layout.max_descent.into(),
            runs,
            len: text.len(),
        }
    }

    fn missing_glyphs(
        &self,
        text: &str,
        font_runs: &[FontRun],
        missing_text_indices: impl IntoIterator<Item = usize>,
    ) -> Vec<MissingGlyph> {
        let mut missing_text_indices = missing_text_indices.into_iter().peekable();
        if missing_text_indices.peek().is_none() {
            return Vec::new();
        }
        let mut missing_text_indices = missing_text_indices.collect::<Vec<_>>();
        missing_text_indices.sort_unstable();
        missing_text_indices.dedup();

        let mut font_run_index = 0;
        let mut font_run_end = font_runs.first().map_or(0, |font_run| font_run.len);
        let mut missing_glyphs = Vec::new();
        let mut missing_index = 0;
        for (grapheme_start, grapheme) in text.grapheme_indices(true) {
            let grapheme_end = grapheme_start + grapheme.len();
            while missing_text_indices
                .get(missing_index)
                .is_some_and(|text_index| *text_index < grapheme_start)
            {
                missing_index += 1;
            }
            let Some(&text_index) = missing_text_indices.get(missing_index) else {
                break;
            };
            if text_index >= grapheme_end {
                continue;
            }

            while font_run_end <= text_index && font_run_index + 1 < font_runs.len() {
                font_run_index += 1;
                let Some(font_run) = font_runs.get(font_run_index) else {
                    break;
                };
                font_run_end += font_run.len;
            }
            let font_class = self.fallback_font_class(
                font_runs
                    .get(font_run_index)
                    .or_else(|| font_runs.last())
                    .map(|font_run| font_run.font_id),
            );
            missing_glyphs.push(MissingGlyph::new(grapheme.into(), font_class));
            while missing_text_indices
                .get(missing_index)
                .is_some_and(|text_index| *text_index < grapheme_end)
            {
                missing_index += 1;
            }
        }
        missing_glyphs
    }

    fn fallback_font_class(&self, font_id: Option<FontId>) -> FallbackFontClass {
        let Some(font_id) = font_id else {
            return FallbackFontClass::Proportional;
        };
        let loaded_font = self.loaded_font(font_id);
        let is_monospace = self
            .font_system
            .db()
            .face(loaded_font.font.id())
            .is_some_and(|face| face.monospaced);
        if is_monospace {
            FallbackFontClass::Monospace
        } else {
            FallbackFontClass::Proportional
        }
    }
}

#[inline(always)]
fn is_paragraph_separator(character: char) -> bool {
    unicode_bidi::bidi_class(character) == unicode_bidi::BidiClass::B
}

fn contains_paragraph_separator(text: &str) -> bool {
    if text
        .bytes()
        .any(|byte| matches!(byte, b'\n' | b'\r' | 0x1c | 0x1d | 0x1e))
    {
        return true;
    }

    !text.is_ascii() && text.chars().any(is_paragraph_separator)
}

fn clip_font_runs(font_runs: &[FontRun], range: Range<usize>) -> SmallVec<[FontRun; 4]> {
    let mut clipped = SmallVec::new();
    let mut offs = 0;
    for run in font_runs {
        let run_start = offs;
        offs += run.len;
        if offs <= range.start {
            continue;
        }
        if run_start >= range.end {
            break;
        }
        let start = run_start.max(range.start);
        let end = offs.min(range.end);
        if start < end {
            clipped.push(FontRun {
                len: end - start,
                font_id: run.font_id,
            });
        }
    }
    clipped
}

#[cfg(feature = "font-kit")]
fn find_best_match(
    font: &Font,
    candidates: &[FontId],
    state: &CosmicTextSystemState,
) -> Result<usize> {
    let candidate_properties = candidates
        .iter()
        .map(|font_id| {
            let database_id = state.loaded_font(*font_id).font.id();
            let face_info = state
                .font_system
                .db()
                .face(database_id)
                .context("font face not found in database")?;
            Ok(face_info_into_properties(face_info))
        })
        .collect::<Result<SmallVec<[_; 4]>>>()?;

    let ix =
        font_kit::matching::find_best_match(&candidate_properties, &font_into_properties(font))
            .context("requested font family contains no font matching the other parameters")?;

    Ok(ix)
}

#[cfg(not(feature = "font-kit"))]
fn find_best_match(
    font: &Font,
    candidates: &[FontId],
    state: &CosmicTextSystemState,
) -> Result<usize> {
    if candidates.is_empty() {
        anyhow::bail!("requested font family contains no font matching the other parameters");
    }
    if candidates.len() == 1 {
        return Ok(0);
    }

    let target_weight = font.weight.0;
    let target_italic = matches!(
        font.style,
        gpui::FontStyle::Italic | gpui::FontStyle::Oblique
    );

    let mut best_index = 0;
    let mut best_score = u32::MAX;

    for (index, font_id) in candidates.iter().enumerate() {
        let database_id = state.loaded_font(*font_id).font.id();
        let face_info = state
            .font_system
            .db()
            .face(database_id)
            .context("font face not found in database")?;

        let is_italic = matches!(
            face_info.style,
            cosmic_text::Style::Italic | cosmic_text::Style::Oblique
        );
        let style_penalty: u32 = if is_italic == target_italic { 0 } else { 1000 };
        let weight_diff = (face_info.weight.0 as i32 - target_weight as i32).unsigned_abs();
        let score = style_penalty + weight_diff;

        if score < best_score {
            best_score = score;
            best_index = index;
        }
    }

    Ok(best_index)
}

/// one contiguous slice of a `FontRun` that maps to a single slot. `slot` is
/// `None` for the primary font and `Some(ix)` for `fallback_chain[ix]`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct RunSpan {
    start: usize,
    end: usize,
    slot: Option<usize>,
    font_id: FontId,
}

/// walks `text[run_offset..run_offset + run_len]` and groups codepoints into
/// spans. inheriting codepoints stay in the current span so shaping clusters
/// like emoji zwj sequences and combining marks are not torn apart.
fn compute_run_spans(
    text: &str,
    run_offset: usize,
    run_len: usize,
    primary: FontId,
    fallback_chain: &[(FontId, SharedString)],
    covers: &impl Fn(FontId, char) -> bool,
    is_emoji: &impl Fn(FontId) -> bool,
) -> SmallVec<[RunSpan; 4]> {
    let mut spans = SmallVec::new();
    let run_end = run_offset + run_len;
    if run_end <= run_offset {
        return spans;
    }
    if fallback_chain.is_empty() {
        spans.push(RunSpan {
            start: run_offset,
            end: run_end,
            slot: None,
            font_id: primary,
        });
        return spans;
    }
    let run_text = &text[run_offset..run_end];
    let mut span_start = run_offset;
    let mut span_slot: Option<usize> = None;
    let mut span_font_id = primary;
    for (grapheme_idx, grapheme) in run_text.grapheme_indices(true) {
        let abs = run_offset + grapheme_idx;
        let ch = grapheme.chars().next().unwrap_or('\0');
        let wants_emoji = grapheme.contains('\u{fe0f}');
        let next_slot = pick_covering_slot(
            ch,
            wants_emoji,
            span_slot,
            primary,
            fallback_chain,
            covers,
            is_emoji,
        );
        if next_slot == span_slot {
            continue;
        }
        if abs > span_start {
            spans.push(RunSpan {
                start: span_start,
                end: abs,
                slot: span_slot,
                font_id: span_font_id,
            });
        }
        span_start = abs;
        span_slot = next_slot;
        span_font_id = slot_font_id(next_slot, primary, fallback_chain);
    }
    if span_start < run_end {
        spans.push(RunSpan {
            start: span_start,
            end: run_end,
            slot: span_slot,
            font_id: span_font_id,
        });
    }
    spans
}

fn slot_font_id(
    slot: Option<usize>,
    primary: FontId,
    fallback_chain: &[(FontId, SharedString)],
) -> FontId {
    match slot {
        None => primary,
        Some(ix) => fallback_chain[ix].0,
    }
}

fn pick_covering_slot(
    ch: char,
    wants_emoji: bool,
    current: Option<usize>,
    primary: FontId,
    fallback_chain: &[(FontId, SharedString)],
    covers: &impl Fn(FontId, char) -> bool,
    is_emoji: &impl Fn(FontId) -> bool,
) -> Option<usize> {
    // Explicit emoji presentation (VS16, U+FE0F) overrides monochrome primary
    // coverage (e.g. ⚠️ where JetBrains Mono covers ⚠ in monochrome).
    if wants_emoji
        && let Some(ix) = fallback_chain
            .iter()
            .position(|(fb_id, _)| is_emoji(*fb_id) && covers(*fb_id, ch))
    {
        return Some(ix);
    }
    if (ch as u32) <= 0x7F {
        return None;
    }
    if covers(primary, ch) {
        return None;
    }
    let current_id = slot_font_id(current, primary, fallback_chain);
    if covers(current_id, ch) {
        return current;
    }

    fallback_chain
        .iter()
        .position(|(fb_id, _)| covers(*fb_id, ch))
}

fn charmap_covers(loaded_fonts: &[LoadedFont], id: FontId, ch: char) -> bool {
    loaded_fonts
        .get(id.0)
        .is_some_and(|loaded| loaded.font.as_swash().charmap().map(ch) != 0)
}

fn cosmic_font_features(features: &FontFeatures) -> Result<CosmicFontFeatures> {
    let mut result = CosmicFontFeatures::new();
    for feature in features.0.iter() {
        let name_bytes: [u8; 4] = feature
            .0
            .as_bytes()
            .try_into()
            .context("Incorrect feature flag format")?;

        let tag = cosmic_text::FeatureTag::new(&name_bytes);

        result.set(tag, feature.1);
    }
    Ok(result)
}

#[cfg(feature = "font-kit")]
fn font_into_properties(font: &gpui::Font) -> font_kit::properties::Properties {
    font_kit::properties::Properties {
        style: match font.style {
            gpui::FontStyle::Normal => font_kit::properties::Style::Normal,
            gpui::FontStyle::Italic => font_kit::properties::Style::Italic,
            gpui::FontStyle::Oblique => font_kit::properties::Style::Oblique,
        },
        weight: font_kit::properties::Weight(font.weight.0),
        stretch: Default::default(),
    }
}

#[cfg(feature = "font-kit")]
fn face_info_into_properties(
    face_info: &cosmic_text::fontdb::FaceInfo,
) -> font_kit::properties::Properties {
    font_kit::properties::Properties {
        style: match face_info.style {
            cosmic_text::Style::Normal => font_kit::properties::Style::Normal,
            cosmic_text::Style::Italic => font_kit::properties::Style::Italic,
            cosmic_text::Style::Oblique => font_kit::properties::Style::Oblique,
        },
        weight: font_kit::properties::Weight(face_info.weight.0.into()),
        stretch: match face_info.stretch {
            cosmic_text::Stretch::Condensed => font_kit::properties::Stretch::CONDENSED,
            cosmic_text::Stretch::Expanded => font_kit::properties::Stretch::EXPANDED,
            cosmic_text::Stretch::ExtraCondensed => font_kit::properties::Stretch::EXTRA_CONDENSED,
            cosmic_text::Stretch::ExtraExpanded => font_kit::properties::Stretch::EXTRA_EXPANDED,
            cosmic_text::Stretch::Normal => font_kit::properties::Stretch::NORMAL,
            cosmic_text::Stretch::SemiCondensed => font_kit::properties::Stretch::SEMI_CONDENSED,
            cosmic_text::Stretch::SemiExpanded => font_kit::properties::Stretch::SEMI_EXPANDED,
            cosmic_text::Stretch::UltraCondensed => font_kit::properties::Stretch::ULTRA_CONDENSED,
            cosmic_text::Stretch::UltraExpanded => font_kit::properties::Stretch::ULTRA_EXPANDED,
        },
    }
}

fn check_is_known_emoji_font(postscript_name: &str) -> bool {
    matches!(
        postscript_name,
        "NotoColorEmoji"
            | "NotoColorEmojiLegacy"
            | "NotoColorEmojiFlags"
            | "SamsungColorEmoji"
            | "AppleColorEmoji"
            | "SegoeUIEmoji"
            | "TwemojiMozilla"
    )
}

fn is_emoji_font(font: &CosmicTextFont, postscript_name: &str) -> bool {
    if check_is_known_emoji_font(postscript_name) {
        return true;
    }
    let swash = font.as_swash();
    swash.color_palettes().next().is_some() || swash.color_strikes().next().is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(feature = "test-support")]
    use std::{cell::RefCell, rc::Rc};
    use std::{
        sync::mpsc,
        thread,
        time::{Duration, Instant},
    };

    #[test]
    fn color_outline_and_bitmap_edges_reach_the_atlas_as_straight_bgra() {
        let mut outline = [85, 42, 0, 85, 0, 0, 0, 0];
        let mut bitmap = [255, 126, 0, 85, 0, 0, 0, 0];
        glyph_to_bgra(Source::ColorOutline(0), &mut outline);
        glyph_to_bgra(Source::ColorBitmap(StrikeWith::BestFit), &mut bitmap);
        assert_eq!(outline, [0, 126, 255, 85, 0, 0, 0, 0]);
        assert_eq!(bitmap, outline);
        let mut mask = [31, 63, 95, 127];
        glyph_to_bgra(Source::Outline, &mut mask);
        assert_eq!(mask, [95, 63, 31, 127]);
    }

    #[test]
    fn all_font_names_tracks_available_families() -> Result<()> {
        let text_system = gpui::TextSystem::new(Arc::new(
            CosmicTextSystem::new_without_system_fonts("Open Sans"),
        ));
        assert!(text_system.all_font_names().is_empty());

        text_system.add_fonts(vec![Cow::Borrowed(JETBRAINS_MONO)])?;
        assert_eq!(text_system.all_font_names(), ["JetBrainsMono Nerd Font"]);

        text_system.add_fonts(vec![
            Cow::Borrowed(OPEN_SANS),
            Cow::Borrowed(include_bytes!(
                "../../../frontends/godot/extension/fonts/JetBrainsMonoNerdFont-Bold.ttf"
            )),
        ])?;
        assert_eq!(
            text_system.all_font_names(),
            ["JetBrainsMono Nerd Font", "Open Sans"]
        );
        Ok(())
    }

    fn fid(i: usize) -> FontId {
        FontId(i)
    }

    fn chain(ids: &[usize]) -> SmallVec<[(FontId, SharedString); 4]> {
        ids.iter()
            .map(|&i| (fid(i), SharedString::from(format!("fb{i}"))))
            .collect()
    }

    fn span(start: usize, end: usize, slot: Option<usize>, font_id: FontId) -> RunSpan {
        RunSpan {
            start,
            end,
            slot,
            font_id,
        }
    }

    /// Family "Open Sans", weight 600. Proportional, 2048 units per em.
    const OPEN_SANS: &[u8] =
        include_bytes!("../../../frontends/gpui/fonts/GodotOpenSansSemiBold.ttf");
    /// Family "JetBrainsMono Nerd Font". Monospace, 600 of 1000 units per em.
    const JETBRAINS_MONO: &[u8] = include_bytes!(
        "../../../frontends/godot/extension/fonts/JetBrainsMonoNerdFont-Regular.ttf"
    );

    /// gpui maps `.ZedSans` to "IBM Plex Sans" and `.ZedMono` to "Lilex"
    /// (`font_name_with_fallbacks`). Those fonts aren't in the repository, so
    /// the alias tests load tracked fonts under the alias families.
    fn zed_sans() -> Cow<'static, [u8]> {
        Cow::Owned(with_family(OPEN_SANS, "IBM Plex Sans"))
    }

    fn zed_mono() -> Cow<'static, [u8]> {
        Cow::Owned(with_family(JETBRAINS_MONO, "Lilex"))
    }

    /// Returns `font` with its family and typographic family names (IDs 1
    /// and 16) replaced. The rewritten `name` table goes at the end of the
    /// file; font parsers don't verify table checksums.
    fn with_family(font: &[u8], family: &str) -> Vec<u8> {
        let u16_at =
            |data: &[u8], at: usize| usize::from(u16::from_be_bytes([data[at], data[at + 1]]));
        let u32_at = |data: &[u8], at: usize| {
            u32::from_be_bytes([data[at], data[at + 1], data[at + 2], data[at + 3]]) as usize
        };
        let record = (0..u16_at(font, 4))
            .map(|index| 12 + 16 * index)
            .find(|&at| &font[at..at + 4] == b"name")
            .expect("font has a name table");
        let table = &font[u32_at(font, record + 8)..][..u32_at(font, record + 12)];
        assert_eq!(u16_at(table, 0), 0, "name table format 0");
        let (count, storage) = (u16_at(table, 2), u16_at(table, 4));
        let (mut records, mut strings) = (Vec::new(), Vec::new());
        for at in (0..count).map(|index| 6 + 12 * index) {
            let string = match (u16_at(table, at), u16_at(table, at + 6)) {
                // Macintosh platform names are single-byte; the rest UTF-16BE.
                (1, 1 | 16) => family.as_bytes().to_vec(),
                (_, 1 | 16) => family.encode_utf16().flat_map(u16::to_be_bytes).collect(),
                _ => table[storage + u16_at(table, at + 10)..][..u16_at(table, at + 8)].to_vec(),
            };
            records.extend_from_slice(&table[at..at + 8]);
            records.extend_from_slice(&u16::try_from(string.len()).unwrap().to_be_bytes());
            records.extend_from_slice(&u16::try_from(strings.len()).unwrap().to_be_bytes());
            strings.extend(string);
        }
        let mut renamed = font.to_vec();
        renamed.resize(renamed.len().next_multiple_of(4), 0);
        let offset = renamed.len();
        renamed.extend_from_slice(&[0, 0]);
        renamed.extend_from_slice(&u16::try_from(count).unwrap().to_be_bytes());
        renamed.extend_from_slice(&u16::try_from(6 + records.len()).unwrap().to_be_bytes());
        renamed.extend(records);
        renamed.extend(strings);
        let length = renamed.len() - offset;
        renamed[record + 8..record + 12]
            .copy_from_slice(&u32::try_from(offset).unwrap().to_be_bytes());
        renamed[record + 12..record + 16]
            .copy_from_slice(&u32::try_from(length).unwrap().to_be_bytes());
        renamed
    }

    /// Every code point of `Bidi_Class=B`, each of which starts a new bidi
    /// paragraph and so can split one line into mixed-direction paragraphs.
    const SEPARATORS: &[char] = &[
        '\u{000a}', '\u{000d}', '\u{001c}', '\u{001d}', '\u{001e}', '\u{0085}', '\u{2029}',
    ];

    fn text_system() -> Result<CosmicTextSystem> {
        let text_system = CosmicTextSystem::new_without_system_fonts("Open Sans");
        text_system.add_fonts(vec![Cow::Borrowed(OPEN_SANS)])?;
        Ok(text_system)
    }

    // Use a release build with --ignored --nocapture. This measures shaping
    // and layout independently of GPU submission or screen refresh.
    #[test]
    #[ignore = "manual zoom layout benchmark"]
    fn zoom_layout_benchmark() -> Result<()> {
        let system = text_system()?;
        let font_id = system.font_id(&gpui::font("Open Sans"))?;
        for count in [96, 384, 960] {
            let lines: Vec<_> = (0..count)
                .map(|i| format!("row {i} running cargo test --release --locked"))
                .collect();
            let mut reference = None;
            for reuse in [false, true, true, false, false, true] {
                system.clear_run_shapes();
                let start = std::time::Instant::now();
                let mut sum = 0.;
                for step in 0..25 {
                    let size = gpui::px(10. + step as f32 * 0.16);
                    for text in &lines {
                        let runs = [FontRun { len: text.len(), font_id }];
                        let line = system.0.write().layout_run(text, size, &runs, reuse);
                        sum += f32::from(line.width);
                    }
                }
                let micros = start.elapsed().as_micros() / 25;
                assert_eq!(*reference.get_or_insert(sum), sum);
                println!("runs={count} reuse={reuse} us/frame={micros}");
            }
        }
        Ok(())
    }

    /// The terminal's real font for the zoom benchmarks, read at runtime (it
    /// is DVC-tracked): `GRAFFITTY_BENCH_TERMINAL_FONT=<ttf>` or the bundled
    /// JetBrainsMono Nerd Font. None, with a message, when it is unavailable
    /// (DVC not pulled, or a private face absent).
    fn terminal_bench_font() -> Result<Option<(CosmicTextSystem, String, FontId)>> {
        let path = std::env::var_os("GRAFFITTY_BENCH_TERMINAL_FONT")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| {
                std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("../../frontends/godot/extension/fonts/JetBrainsMonoNerdFont-Regular.ttf")
            });
        let bytes = match std::fs::read(&path) {
            std::result::Result::Ok(bytes) => bytes,
            Err(error) => {
                eprintln!("skipped: terminal font {} unavailable ({error}); run `dvc pull` or set GRAFFITTY_BENCH_TERMINAL_FONT", path.display());
                return Ok(None);
            }
        };
        let system = CosmicTextSystem::new_without_system_fonts("Open Sans");
        system.add_fonts(vec![Cow::Owned(bytes)])?;
        let family = system.all_font_names().into_iter().next().ok_or_else(|| anyhow::anyhow!("the terminal font names no family"))?;
        let font_id = system.font_id(&gpui::font(family.clone()))?;
        Ok(Some((system, family, font_id)))
    }

    /// [`terminal_zoom_shaping_benchmark`] at a real terminal's cardinality:
    /// every row of every pane is its own text, so a frame holds 1,440
    /// unique runs, with several runs competing for each cache set. `still` keeps the same
    /// rows through the zoom; `scroll` moves every pane one line a frame
    /// (36 new runs a frame, as streaming output does). Prints the shape
    /// cache's hit rate over the timed frames (measured in an untimed pass),
    /// the unique runs and the median and best microseconds per frame.
    ///
    /// Run: `cargo test --release -p gpui-pre-wgpu --lib
    /// cosmic_text_system::tests::terminal_zoom_unique_rows_benchmark --
    /// --ignored --nocapture`.
    #[test]
    #[ignore = "manual release CPU benchmark for high-cardinality terminal zoom shaping"]
    fn terminal_zoom_unique_rows_benchmark() -> Result<()> {
        const PANES: usize = 12;
        const ROWS: usize = 40;
        const FRAMES: usize = 30;
        const SAMPLES: usize = 9;
        const REST: f32 = 14.;
        let Some((system, family, font_id)) = terminal_bench_font()? else { return Ok(()) };

        // Pane `pane`'s scrollback line `line`, coloured in three runs as a
        // compiler log is: each run unique to that pane and line.
        let row = |pane: usize, line: usize, mixed: bool| -> [String; 3] {
            let message = if mixed {
                format!("경고: unused `x{line}` → café ✓ {pane}")
            } else {
                format!("warning: unused variable `value_{pane}_{line}`")
            };
            [
                format!("{pane:>2}:{line:<5} "),
                format!("src/pane{pane}/module_{line}.rs:{}:{}", line * 7 % 400 + 1, line % 80 + 1),
                message,
            ]
        };
        let frame = |offset: usize, mixed: bool| -> Vec<String> {
            (0..PANES)
                .flat_map(|pane| (0..ROWS).flat_map(move |r| row(pane, offset + r, mixed)))
                .collect()
        };
        let size = |frame: usize| REST * (1. - 0.45 * frame as f32 / (FRAMES - 1) as f32);
        let layout = |text: &str, font_size: f32, reuse: bool| {
            let runs = [FontRun { len: text.len(), font_id }];
            system.0.write().layout_run(text, gpui::px(font_size), &runs, reuse)
        };
        let cached = |text: &str| {
            system.0.read().shapes.iter().flatten().any(|shape| shape.font == font_id && shape.text.as_ref() == text)
        };

        println!("\nfont {family} | {PANES} panes x {ROWS} rows x 3 runs, every run unique to its pane and line");
        println!("text  | rows   | reuse | runs/frame | unique runs | hit % | median us/frame | best us/frame | median us/run");
        for mixed in [false, true] {
            for scroll in [false, true] {
                // The panes as drawn at rest before the switch, then each zoomed frame.
                let rest = frame(0, mixed);
                let frames: Vec<Vec<String>> =
                    (0..FRAMES).map(|f| frame(if scroll { f + 1 } else { 0 }, mixed)).collect();
                let unique = frames.iter().flatten().collect::<std::collections::HashSet<_>>().len();
                for f in [0, FRAMES / 2, FRAMES - 1] {
                    for text in &frames[f] {
                        let (shared, fresh) = (layout(text.as_str(), size(f), true), layout(text.as_str(), size(f), false));
                        assert_eq!(format!("{shared:?}"), format!("{fresh:?}"), "{text:?} at {}", size(f));
                    }
                }
                // Untimed: how many runs the shape cache already holds when laid out.
                system.clear_run_shapes();
                for text in &rest {
                    layout(text.as_str(), REST, true);
                }
                let (mut hits, mut total) = (0usize, 0usize);
                for (f, runs) in frames.iter().enumerate() {
                    for text in runs {
                        hits += usize::from(cached(text.as_str()));
                        total += 1;
                        layout(text.as_str(), size(f), true);
                    }
                }
                let hit_rate = 100. * hits as f64 / total as f64;

                let mut timings: [Vec<f64>; 2] = [Vec::new(), Vec::new()];
                let mut checksums = [None::<(u32, usize)>; 2];
                for sample in 0..SAMPLES {
                    for reuse in if sample % 2 == 0 { [false, true] } else { [true, false] } {
                        system.clear_run_shapes();
                        for text in &rest {
                            std::hint::black_box(layout(text.as_str(), REST, reuse));
                        }
                        let (mut width, mut glyphs) = (0f32, 0usize);
                        let start = Instant::now();
                        for (f, runs) in frames.iter().enumerate() {
                            let at = size(f);
                            for text in runs {
                                let line = layout(std::hint::black_box(text.as_str()), at, reuse);
                                width += f32::from(line.width);
                                glyphs += line.runs.iter().map(|run| run.glyphs.len()).sum::<usize>();
                            }
                        }
                        let elapsed = start.elapsed().as_secs_f64() * 1e6 / FRAMES as f64;
                        let sum = (width.to_bits(), glyphs);
                        assert_eq!(*checksums[usize::from(reuse)].get_or_insert(sum), sum);
                        timings[usize::from(reuse)].push(elapsed);
                    }
                }
                assert_eq!(checksums[0], checksums[1], "both modes lay out the same frames");
                for (reuse, samples) in [false, true].into_iter().zip(&mut timings) {
                    samples.sort_by(f64::total_cmp);
                    let median = samples[SAMPLES / 2];
                    println!(
                        "{:5} | {:6} | {reuse:5} | {:10} | {unique:11} | {:5.1} | {median:15.1} | {:13.1} | {:13.3}",
                        if mixed { "mixed" } else { "ascii" },
                        if scroll { "scroll" } else { "still" },
                        frames[0].len(),
                        if reuse { hit_rate } else { 0. },
                        samples[0],
                        median / frames[0].len() as f64,
                    );
                }
            }
        }
        Ok(())
    }

    /// Android's terminal paint on a Push/Pull zoom: 12 panes of 40 rows,
    /// three runs a row (prompt, command, output) from a repeated corpus,
    /// laid out with the shape cache (`reuse`, as Android ships) and
    /// without it. Both must lay out identically. ASCII and mixed text, at
    /// a fixed size and over the Push/Pull zoom, on the terminal's real
    /// font. Prints the median and best microseconds per frame.
    ///
    /// Run: `cargo test --release -p gpui-pre-wgpu --lib
    /// cosmic_text_system::tests::terminal_zoom_shaping_benchmark --
    /// --ignored --nocapture`. `GRAFFITTY_BENCH_TERMINAL_FONT=<ttf>`
    /// measures another face; a missing font (DVC not pulled, or a private
    /// face absent) skips the benchmark with a message.
    #[test]
    #[ignore = "manual release CPU benchmark for terminal zoom shaping"]
    fn terminal_zoom_shaping_benchmark() -> Result<()> {
        const PANES: usize = 12;
        const ROWS: usize = 40;
        const CORPUS: usize = 96;
        const FRAMES: usize = 30;
        const SAMPLES: usize = 9;
        const REST: f32 = 14.;
        let Some((system, family, font_id)) = terminal_bench_font()? else { return Ok(()) };

        const COMMANDS: [&str; 8] = [
            "cargo test --release --locked",
            "git status --short",
            "gft graph list",
            "rg -n shape_run fork/",
            "ls -la frontends/gpui/src",
            "python3 -m pytest tests/server -q",
            "tail -f /tmp/server.log",
            "make -j8 all",
        ];
        const MIXED: [&str; 8] = [
            "café naïve résumé déjà vu",
            "Ελληνικά κείμενο ✓ done",
            "Привет, мир → готово",
            "┌──┬──┐ │ok│ok│ └──┴──┘",
            "\u{e0b0} main \u{e0b1} ±3 ✗1",
            "e\u{301}te\u{301} combining marks",
            "한글 터미널 출력 (fallback)",
            "λ → ∀x ∈ ℝ: x² ≥ 0",
        ];
        let corpus = |mixed: bool| -> Vec<[String; 3]> {
            (0..CORPUS)
                .map(|i| {
                    let output = if mixed {
                        format!("{i:>4} {}", MIXED[i % MIXED.len()])
                    } else {
                        format!("{i:>4} test graph::diagram::tests::case_{} ... ok", i % 17)
                    };
                    ["~/project % ".to_string(), COMMANDS[i % COMMANDS.len()].to_string(), output]
                })
                .collect()
        };
        // Each pane shows the corpus from its own offset, as scrolled panes do.
        let frame_runs = |rows: &[[String; 3]]| -> Vec<String> {
            (0..PANES)
                .flat_map(|pane| (0..ROWS).map(move |row| (pane * 13 + row) % CORPUS))
                .flat_map(|i| rows[i].iter().cloned())
                .collect()
        };
        // Push/Pull scales the leaving layer from rest down to 0.55.
        let size = |zoom: bool, frame: usize| {
            if zoom { REST * (1. - 0.45 * frame as f32 / (FRAMES - 1) as f32) } else { REST }
        };
        let layout = |text: &str, font_size: f32, reuse: bool| {
            let runs = [FontRun { len: text.len(), font_id }];
            system.0.write().layout_run(text, gpui::px(font_size), &runs, reuse)
        };

        println!("\nfont {family} | {PANES} panes x {ROWS} rows x 3 runs");
        println!("text  | sizes | reuse | runs/frame | median us/frame | best us/frame | median us/run");
        for mixed in [false, true] {
            let runs = frame_runs(&corpus(mixed));
            for zoom in [false, true] {
                // Identical layouts with and without the shape cache.
                system.clear_run_shapes();
                for frame in [0, FRAMES / 2, FRAMES - 1] {
                    for text in &runs {
                        let at = size(zoom, frame);
                        let (cached, fresh) = (layout(text.as_str(), at, true), layout(text.as_str(), at, false));
                        assert_eq!(format!("{cached:?}"), format!("{fresh:?}"), "{text:?} at {at}");
                    }
                }
                let mut timings: [Vec<f64>; 2] = [Vec::new(), Vec::new()];
                let mut checksums = [None::<(u32, usize)>; 2];
                for sample in 0..SAMPLES {
                    // Alternate the order so drift favours neither mode.
                    for reuse in if sample % 2 == 0 { [false, true] } else { [true, false] } {
                        system.clear_run_shapes();
                        // The panes were drawn at rest before the switch.
                        for text in &runs {
                            std::hint::black_box(layout(text.as_str(), REST, reuse));
                        }
                        let (mut width, mut glyphs) = (0f32, 0usize);
                        let start = Instant::now();
                        for frame in 0..FRAMES {
                            let at = size(zoom, frame);
                            for text in &runs {
                                let line = layout(std::hint::black_box(text.as_str()), at, reuse);
                                width += f32::from(line.width);
                                glyphs += line.runs.iter().map(|run| run.glyphs.len()).sum::<usize>();
                            }
                        }
                        let elapsed = start.elapsed().as_secs_f64() * 1e6 / FRAMES as f64;
                        let sum = (width.to_bits(), glyphs);
                        assert_eq!(*checksums[usize::from(reuse)].get_or_insert(sum), sum);
                        timings[usize::from(reuse)].push(elapsed);
                    }
                }
                assert_eq!(checksums[0], checksums[1], "both modes lay out the same frames");
                for (reuse, samples) in [false, true].into_iter().zip(&mut timings) {
                    samples.sort_by(f64::total_cmp);
                    let median = samples[SAMPLES / 2];
                    println!(
                        "{:5} | {:5} | {reuse:5} | {:10} | {median:15.1} | {:13.1} | {:13.3}",
                        if mixed { "mixed" } else { "ascii" },
                        if zoom { "zoom" } else { "fixed" },
                        runs.len(),
                        samples[0],
                        median / runs.len() as f64,
                    );
                }
            }
        }
        Ok(())
    }

    #[test]
    fn zoom_shapes_are_bounded_and_can_be_released_under_memory_pressure() -> Result<()> {
        let system = text_system()?;
        let font_id = system.font_id(&gpui::font("Open Sans"))?;
        for id in 0..3000 {
            let text = format!("line {id}");
            let runs = [FontRun { len: text.len(), font_id }];
            system.layout_line(&text, gpui::px(14.), &runs);
        }
        let count = system.0.read().shapes.iter().flatten().count();
        assert!(count > 1440 && count <= SHAPE_SETS * SHAPE_WAYS);
        for id in 0..1024 {
            let text = format!("{id:0128}");
            system.layout_line(&text, gpui::px(14.), &[FontRun { len: text.len(), font_id }]);
        }
        for set in system.0.read().shapes.chunks_exact(SHAPE_WAYS) {
            assert!(set.iter().flatten().map(|s| s.text.len()).sum::<usize>() <= SHAPE_SET_BYTES);
        }
        system.clear_run_shapes();
        assert_eq!(system.0.read().shapes.capacity(), 0);
        assert!(!layout_text(&system, "resume")?.runs.is_empty());
        Ok(())
    }

    #[test]
    fn zoom_reuses_shaping_but_recomputes_exact_glyph_positions() -> Result<()> {
        let system = text_system()?;
        let font_id = system.font_id(&gpui::font("Open Sans"))?;
        for text in ["console => office 123", "café", "e\u{301} 문서", "a שלום b"] {
            let runs = [FontRun { len: text.len(), font_id }];
            for size in [11.125, 14., 19.75, 24.375] {
                let first = system.0.write().shape_run(text, &runs);
                let zoomed = system.layout_line(text, gpui::px(size), &runs);
                assert!(Arc::ptr_eq(&first, &system.0.write().shape_run(text, &runs)));
                let fresh = system.0.write().layout_run(text, gpui::px(size), &runs, false);
                assert_eq!(format!("{zoomed:?}"), format!("{fresh:?}"));
            }
        }
        system.add_fonts(vec![Cow::Borrowed(OPEN_SANS)])?;
        assert!(system.0.read().shapes.is_empty());
        Ok(())
    }

    #[test]
    fn integer_pen_swash_matches_the_combined_physical_strike() -> Result<()> {
        let system = text_system()?;
        let font_id = system.font_id(&gpui::font("Open Sans"))?;
        for ch in ['W', 'g', 'j', 'é'] {
            let glyph_id = system.glyph_for_char(font_id, ch).unwrap();
            let render = |font_size: f32, scale_factor: f32| -> Result<_> {
                let params = RenderGlyphParams {
                    font_id,
                    glyph_id,
                    font_size: gpui::px(font_size),
                    subpixel_variant: gpui::point(0, 0),
                    scale_factor,
                    is_emoji: false,
                    subpixel_rendering: false,
                    dilation: 0,
                    grid_mask: true,
                    treatment: gpui::GlyphTreatment::Fill,
                };
                let bounds = system.glyph_raster_bounds(&params)?;
                let (_, pixels) = system.rasterize_glyph(&params, bounds)?;
                assert!(pixels.iter().any(|&coverage| coverage != 0));
                Ok((bounds, pixels))
            };
            for strike in [12., 22., 34., 42.] {
                let reference = render(strike, 1.)?;
                for font in [10.5, 12.25, 14.] {
                    assert_eq!(render(font, strike / font)?, reference, "{ch} at {strike}");
                }
            }
        }
        Ok(())
    }

    #[test]
    fn cached_font_resolution_does_not_wait_for_cold_lookups() -> Result<()> {
        for family in [".ZedSans", "Missing Font"] {
            let platform_text_system =
                Arc::new(CosmicTextSystem::new_without_system_fonts("IBM Plex Sans"));
            platform_text_system.add_fonts(vec![zed_sans()])?;
            let text_system = gpui::TextSystem::new(platform_text_system.clone());
            let cached = gpui::font(family);
            let expected = platform_text_system.font_id(&gpui::font(".ZedSans"))?;
            assert_eq!(text_system.resolve_font(&cached), expected);
            let (sender, receiver) = mpsc::channel();

            thread::scope(|scope| {
                let backend = platform_text_system.0.read();
                let deadline = Instant::now() + Duration::from_secs(5);
                let cold = scope.spawn(|| text_system.resolve_font(&cached.clone().bold()));
                while !platform_text_system.0.is_locked_exclusive() && Instant::now() < deadline {
                    thread::yield_now();
                }
                let cold_waiting = platform_text_system.0.is_locked_exclusive();
                let warm = scope.spawn(|| sender.send(text_system.resolve_font(&cached)));
                let result =
                    receiver.recv_timeout(deadline.saturating_duration_since(Instant::now()));
                drop(backend);
                let cold_result = cold.join();
                let warm_result = warm.join();

                assert!(cold_waiting);
                assert_eq!(result.expect("cached lookup blocked"), expected);
                assert_eq!(cold_result.expect("cold lookup panicked"), expected);
                warm_result
                    .expect("warm lookup panicked")
                    .expect("receiver dropped");
            });
        }
        Ok(())
    }

    #[test]
    fn adding_fonts_retries_cached_font_failures() -> Result<()> {
        let platform_text_system = Arc::new(CosmicTextSystem::new_without_system_fonts("Lilex"));
        let text_system = gpui::TextSystem::new(platform_text_system.clone());
        text_system.add_fonts(vec![zed_sans()])?;
        let original_fallback = platform_text_system.font_id(&gpui::font(".ZedSans"))?;
        let requests = [
            gpui::Font::default(),
            gpui::font("Lilex"),
            gpui::font("Missing Font"),
        ];
        for requested in &requests {
            assert_eq!(text_system.resolve_font(requested), original_fallback);
        }
        assert_eq!(
            text_system.get_font_for_id(original_fallback),
            Some(gpui::font(".ZedSans"))
        );

        text_system.add_fonts(vec![zed_mono()])?;
        for (requested, resolved) in requests.iter().zip([".SystemUIFont", "Lilex", ".ZedMono"]) {
            let installed = platform_text_system.font_id(&gpui::font(resolved))?;
            assert_ne!(installed, original_fallback);
            assert_eq!(text_system.resolve_font(requested), installed);
        }
        Ok(())
    }

    #[test]
    fn font_properties_describe_the_selected_face() -> Result<()> {
        let text_system = text_system()?;
        let regular = gpui::font("Open Sans");
        let regular_id = text_system.font_id(&regular)?;
        for (weight, style) in [
            (gpui::FontWeight::MEDIUM, gpui::FontStyle::Normal),
            (gpui::FontWeight::BOLD, gpui::FontStyle::Italic),
            (gpui::FontWeight::NORMAL, gpui::FontStyle::Oblique),
        ] {
            let requested = Font {
                weight,
                style,
                ..regular.clone()
            };
            let font_id = text_system.font_id(&requested)?;
            assert_eq!(font_id, regular_id);
            // The only face is SemiBold, which no request names.
            assert_eq!(
                text_system.font_weight_and_style(font_id)?,
                (gpui::FontWeight::SEMIBOLD, gpui::FontStyle::Normal)
            );
        }
        Ok(())
    }

    fn layout_text(text_system: &CosmicTextSystem, text: &str) -> Result<LineLayout> {
        let font_id = text_system.font_id(&gpui::font("Open Sans"))?;
        let runs = [FontRun {
            len: text.len(),
            font_id,
        }];
        Ok(text_system.layout_line(text, gpui::px(14.0), &runs))
    }

    /// Mirrors the original crash: mixed-direction text reaching the shaper
    /// through `shape_text`, which only splits lines on `\n`.
    #[test]
    fn shape_text_with_mixed_direction_paragraphs() -> Result<()> {
        let platform_text_system = Arc::new(text_system()?);
        let text_system = Arc::new(gpui::TextSystem::new(platform_text_system));
        let window_text_system = gpui::WindowTextSystem::new(text_system);

        let text: SharedString = "first line\n\u{05d0}\u{001c}A".into();
        let runs = [gpui::TextRun {
            len: text.len(),
            font: gpui::font("Open Sans"),
            ..Default::default()
        }];

        let lines = window_text_system.shape_text(text, gpui::px(14.0), &runs, None, None)?;

        assert_eq!(lines.len(), 2);
        assert_eq!(lines[1].len(), "\u{05d0}\u{001c}A".len());
        assert!(lines[1].width() > Pixels::ZERO);
        Ok(())
    }

    #[cfg(feature = "test-support")]
    #[test]
    fn reports_graphemes_that_exhaust_font_fallback() -> Result<()> {
        let platform_text_system = Arc::new(text_system()?);
        let dispatcher = gpui::TestDispatcher::new(0);
        let cx =
            gpui::TestAppContext::build_with_text_system(dispatcher, None, platform_text_system);
        let observed = Rc::new(RefCell::new(Vec::new()));
        let _subscription = cx.update(|cx| {
            let observed = observed.clone();
            cx.on_missing_glyphs(move |missing_glyphs, _| {
                observed.borrow_mut().extend_from_slice(missing_glyphs);
            })
        });
        let text: SharedString = "界".into();

        cx.update(|cx| {
            let text_system = gpui::WindowTextSystem::new(cx.text_system().clone());
            let runs = [gpui::TextRun {
                len: text.len(),
                font: gpui::font("Open Sans"),
                ..Default::default()
            }];
            text_system.shape_line(text, gpui::px(14.0), &runs, None);
        });
        cx.run_until_parked();

        let observed = observed.borrow();
        assert_eq!(observed.len(), 1);
        assert_eq!(observed[0].grapheme(), "界");
        assert_eq!(
            observed[0].font_class(),
            gpui::FallbackFontClass::Proportional
        );
        Ok(())
    }

    #[test]
    fn combines_missing_glyphs_from_one_grapheme() -> Result<()> {
        let text_system = text_system()?;
        let font_id = text_system.font_id(&gpui::font("Open Sans"))?;
        let text = "x\u{0301}";
        let runs = [FontRun {
            len: text.len(),
            font_id,
        }];

        let missing_glyphs = text_system
            .0
            .read()
            .missing_glyphs(text, &runs, [0, "x".len()]);

        assert_eq!(missing_glyphs.len(), 1);
        assert_eq!(missing_glyphs[0].grapheme(), text);
        Ok(())
    }

    #[test]
    fn adding_fonts_invalidates_cached_line_layouts() -> Result<()> {
        let platform_text_system = Arc::new(text_system()?);
        let text_system = Arc::new(gpui::TextSystem::new(platform_text_system.clone()));
        let window_text_system = gpui::WindowTextSystem::new(text_system.clone());
        let text: SharedString = "cached text".into();
        let runs = [gpui::TextRun {
            len: text.len(),
            font: gpui::font("Open Sans"),
            ..Default::default()
        }];

        let first_layout = window_text_system.shape_line(text.clone(), gpui::px(14.0), &runs, None);
        let cached_layout =
            window_text_system.shape_line(text.clone(), gpui::px(14.0), &runs, None);
        assert!(std::ptr::eq::<LineLayout>(
            &**first_layout,
            &**cached_layout
        ));
        let loaded_font_count = platform_text_system.0.read().loaded_fonts.len();

        text_system.add_fonts(vec![Cow::Borrowed(JETBRAINS_MONO)])?;

        let refreshed_layout = window_text_system.shape_line(text, gpui::px(14.0), &runs, None);
        assert!(!std::ptr::eq::<LineLayout>(
            &**first_layout,
            &**refreshed_layout
        ));
        assert_eq!(
            platform_text_system.0.read().loaded_fonts.len(),
            loaded_font_count
        );
        Ok(())
    }

    #[test]
    fn layout_line_with_mixed_direction_paragraphs() -> Result<()> {
        let text_system = text_system()?;

        for separator in SEPARATORS {
            for text in [
                format!("\u{05d0}{separator}A"),
                format!("A{separator}\u{05d0}"),
            ] {
                let layout = layout_text(&text_system, &text)?;

                assert_eq!(layout.len, text.len(), "{text:?}");
                assert!(layout.width > Pixels::ZERO, "{text:?}");
                assert!(
                    layout.runs.iter().any(|run| !run.glyphs.is_empty()),
                    "{text:?}"
                );
            }
        }

        Ok(())
    }

    #[test]
    fn layout_line_with_separators_at_line_edges() -> Result<()> {
        let text_system = text_system()?;

        for text in [
            "\u{001c}",
            "\u{001c}\u{001c}",
            "\u{001c}\u{05d0}",
            "\u{05d0}\u{001c}",
            "\u{05d0}\u{001c}\u{001c}A",
            "\u{001c}\u{05d0}\u{001c}A\u{001c}",
        ] {
            let layout = layout_text(&text_system, text)?;
            assert_eq!(layout.len, text.len(), "{text:?}");
        }

        Ok(())
    }

    /// Glyph indices must stay absolute and positions ordered across segment
    /// boundaries, otherwise cursor placement and hit testing desync. Uses
    /// single-direction text so visual order matches logical order.
    #[test]
    fn layout_line_keeps_indices_and_positions_ordered_across_paragraphs() -> Result<()> {
        let text_system = text_system()?;
        let text = "ab\u{001c}cd\u{2029}ef";
        let layout = layout_text(&text_system, text)?;

        let glyphs: Vec<_> = layout.runs.iter().flat_map(|run| &run.glyphs).collect();
        assert!(!glyphs.is_empty());

        for glyph in &glyphs {
            assert!(glyph.index < text.len(), "{:?}", glyph.index);
            assert!(text.is_char_boundary(glyph.index), "{:?}", glyph.index);
        }
        for pair in glyphs.windows(2) {
            assert!(pair[0].index < pair[1].index);
            assert!(pair[0].position.x <= pair[1].position.x);
        }

        // Every segment contributes width, so the whole line is wider than its
        // leading paragraph alone.
        assert!(layout.width > layout_text(&text_system, "ab")?.width);
        Ok(())
    }

    /// A font run boundary that does not line up with a paragraph boundary must
    /// still be clipped to the right segments.
    #[test]
    fn layout_line_with_font_run_straddling_a_separator() -> Result<()> {
        let text_system = text_system()?;
        let font_id = text_system.font_id(&gpui::font("Open Sans"))?;
        let text = "ab\u{001c}\u{05d0}\u{05d1}";

        // The run boundary falls inside the trailing RTL paragraph.
        let runs = [
            FontRun {
                len: "ab\u{001c}\u{05d0}".len(),
                font_id,
            },
            FontRun {
                len: "\u{05d1}".len(),
                font_id,
            },
        ];
        let layout = text_system.layout_line(text, gpui::px(14.0), &runs);

        assert_eq!(layout.len, text.len());
        assert!(layout.width > Pixels::ZERO);
        Ok(())
    }

    /// Lines with no separator take the fast path and must be shaped exactly as
    /// they were before paragraph splitting existed.
    #[test]
    fn layout_line_without_separators_takes_fast_path() -> Result<()> {
        let text_system = text_system()?;

        for text in [
            "hello world",
            "\u{05d0}\u{05d1}\u{05d2}",
            "mixed \u{05d0}\u{05d1}",
        ] {
            assert!(!contains_paragraph_separator(text), "{text:?}");
            let layout = layout_text(&text_system, text)?;
            assert_eq!(layout.len, text.len(), "{text:?}");
            assert!(layout.width > Pixels::ZERO, "{text:?}");
        }

        Ok(())
    }

    /// cosmic-text sums word widths to get a line's width but accumulates glyph
    /// advances to position glyphs, so a trailing zero-advance glyph (here a
    /// zero-width space) can land a few ulps past the width. When that glyph is a
    /// wrap boundary, the row before it extends past the line's width, and hit
    /// testing in that sliver used to panic (ZED-BW8, ZED-75K, ZED-81Z).
    ///
    /// Needs an advance f32 can't represent: 13px * 0.6em = 7.8px. Open Sans
    /// (2048 units per em) sums exactly, and at 14px this font lands below.
    #[test]
    fn index_for_position_past_line_width() -> Result<()> {
        let platform_text_system =
            CosmicTextSystem::new_without_system_fonts("JetBrainsMono Nerd Font");
        platform_text_system.add_fonts(vec![Cow::Borrowed(JETBRAINS_MONO)])?;
        let text_system = Arc::new(gpui::TextSystem::new(Arc::new(platform_text_system)));
        let window_text_system = gpui::WindowTextSystem::new(text_system);
        let text: SharedString = "Warning: this will delete files\u{200b}".into();
        let runs = [gpui::TextRun {
            len: text.len(),
            font: gpui::font("JetBrainsMono Nerd Font"),
            ..Default::default()
        }];
        let lines =
            window_text_system.shape_text(text, gpui::px(13.), &runs, Some(gpui::px(4.)), None)?;
        let line = &lines[0];
        let width = line.unwrapped_layout.width;
        let boundary_glyph = |row: usize| {
            let boundary = line.wrap_boundaries()[row];
            &line.runs()[boundary.run_ix].glyphs[boundary.glyph_ix]
        };
        let row = (1..line.wrap_boundaries().len())
            .find(|row| boundary_glyph(*row).position.x > width)
            .expect("trailing zero-width space should be a wrap boundary past the line width");
        let row_start_x = f32::from(boundary_glyph(row - 1).position.x);
        let row_end = boundary_glyph(row);

        let mut x = f32::from(width) - row_start_x;
        while x + row_start_x < f32::from(width) {
            x = x.next_up();
        }
        assert!(gpui::px(x + row_start_x) < row_end.position.x);

        let line_height = gpui::px(20.);
        let position = gpui::point(gpui::px(x), line_height * row as f32 + gpui::px(1.));
        assert_eq!(
            line.index_for_position(position, line_height),
            Err(row_end.index)
        );
        Ok(())
    }

    #[test]
    fn paragraph_separator_detection() {
        for separator in SEPARATORS {
            assert!(is_paragraph_separator(*separator), "{separator:?}");
            assert!(contains_paragraph_separator(&format!("a{separator}b")));
        }

        for text in [
            "",
            "plain ascii",
            "\u{05d0}",
            "tab\there",
            "emoji \u{1f600}",
        ] {
            assert!(!contains_paragraph_separator(text), "{text:?}");
        }
    }

    #[test]
    fn font_runs_are_clipped_to_segment() {
        let runs = [
            FontRun {
                len: 3,
                font_id: fid(1),
            },
            FontRun {
                len: 4,
                font_id: fid(2),
            },
        ];

        assert_eq!(clip_font_runs(&runs, 0..7).as_slice(), &runs);
        assert_eq!(
            clip_font_runs(&runs, 2..5).as_slice(),
            &[
                FontRun {
                    len: 1,
                    font_id: fid(1)
                },
                FontRun {
                    len: 2,
                    font_id: fid(2)
                },
            ]
        );
        assert_eq!(
            clip_font_runs(&runs, 3..7).as_slice(),
            &[FontRun {
                len: 4,
                font_id: fid(2)
            }]
        );
        assert!(clip_font_runs(&runs, 5..5).is_empty());
    }

    #[test]
    fn primary_wins_over_current_fallback_when_primary_covers() {
        let primary = fid(0);
        let fb = chain(&[1, 2]);
        let covers = |id: FontId, _: char| id == fid(0) || id == fid(1);
        let no_emoji = |_: FontId| false;
        assert_eq!(
            pick_covering_slot('a', false, Some(0), primary, &fb, &covers, &no_emoji),
            None
        );
    }

    #[test]
    fn primary_preferred_over_fallback_when_both_cover() {
        let primary = fid(0);
        let fb = chain(&[1]);
        let covers = |_: FontId, _: char| true;
        let no_emoji = |_: FontId| false;
        assert_eq!(
            pick_covering_slot('a', false, None, primary, &fb, &covers, &no_emoji),
            None
        );
    }

    #[test]
    fn vs16_prefers_color_emoji_fallback_over_primary() {
        let primary = fid(0);
        let fb = chain(&[1, 2]);
        let covers = |id: FontId, ch: char| ch == '\u{26a0}' && (id == primary || id == fid(2));
        let is_emoji = |id: FontId| id == fid(2);
        let text = "\u{26a0}\u{fe0f}";
        let spans = compute_run_spans(text, 0, text.len(), primary, &fb, &covers, &is_emoji);
        assert_eq!(spans.as_slice(), &[span(0, text.len(), Some(1), fid(2))]);
    }

    #[test]
    fn falls_through_chain_in_order() {
        let primary = fid(0);
        let fb = chain(&[1, 2, 3]);
        // only fallback 2 at index 1 covers.
        let covers = |id: FontId, _: char| id == fid(2);
        let no_emoji = |_: FontId| false;
        assert_eq!(
            pick_covering_slot('字', false, None, primary, &fb, &covers, &no_emoji),
            Some(1)
        );
    }

    #[test]
    fn no_coverage_returns_primary() {
        let primary = fid(0);
        let fb = chain(&[1, 2]);
        let covers = |_: FontId, _: char| false;
        let no_emoji = |_: FontId| false;
        // nothing covers. return `None` so the `cosmic-text` built in script
        // fallback can take over during shaping.
        assert_eq!(
            pick_covering_slot('\u{1F600}', false, Some(1), primary, &fb, &covers, &no_emoji),
            None
        );
    }

    #[test]
    fn empty_chain_always_returns_primary() {
        let primary = fid(0);
        let fb: SmallVec<[(FontId, SharedString); 4]> = SmallVec::new();
        let covers = |_: FontId, _: char| false;
        let no_emoji = |_: FontId| false;
        assert_eq!(
            pick_covering_slot('a', false, None, primary, &fb, &covers, &no_emoji),
            None
        );
    }

    #[test]
    fn slot_font_id_resolution() {
        let primary = fid(7);
        let fb = chain(&[10, 20]);
        assert_eq!(slot_font_id(None, primary, &fb), fid(7));
        assert_eq!(slot_font_id(Some(0), primary, &fb), fid(10));
        assert_eq!(slot_font_id(Some(1), primary, &fb), fid(20));
    }

    #[test]
    fn run_spans_with_no_chain_emit_one_primary_span() {
        let primary = fid(0);
        let fb: SmallVec<[(FontId, SharedString); 4]> = SmallVec::new();
        let covers = |_: FontId, _: char| false;
        let no_emoji = |_: FontId| false;
        let text = "hello";
        let spans = compute_run_spans(text, 0, text.len(), primary, &fb, &covers, &no_emoji);
        assert_eq!(spans.as_slice(), &[span(0, text.len(), None, primary)]);
    }

    #[test]
    fn run_spans_use_byte_offsets_for_multibyte_chars() {
        let primary = fid(0);
        let fb = chain(&[1]);
        // primary covers ascii. fallback covers cjk.
        let covers = |id: FontId, ch: char| {
            if id == primary {
                ch.is_ascii()
            } else {
                !ch.is_ascii()
            }
        };
        let no_emoji = |_: FontId| false;
        let text = "a字b";
        let spans = compute_run_spans(text, 0, text.len(), primary, &fb, &covers, &no_emoji);
        // '字' is 3 bytes so split is at 1 then 4.
        assert_eq!(
            spans.as_slice(),
            &[
                span(0, 1, None, primary),
                span(1, 4, Some(0), fid(1)),
                span(4, 5, None, primary),
            ]
        );
    }

    #[test]
    fn run_spans_respect_run_offset() {
        let primary = fid(0);
        let fb = chain(&[1]);
        let covers = |id: FontId, ch: char| {
            if id == primary {
                ch.is_ascii()
            } else {
                !ch.is_ascii()
            }
        };
        let no_emoji = |_: FontId| false;
        // outer text has a prefix that is not part of this run.
        let text = "xx字y";
        let run_offset = 2;
        let run_len = text.len() - run_offset;
        let spans = compute_run_spans(text, run_offset, run_len, primary, &fb, &covers, &no_emoji);
        assert_eq!(
            spans.as_slice(),
            &[span(2, 5, Some(0), fid(1)), span(5, 6, None, primary)]
        );
    }

    #[test]
    fn run_spans_keep_combining_marks_with_base_in_fallback() {
        let primary = fid(0);
        let fb = chain(&[1]);
        // primary covers ascii only. fallback covers the base char.
        // combining mark must stay in the fallback span even when fallback
        // does not advertise coverage of it.
        let covers = |id: FontId, ch: char| {
            if id == primary {
                ch.is_ascii()
            } else {
                ch == '\u{0905}'
            }
        };
        let no_emoji = |_: FontId| false;
        // \u{0905} devanagari short a + \u{0902} candrabindu mark.
        let text = "\u{0905}\u{0902}";
        let spans = compute_run_spans(text, 0, text.len(), primary, &fb, &covers, &no_emoji);
        assert_eq!(spans.as_slice(), &[span(0, text.len(), Some(0), fid(1))]);
    }

    #[test]
    fn run_spans_keep_zwj_inside_emoji_cluster() {
        let primary = fid(0);
        let fb = chain(&[1]);
        // only fallback covers the emoji codepoints. zwj must not split.
        let covers = |id: FontId, ch: char| id == fid(1) && ch != '\u{200D}';
        let no_emoji = |_: FontId| false;
        // family zwj sequence woman zwj girl.
        let text = "\u{1F469}\u{200D}\u{1F467}";
        let spans = compute_run_spans(text, 0, text.len(), primary, &fb, &covers, &no_emoji);
        assert_eq!(spans.as_slice(), &[span(0, text.len(), Some(0), fid(1))]);
    }

    #[test]
    fn run_spans_collapse_adjacent_same_slot() {
        let primary = fid(0);
        let fb = chain(&[1]);
        let covers = |id: FontId, ch: char| {
            if id == primary {
                ch.is_ascii()
            } else {
                !ch.is_ascii()
            }
        };
        let no_emoji = |_: FontId| false;
        let text = "字字字";
        let spans = compute_run_spans(text, 0, text.len(), primary, &fb, &covers, &no_emoji);
        assert_eq!(spans.as_slice(), &[span(0, text.len(), Some(0), fid(1))]);
    }

    #[test]
    fn emoji_fallback_without_latin_m_beats_monochrome_emoji() -> Result<()> {
        let text_system = CosmicTextSystem::new_without_system_fonts("JetBrainsMono Nerd Font");
        // Add monochrome Noto Emoji BEFORE color Noto Color Emoji, matching
        // server_fonts.rs slot order (slot 4 before slot 6).
        text_system.add_fonts(vec![
            Cow::Borrowed(include_bytes!(
                "../../../frontends/godot/extension/fonts/JetBrainsMonoNerdFont-Regular.ttf"
            )),
            Cow::Borrowed(include_bytes!(
                "../../../frontends/godot/extension/fonts/NotoEmoji-Regular.ttf"
            )),
            Cow::Borrowed(include_bytes!(
                "../../../frontends/godot/extension/fonts/NotoColorEmoji.ttf"
            )),
        ])?;
        let mut primary = gpui::font("JetBrainsMono Nerd Font");
        primary.fallbacks = Some(gpui::FontFallbacks::from_fonts(vec![
            "Noto Color Emoji".into(),
            "Noto Emoji".into(),
        ]));
        let font_id = text_system.font_id(&primary)?;
        let line = text_system.layout_line(
            "😀",
            gpui::px(16.),
            &[gpui::FontRun { len: "😀".len(), font_id }],
        );
        let glyphs: Vec<_> = line.runs.iter().flat_map(|r| &r.glyphs).collect();
        assert_eq!(glyphs.len(), 1);
        assert!(glyphs[0].is_emoji, "expected color emoji glyph, got monochrome");

        // VS16 (\u{fe0f}) must route ⚠️ to the color emoji font even though
        // JetBrainsMono Nerd Font covers monochrome ⚠.
        let warn = "\u{26a0}\u{fe0f}";
        let warn_line = text_system.layout_line(
            warn,
            gpui::px(16.),
            &[gpui::FontRun { len: warn.len(), font_id }],
        );
        let warn_glyphs: Vec<_> = warn_line.runs.iter().flat_map(|r| &r.glyphs).collect();
        assert!(
            warn_glyphs.iter().any(|g| g.is_emoji),
            "expected VS16 warning sign to render as color emoji"
        );
        Ok(())
    }

    #[test]
    fn run_spans_empty_run_returns_no_spans() {
        let primary = fid(0);
        let fb = chain(&[1]);
        let covers = |_: FontId, _: char| true;
        let no_emoji = |_: FontId| false;
        let spans = compute_run_spans("anything", 3, 0, primary, &fb, &covers, &no_emoji);
        assert!(spans.is_empty());
    }
}
