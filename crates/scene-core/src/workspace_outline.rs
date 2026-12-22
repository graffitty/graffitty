//! The Main View outline and the selected pane's glow, in sheet units.
//!
//! Godot is the reference:
//! - Main View: `WorkspaceView.gd` `boundary` StyleBoxFlat, a 4-unit border in
//!   [`TINT`] on the sheet, faded by `overview_fade`.
//! - Selection glow: `GraphWorkspaceTools.gd` `selection_glow` StyleBoxFlat
//!   shadow, [`GLOW_WIDTH`] wide at [`GLOW_ALPHA`] and scaled with the pane.
//!
//! Each renderer draws these its own way: Godot through StyleBoxFlat, GPUI wgpu
//! through its outer-glow quad, GPUI native through stroked bands.

/// The outline and glow colour, sRGB `0xRRGGBB`.
pub const TINT: u32 = 0x8ecaff;

/// The Main View outline's stroke width, inside its bounds.
pub const MAIN_VIEW_WIDTH: f32 = 4.0;

/// How far the selection glow reaches outside the pane.
pub const GLOW_WIDTH: f32 = 9.0;

/// The selection glow's opacity at the pane edge.
pub const GLOW_ALPHA: f32 = 0.85;

/// Draw focus only as a fallback for an empty graph selection. Count reroutes
/// too, before filtering the selected keys down to drawable panes.
pub fn outline_focus<T>(focus: Option<T>, selected_count: usize) -> Option<T> {
    focus.filter(|_| selected_count == 0)
}

/// [`TINT`] as `[r, g, b]` bytes.
pub const fn tint_bytes() -> [u8; 3] {
    let [_, r, g, b] = TINT.to_be_bytes();
    [r, g, b]
}

/// The glow's opacity `distance` outside the pane edge, for a glow `width`
/// wide in the same units. It falls linearly from [`GLOW_ALPHA`] at the edge
/// to 0 at `width`, like a StyleBoxFlat shadow ring. A zero-width glow is clear.
pub fn glow_alpha(distance: f32, width: f32) -> f32 {
    let ramp = 1.0 - distance / width;
    // `>` also rejects the NaN of a zero-width glow at the edge.
    if ramp > 0.0 {
        GLOW_ALPHA * ramp.min(1.0)
    } else {
        0.0
    }
}

/// The glow width a StyleBoxFlat draws for a pane at `pane_scale`. Its shadow
/// size is a whole number of at least one: `maxi(1, roundi(9 * scale))`.
/// Pane hit tests use it to match the painted ring.
pub fn whole_glow_width(pane_scale: f32) -> f32 {
    (GLOW_WIDTH * pane_scale).round().max(1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explicit_selection_replaces_focus_even_when_it_only_contains_reroutes() {
        assert_eq!(outline_focus(None::<&str>, 0), None);
        assert_eq!(outline_focus(Some("A"), 0), Some("A"));
        for selected in [&["B"][..], &["A", "B"], &["reroute"]] {
            assert_eq!(outline_focus(Some("A"), selected.len()), None);
        }
    }

    #[test]
    fn spec_matches_the_godot_style_boxes() {
        // WorkspaceView.gd: Color("8ecaff"), set_border_width_all(4).
        assert_eq!(tint_bytes(), [0x8e, 0xca, 0xff]);
        assert_eq!(MAIN_VIEW_WIDTH, 4.0);
        // GraphWorkspaceTools.gd: shadow_size 9, Color("8ecaff", 0.85).
        assert_eq!(GLOW_WIDTH, 9.0);
        assert_eq!(GLOW_ALPHA, 0.85);
    }

    #[test]
    fn glow_falls_linearly_to_zero_at_its_width() {
        assert_eq!(glow_alpha(0.0, GLOW_WIDTH), GLOW_ALPHA);
        assert_eq!(glow_alpha(GLOW_WIDTH, GLOW_WIDTH), 0.0);
        assert!((glow_alpha(4.5, GLOW_WIDTH) - GLOW_ALPHA / 2.0).abs() < 1e-6);
        // Units cancel: texels and sheet units give the same ramp.
        assert!(
            (glow_alpha(4.5 * 3.0, GLOW_WIDTH * 3.0) - glow_alpha(4.5, GLOW_WIDTH)).abs() < 1e-6
        );
        // Band centres used by stroked glows stay inside the ramp.
        let bands: Vec<f32> = (0..9)
            .map(|band| glow_alpha(band as f32 + 0.5, GLOW_WIDTH))
            .collect();
        assert!(bands.windows(2).all(|pair| pair[0] > pair[1]));
        assert!(bands[8] > 0.0);
    }

    #[test]
    fn glow_is_clear_outside_its_width_and_full_inside_the_pane() {
        assert_eq!(glow_alpha(GLOW_WIDTH + 1.0, GLOW_WIDTH), 0.0);
        assert_eq!(glow_alpha(-1.0, GLOW_WIDTH), GLOW_ALPHA);
        assert_eq!(glow_alpha(0.0, 0.0), 0.0);
        assert_eq!(glow_alpha(1.0, 0.0), 0.0);
    }

    #[test]
    fn whole_glow_width_rounds_like_godot() {
        // roundi rounds half away from zero, as f32::round does.
        assert_eq!(whole_glow_width(1.0), 9.0);
        assert_eq!(whole_glow_width(0.5), 5.0);
        assert_eq!(whole_glow_width(0.41958), 4.0);
        assert_eq!(whole_glow_width(2.0), 18.0);
        // StyleBoxFlat never drops the ring below one unit.
        assert_eq!(whole_glow_width(0.01), 1.0);
        assert_eq!(whole_glow_width(0.0), 1.0);
    }

    #[test]
    fn zoomed_pane_glow_width_and_overview_fade_scale_together() {
        // Matches typing_pane_zoom_test.gd: 1.1x typing zoom -> shadow_size 10,
        // and overview_fade = 0.5 scales GLOW_ALPHA (0.85) to 0.425 at the edge.
        assert_eq!(whole_glow_width(1.1), 10.0);
        let faded = 0.5 * glow_alpha(0.0, GLOW_WIDTH * 1.1);
        assert!((faded - 0.425).abs() < 1e-6, "got {faded}");
    }
}
