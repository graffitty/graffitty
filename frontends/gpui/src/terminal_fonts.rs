//! The terminal's font set from the server's `terminal_font`
//! manifest: four styles, fallback families, symbol maps and OpenType
//! features.
//!
//! Manifest slots (apps/server fonts.rs): 0–3 the styles, 4 Noto Emoji,
//! 5 JuliaMono, 6 Noto Color Emoji, then four styles per configured fallback
//! family and per symbol-map family (`symbol_range` set).
use gpui::{Font, FontFallbacks, FontFeatures, FontStyle, FontVariations, FontWeight, SharedString, font};
use std::sync::Arc;

/// The bundled terminal font, drawn while the server's primary face loads.
pub const STAND_IN: &str = "JetBrainsMono Nerd Font";
/// Bundled fallback families embedded in the binary.
pub const BUNDLED_NOTO_EMOJI: &str = "Noto Emoji";
pub const BUNDLED_JULIA_MONO: &str = "JuliaMono";
#[cfg(not(any(target_os = "macos", target_os = "ios")))]
pub const BUNDLED_COLOR_EMOJI: Option<&str> = Some("Noto Color Emoji");
#[cfg(any(target_os = "macos", target_os = "ios"))]
pub const BUNDLED_COLOR_EMOJI: Option<&str> = Some("Apple Color Emoji");

const NOTO_MONO: usize = 0;
const JULIA: usize = 1;
const COLOR: usize = 2;

/// One manifest face's family name plus its own OpenType features and
/// variation axes.
#[derive(Clone, Debug, PartialEq)]
pub struct FaceSpec {
    pub family: SharedString,
    pub features: Vec<(String, u32)>,
    pub variations: Vec<(String, f32)>,
    /// A chosen file's own weight and style. Other faces of its family may be
    /// installed, so the slot's bold or italic must not replace it.
    pub own: Option<(FontWeight, FontStyle)>,
}

#[derive(Clone, Debug, PartialEq)]
struct ResolvedFace {
    own: Option<(FontWeight, FontStyle)>,
    family: SharedString,
    features: FontFeatures,
    variations: FontVariations,
}

fn resolve_face(spec: FaceSpec, ligatures: bool) -> ResolvedFace {
    let mut tags = spec.features;
    if !ligatures {
        for tag in ["calt", "liga", "dlig"] {
            tags.retain(|(t, _)| t != tag);
            tags.push((tag.into(), 0));
        }
    }
    ResolvedFace {
        own: spec.own,
        family: spec.family,
        features: FontFeatures(Arc::new(tags)),
        variations: FontVariations(Arc::new(spec.variations)),
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct FontSet {
    /// The regular face's family; `styles` holds explicit regular/bold/italic/bold-italic
    /// faces from manifest slots 0..4.
    pub family: SharedString,
    styles: [ResolvedFace; 4],
    /// Per-codepoint faces: (first, last, regular/bold/italic/bold-italic).
    symbol_maps: Vec<(u32, u32, [ResolvedFace; 4])>,
    /// Fallback chains for wide cells, dingbats and other text: configured
    /// families, then the bundled emoji and math fonts in a per-cell
    /// order. The OS fills in what none covers.
    chains: [FontFallbacks; 3],
}

impl Default for FontSet {
    fn default() -> Self {
        Self::new(
            STAND_IN.into(),
            vec![],
            [
                Some(BUNDLED_NOTO_EMOJI.into()),
                Some(BUNDLED_JULIA_MONO.into()),
                BUNDLED_COLOR_EMOJI.map(str::to_owned),
            ],
            vec![],
            &[],
            &[],
            true,
        )
    }
}

impl FontSet {
    /// `fallbacks` are the configured families that are ready, `bundled` Noto
    /// Emoji, JuliaMono and Noto Color Emoji when ready. Without ligatures,
    /// `calt`, `liga` and `dlig` are off.
    pub fn new(
        family: SharedString,
        fallbacks: Vec<String>,
        bundled: [Option<String>; 3],
        symbol_maps: Vec<(u32, u32, SharedString)>,
        features: &[(String, u32)],
        variations: &[(String, f32)],
        ligatures: bool,
    ) -> Self {
        Self::with_styles(
            [family.clone(), family.clone(), family.clone(), family],
            fallbacks,
            bundled,
            symbol_maps,
            features,
            variations,
            ligatures,
        )
    }

    pub fn with_styles(
        styles: [SharedString; 4],
        fallbacks: Vec<String>,
        bundled: [Option<String>; 3],
        symbol_maps: Vec<(u32, u32, SharedString)>,
        features: &[(String, u32)],
        variations: &[(String, f32)],
        ligatures: bool,
    ) -> Self {
        let make = |family: SharedString| FaceSpec {
            family,
            features: features.to_vec(),
            variations: variations.to_vec(),
            own: None,
        };
        let styles = styles.map(make);
        let symbol_maps = symbol_maps
            .into_iter()
            .map(|(first, last, family)| {
                let spec = make(family);
                (first, last, [spec.clone(), spec.clone(), spec.clone(), spec])
            })
            .collect();
        Self::with_faces(styles, fallbacks, bundled, symbol_maps, ligatures)
    }

    /// Construct a `FontSet` preserving per-face OpenType features and
    /// variation axes for every primary style and symbol-map style slot.
    pub fn with_faces(
        styles: [FaceSpec; 4],
        fallbacks: Vec<String>,
        bundled: [Option<String>; 3],
        symbol_maps: Vec<(u32, u32, [FaceSpec; 4])>,
        ligatures: bool,
    ) -> Self {
        let styles = styles.map(|spec| resolve_face(spec, ligatures));
        let symbol_maps = symbol_maps
            .into_iter()
            .map(|(first, last, specs)| (first, last, specs.map(|spec| resolve_face(spec, ligatures))))
            .collect();
        let chain = |order: [usize; 3]| {
            let mut list = fallbacks.clone();
            list.extend(order.iter().filter_map(|&i| bundled[i].clone()));
            FontFallbacks(Arc::new(list))
        };
        Self {
            family: styles[0].family.clone(),
            styles,
            symbol_maps,
            chains: [
                chain([COLOR, NOTO_MONO, JULIA]),
                chain([JULIA, NOTO_MONO, COLOR]),
                chain([NOTO_MONO, JULIA, COLOR]),
            ],
        }
    }

    /// The regular face, for metrics.
    pub fn primary(&self) -> Font {
        let regular = &self.styles[0];
        let mut face = font(regular.family.clone());
        face.features = regular.features.clone();
        face.variations = regular.variations.clone();
        if let Some((weight, style)) = regular.own {
            (face.weight, face.style) = (weight, style);
        }
        face
    }

    /// The face for a run starting with `text`: a symbol map's family if it
    /// claims the first character (the primary family is its fallback), else
    /// the primary with the fallback chain for this kind of cell.
    pub fn face(&self, text: &str, wide: bool, bold: bool, italic: bool) -> Font {
        let cp = text.chars().next().map_or(0, u32::from);
        let chain = if wide || text.contains('\u{fe0f}') {
            0
        } else if (0x2700..=0x27bf).contains(&cp) {
            1
        } else {
            2
        };
        let mut fallbacks = self.chains[chain].clone();
        let style_idx = (usize::from(italic) << 1) | usize::from(bold);
        let styled_primary = &self.styles[style_idx];
        let chosen = match self.symbol_maps.iter().find(|(first, last, _)| (*first..=*last).contains(&cp)) {
            Some((_, _, faces)) => {
                let mut list = vec![styled_primary.family.to_string()];
                list.extend(fallbacks.0.iter().cloned());
                fallbacks = FontFallbacks(Arc::new(list));
                &faces[style_idx]
            }
            None => styled_primary,
        };
        let (weight, style) = chosen.own.unwrap_or((
            if bold { FontWeight::BOLD } else { FontWeight::NORMAL },
            if italic { FontStyle::Italic } else { FontStyle::Normal },
        ));
        Font {
            family: chosen.family.clone(),
            features: chosen.features.clone(),
            variations: chosen.variations.clone(),
            fallbacks: Some(fallbacks),
            weight,
            style,
        }
    }

    /// Whether a run may continue from `a` to `b`: both outside symbol maps,
    /// or in the same one.
    pub fn same_face(&self, a: char, b: char) -> bool {
        let map = |c: char| self.symbol_maps.iter().position(|(first, last, _)| (*first..=*last).contains(&u32::from(c)));
        map(a) == map(b)
    }
}

#[cfg(test)]
mod tests {
    use super::FontSet;

    fn set(ligatures: bool) -> FontSet {
        FontSet::new(
            "Server Mono".into(),
            vec!["Noto Sans CJK KR".into()],
            [Some("Noto Emoji".into()), Some("JuliaMono".into()), None],
            vec![(0xe000, 0xf8ff, "Symbols Nerd Font".into())],
            &[("ss01".into(), 1), ("calt".into(), 1)],
            &[("wght".into(), 500.), ("CASL".into(), 0.5)],
            ligatures,
        )
    }

    #[test]
    fn fallbacks_follow_references_order_per_cell() {
        let fonts = set(true);
        let chain = |text: &str, wide| fonts.face(text, wide, false, false).fallbacks.unwrap().0.to_vec();
        assert_eq!(chain("a", false), ["Noto Sans CJK KR", "Noto Emoji", "JuliaMono"]);
        assert_eq!(chain("✂", false), ["Noto Sans CJK KR", "JuliaMono", "Noto Emoji"]);
        assert_eq!(chain("😀", true), ["Noto Sans CJK KR", "Noto Emoji", "JuliaMono"]);
        let color_fonts = FontSet::new(
            "Server Mono".into(),
            vec![],
            [Some("Noto Emoji".into()), Some("JuliaMono".into()), Some("Noto Color Emoji".into())],
            vec![],
            &[],
            &[],
            true,
        );
        assert_eq!(
            color_fonts.face("⚠\u{fe0f}", false, false, false).fallbacks.unwrap().0.to_vec(),
            ["Noto Color Emoji", "Noto Emoji", "JuliaMono"]
        );
        let bold = fonts.face("a", false, true, true);
        assert_eq!((bold.family.as_ref(), bold.weight, bold.style), ("Server Mono", gpui::FontWeight::BOLD, gpui::FontStyle::Italic));
    }

    #[test]
    fn symbol_maps_claim_their_range() {
        let fonts = set(true);
        let face = fonts.face("\u{e0b0}", false, false, false);
        assert_eq!(face.family.as_ref(), "Symbols Nerd Font");
        assert_eq!(face.fallbacks.unwrap().0[0], "Server Mono");
        assert!(!fonts.same_face('a', '\u{e0b0}'));
        assert!(fonts.same_face('a', 'b'));
    }

    #[test]
    fn ligatures_off_disables_contextual_alternates() {
        let tags = |fonts: FontSet| fonts.primary().features.0.to_vec();
        assert_eq!(tags(set(true)), [("ss01".to_owned(), 1), ("calt".to_owned(), 1)]);
        assert_eq!(tags(set(false)), [("ss01".to_owned(), 1), ("calt".to_owned(), 0), ("liga".to_owned(), 0), ("dlig".to_owned(), 0)]);
        assert_eq!(set(true).primary().variations.tag_value_list(), &[("wght".to_owned(), 500.), ("CASL".to_owned(), 0.5)]);
        assert_eq!(set(true).face("a", false, false, false).variations.tag_value_list(), &[("wght".to_owned(), 500.), ("CASL".to_owned(), 0.5)]);
    }

    #[test]
    fn default_font_set_includes_bundled_fallbacks() {
        let fonts = FontSet::default();
        let text_chain = fonts.face("a", false, false, false).fallbacks.unwrap().0.to_vec();
        assert!(text_chain.iter().any(|f| f == super::BUNDLED_NOTO_EMOJI));
        assert!(text_chain.iter().any(|f| f == super::BUNDLED_JULIA_MONO));
        if let Some(color_emoji) = super::BUNDLED_COLOR_EMOJI {
            let wide_chain = fonts.face("😀", true, false, false).fallbacks.unwrap().0.to_vec();
            assert_eq!(wide_chain.first().map(String::as_str), Some(color_emoji));
        }
    }

    #[test]
    fn spinner_dingbats_use_juliamono_and_clock_uses_color_emoji_from_vt_snapshot() {
        let mut vt = graffitty_terminal_core::new_vt(80, 24, 100).unwrap();
        vt.vt_write("✢✳✻✽ ⏰".as_bytes());
        let frame = graffitty_terminal_core::screen::snapshot(&vt, 80, 24, false).unwrap();
        let fonts = FontSet::default();
        let mut stars = 0;
        let mut clock = 0;
        for cell in &frame.lines[0] {
            let Some(ch) = cell.2.chars().next() else { continue };
            let cp = u32::from(ch);
            if matches!(cp, 0x2722 | 0x2733 | 0x273b | 0x273d) {
                assert_eq!(cell.1, 1, "text spinner dingbat U+{cp:04X} must occupy one cell");
                let chain = fonts.face(&cell.2, cell.1 == 2, false, false).fallbacks.unwrap().0.to_vec();
                assert_eq!(
                    chain.first().map(String::as_str),
                    Some(super::BUNDLED_JULIA_MONO),
                    "one-cell dingbat U+{cp:04X} must prefer JuliaMono",
                );
                stars += 1;
            }
            if cp == 0x23f0 {
                assert_eq!(cell.1, 2, "wide clock emoji U+23F0 must occupy two cells");
                if let Some(color_emoji) = super::BUNDLED_COLOR_EMOJI {
                    let chain = fonts.face(&cell.2, cell.1 == 2, false, false).fallbacks.unwrap().0.to_vec();
                    assert_eq!(
                        chain.first().map(String::as_str),
                        Some(color_emoji),
                        "wide clock U+23F0 must prefer color emoji",
                    );
                }
                clock += 1;
            }
        }
        assert_eq!(stars, 4, "all four text spinner dingbats must be present");
        assert_eq!(clock, 1, "wide clock emoji must be present");
        if let Some(color_emoji) = super::BUNDLED_COLOR_EMOJI {
            let explicit_emoji = fonts.face("✢\u{fe0f}", false, false, false).fallbacks.unwrap().0.to_vec();
            assert_eq!(
                explicit_emoji.first().map(String::as_str),
                Some(color_emoji),
                "explicit emoji presentation selector must prefer color emoji",
            );
        }
    }
}
