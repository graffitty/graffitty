//! Shared tab strip geometry and motion for Godot (`TabStrip`, `TabStripNavigation`,
//! `ChromiumTabStrip`) and GPUI (`tab_bar`, `tab_drag`, `window_drop`,
//! `browser`, `browser_tabs`).
//!
//! Pure math over caller-supplied strip width, tab counts, min/max widths,
//! measured ordinal width, and pointer coordinates. Window chrome margins,
//! font shaping, and widgets remain in each frontend adapter.

use std::time::Duration;

/// Time to open, collapse, resize or slide a tab to its new slot.
pub const BOUNDS_DURATION: Duration = Duration::from_millis(200);

/// Quadratic ease-out from the last displayed bounds to the new target.
/// Callers restart elapsed time only when the target changes.
pub fn bounds_weight(elapsed_seconds: f64) -> f64 {
    let progress = (elapsed_seconds / BOUNDS_DURATION.as_secs_f64()).clamp(0.0, 1.0);
    1.0 - (1.0 - progress) * (1.0 - progress)
}

/// Horizontal gap between adjacent tab slots (points / logical px).
pub const TAB_GAP: f32 = 3.0;
/// Room a touch tab reserves beside its caption for its close button (`TabStrip.TOUCH_CLOSE_ROOM`).
pub const TOUCH_CLOSE_ROOM: f32 = 36.0;
/// Padding around a compact tab's widest ordinal before falling back to scroll.
pub const COMPACT_ORDINAL_PADDING: f32 = 8.0;
/// Width of each overflow scroll button (`‹`, `›`) in `TabStripNavigation`.
pub const NAVIGATION_BUTTON_WIDTH: f32 = 28.0;
/// Distance from either strip end that triggers drag autoscroll (`TabStrip._process_body`).
pub const AUTOSCROLL_EDGE: f32 = 32.0;
/// Drag autoscroll speed in points per second.
pub const AUTOSCROLL_SPEED: f32 = 500.0;
/// Viewport-edge inset for the external drop insertion line (`TabStrip._draw_body`).
pub const INDICATOR_EDGE_INSET: f32 = 2.0;
/// Extra pointer margin to the right of the tab strip during close mode (`TabStrip._input`).
pub const CLOSE_MARGIN_RIGHT: f32 = 60.0;
/// Extra pointer margin below the tab strip during close mode (`TabStrip._input`).
pub const CLOSE_MARGIN_BOTTOM: f32 = 40.0;
/// How long the pointer may stay outside the close-mode area before widths release (`TabStrip._schedule_close_exit`).
pub const CLOSE_EXIT_DURATION: Duration = Duration::from_millis(300);
/// How long touch close mode holds tab widths after the last close (`TabStrip._request_close`).
pub const TOUCH_CLOSE_EXIT_DURATION: Duration = Duration::from_secs(2);
/// Width below which Chromium page tabs hide titles and show close only on the
/// selected tab (`ChromiumTabStrip._fit_button`, `_update_close_visibility`).
pub const CHROMIUM_NARROW_WIDTH: f32 = 100.0;

/// Settled horizontal slot of one tab in strip content coordinates.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TabSlot {
    pub x: f32,
    pub width: f32,
}

/// Pure layout inputs supplied by either frontend after accounting for its own
/// window chrome, platform padding, and font measurements.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LayoutInput {
    /// Horizontal space available for the strip (and overflow arrows if needed).
    pub available_width: f32,
    /// Number of real tabs (+ empty subtab placeholders) that determine tab width.
    /// Excludes an external incoming placeholder so opening a drop slot does not
    /// shrink existing tabs.
    pub tab_count: usize,
    /// Active external drop placeholder index (clamped to `0..=tab_count`), if any.
    pub external_drop_hint: Option<usize>,
    /// Base minimum tab width (e.g. `32.0` workspace tabs, `64.0` Chromium, `104.0` default).
    pub min_tab_width: f32,
    /// Maximum tab width (e.g. `240.0` workspace/Chromium, `200.0` default).
    pub max_tab_width: f32,
    /// Measured width of the widest compact ordinal label when compact tabs are enabled.
    pub compact_ordinal_width: Option<f32>,
    /// Touch interaction mode (reserves [`TOUCH_CLOSE_ROOM`] beside compact ordinals).
    pub touch: bool,
    /// Combined width of overflow navigation buttons (`‹`, `›`), e.g. `56.0` or `0.0`.
    pub navigation_width: f32,
    /// Optional closing-mode width ceiling (`TabStrip._closing_available`).
    pub closing_available: Option<f32>,
}

/// Computed tab strip layout in strip content coordinates.
#[derive(Clone, Debug, PartialEq)]
pub struct TabStripLayout {
    /// Effective minimum tab width after compact-ordinal and touch floors.
    pub min_tab_width: f32,
    /// Whether slots exceed `available_width` and require overflow scroll buttons.
    pub overflow: bool,
    /// Viewport width available for the scrollable strip after subtracting
    /// `navigation_width` when `overflow` is true.
    pub strip_available: f32,
    /// Preferred strip viewport width clamped to `strip_available`, max tab widths,
    /// and any closing-mode constraint (`TabStripNavigation.layout`).
    pub strip_width: f32,
    /// Settled width of each tab slot.
    pub tab_width: f32,
    /// Slot stride (`tab_width + TAB_GAP`).
    pub stride: f32,
    /// Total slot count (`tab_count + usize::from(external_drop_hint.is_some())`).
    pub slot_count: usize,
    /// Total content width of all slots (`slot_count as f32 * stride`).
    pub content_width: f32,
    /// Settled `(x, width)` for each tab `0..tab_count` (shifted past `external_drop_hint`).
    pub tabs: Vec<TabSlot>,
    /// Settled `(x, width)` of the external drop placeholder, if active.
    pub incoming_slot: Option<TabSlot>,
}

/// Placement of a dragged or arriving tab along settled slots (`TabStrip._placement`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DropPlacement {
    /// Insertion slot index in `0..=count`.
    pub index: usize,
    /// Index into the `count` resting tabs whose middle half is under the
    /// pointer (spring-hover / merge target), if any.
    pub hover_index: Option<usize>,
}

/// External drop hint for a pointer arriving from a pane drag or another window
/// (`TabStrip.incoming_placement`, `TabStrip._draw_body`, GPUI `window_drop`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ExternalDropHint {
    /// Insertion slot index in `0..=count`.
    pub index: usize,
    /// Resting tab index under the middle half when the pointer is vertically
    /// inside the strip (`0.0 <= local_y <= strip_height`), else `None`.
    pub hover_index: Option<usize>,
    /// Content x of the incoming placeholder tab (`index as f32 * stride`).
    pub placeholder_x: f32,
    /// Viewport-clamped x of the insertion line indicator.
    pub indicator_x: f32,
}

/// Effective minimum tab width honoring compact ordinal width and touch close room.
pub fn effective_min_width(
    min_tab_width: f32,
    compact_ordinal_width: Option<f32>,
    touch: bool,
) -> f32 {
    let mut min = min_tab_width.max(1.0);
    if let Some(ordinal) = compact_ordinal_width {
        let ordinal = ordinal.max(0.0);
        min = min.max(ordinal + COMPACT_ORDINAL_PADDING);
        if touch {
            min = min.max(ordinal + TOUCH_CLOSE_ROOM);
        }
    }
    min
}

/// Whether `slot_count` slots at `min_tab_width` overflow `available_width`.
pub fn overflows(slot_count: usize, min_tab_width: f32, available_width: f32) -> bool {
    slot_count as f32 * (min_tab_width + TAB_GAP) > available_width.max(0.0)
}

/// Target tab width for `tab_count` tabs inside `available_width`, honoring
/// optional closing-mode width ceiling.
pub fn tab_width(
    available_width: f32,
    tab_count: usize,
    min_tab_width: f32,
    max_tab_width: f32,
    closing_available: Option<f32>,
) -> f32 {
    let available = available_width.max(0.0);
    let constrained = closing_available.map_or(available, |limit| available.min(limit.max(0.0)));
    let max_width = max_tab_width.max(min_tab_width);
    (constrained / tab_count.max(1) as f32 - TAB_GAP).clamp(min_tab_width, max_width)
}

/// Compute tab widths, overflow, viewport width, and settled tab / placeholder slots.
pub fn layout(input: LayoutInput) -> TabStripLayout {
    let available = input.available_width.max(0.0);
    let min_tab_width = effective_min_width(
        input.min_tab_width,
        input.compact_ordinal_width,
        input.touch,
    );
    let max_tab_width = input.max_tab_width.max(min_tab_width);
    let hint = input.external_drop_hint.map(|idx| idx.min(input.tab_count));
    let slot_count = input.tab_count + usize::from(hint.is_some());
    let overflow = overflows(slot_count, min_tab_width, available);
    let strip_available = if overflow {
        (available - input.navigation_width.max(0.0)).max(0.0)
    } else {
        available
    };
    let unconstrained_strip = strip_available.min(slot_count as f32 * (max_tab_width + TAB_GAP));
    let strip_width = input
        .closing_available
        .map_or(unconstrained_strip, |limit| unconstrained_strip.min(limit.max(0.0)));
    let width = tab_width(
        strip_available,
        input.tab_count,
        min_tab_width,
        max_tab_width,
        input.closing_available,
    );
    let stride = width + TAB_GAP;
    let tabs = (0..input.tab_count)
        .map(|i| {
            let slot = i + usize::from(hint.is_some_and(|h| i >= h));
            TabSlot {
                x: slot as f32 * stride,
                width,
            }
        })
        .collect();
    let incoming_slot = hint.map(|h| TabSlot {
        x: h as f32 * stride,
        width,
    });
    TabStripLayout {
        min_tab_width,
        overflow,
        strip_available,
        strip_width,
        tab_width: width,
        stride,
        slot_count,
        content_width: slot_count as f32 * stride,
        tabs,
        incoming_slot,
    }
}

/// Where a pointer at content `x` places a dragged or arriving tab among
/// `count` resting tabs of width `tab_width`, with the open slot at `gap`.
///
/// Outer quarters (`< 0.25`, `> 0.75`) place before or after the tab; the
/// middle half (`0.25..=0.75`) targets that tab (`hover_index = Some(i)`) while
/// holding the slot stable so a stationary pointer never flickers (`TabStrip._placement`).
pub fn drop_slot(x: f32, count: usize, tab_width: f32, gap: Option<usize>) -> DropPlacement {
    let width = tab_width.max(1.0);
    let stride = width + TAB_GAP;
    let visual = (x / stride).floor();
    if visual < 0.0 || !visual.is_finite() {
        return DropPlacement {
            index: 0,
            hover_index: None,
        };
    }
    let visual = visual as usize;
    if gap == Some(visual) {
        return DropPlacement {
            index: visual.min(count),
            hover_index: None,
        };
    }
    let i = match gap {
        Some(g) if visual > g => visual - 1,
        _ => visual,
    };
    if i >= count {
        return DropPlacement {
            index: count,
            hover_index: None,
        };
    }
    let within = (x - visual as f32 * stride) / width;
    if within < 0.25 {
        DropPlacement {
            index: i,
            hover_index: None,
        }
    } else if within > 0.75 {
        DropPlacement {
            index: i + 1,
            hover_index: None,
        }
    } else {
        let index = if gap.is_none_or(|g| i < g) { i + 1 } else { i };
        DropPlacement {
            index,
            hover_index: Some(i),
        }
    }
}

/// Viewport-clamped x coordinate of the external drop insertion line (`TabStrip._draw_body`).
pub fn indicator_x(index: usize, tab_width: f32, scroll_x: f32, strip_width: f32) -> f32 {
    let stride = tab_width.max(1.0) + TAB_GAP;
    let max_x = (strip_width - INDICATOR_EDGE_INSET).max(INDICATOR_EDGE_INSET);
    (index as f32 * stride - scroll_x).clamp(INDICATOR_EDGE_INSET, max_x)
}

/// Compute external drop placement, hover target, placeholder x, and
/// viewport-clamped insertion indicator x (`TabStrip.incoming_placement`).
#[allow(clippy::too_many_arguments)]
pub fn external_drop_hint(
    local_x: f32,
    local_y: f32,
    scroll_x: f32,
    strip_width: f32,
    strip_height: f32,
    count: usize,
    tab_width: f32,
    current_hint: Option<usize>,
) -> ExternalDropHint {
    let width = tab_width.max(1.0);
    let stride = width + TAB_GAP;
    let mut placement = drop_slot(local_x + scroll_x, count, width, current_hint);
    if local_y < 0.0 || local_y > strip_height {
        placement.hover_index = None;
    }
    ExternalDropHint {
        index: placement.index,
        hover_index: placement.hover_index,
        placeholder_x: placement.index as f32 * stride,
        indicator_x: indicator_x(placement.index, width, scroll_x, strip_width),
    }
}

/// Midpoint-crossing drop index for reorder-only strips (`ChromiumTabStrip._placement`).
pub fn midpoint_drop_slot(
    pointer_x: f32,
    grab_offset: f32,
    count: usize,
    tab_width: f32,
    gap: usize,
) -> usize {
    let width = tab_width.max(1.0);
    let stride = width + TAB_GAP;
    let left = pointer_x - grab_offset;
    let mut index = gap.min(count);
    while index < count && left + width > (index + 1) as f32 * stride + width * 0.5 {
        index += 1;
    }
    while index > 0 && left < (index - 1) as f32 * stride + width * 0.5 {
        index -= 1;
    }
    index
}

/// Edge autoscroll direction (`-1.0`, `0.0`, or `1.0`) for a dragged tab at
/// viewport-local `x` inside a `strip_width`-wide strip.
pub fn autoscroll_direction(x: f32, strip_width: f32) -> f32 {
    if x < AUTOSCROLL_EDGE {
        -1.0
    } else if x > strip_width - AUTOSCROLL_EDGE {
        1.0
    } else {
        0.0
    }
}

/// Whether a window-space pointer `point` lies inside the close-mode keep-alive
/// region for a strip at `origin` with `size`, extended right by
/// [`CLOSE_MARGIN_RIGHT`] and down by [`CLOSE_MARGIN_BOTTOM`] scaled by `scale`
/// (`TabStrip._input`).
pub fn in_close_area(point: [f32; 2], origin: [f32; 2], size: [f32; 2], scale: f32) -> bool {
    let scale = scale.max(0.0);
    let width = size[0].max(0.0) + CLOSE_MARGIN_RIGHT * scale;
    let height = size[1].max(0.0) + CLOSE_MARGIN_BOTTOM * scale;
    point[0] >= origin[0]
        && point[0] < origin[0] + width
        && point[1] >= origin[1]
        && point[1] < origin[1] + height
}

/// Viewport width that keeps growing and collapsing tabs visible up to
/// `strip_available` (`TabStripNavigation.layout`).
pub fn animated_viewport_width(
    strip_width: f32,
    strip_available: f32,
    animated_width: f32,
) -> f32 {
    strip_width.max(strip_available.max(0.0).min(animated_width.max(0.0)))
}

/// Close-button visibility and hit-target mounting for one tab.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CloseActionVisibility {
    /// Shown right now for the given hover/selection state (imperative UIs like Godot).
    pub visible: bool,
    /// Shown even without pointer hover (declarative UIs like GPUI initial opacity).
    pub always_visible: bool,
    /// Mounted as a hit target (`always_visible` or hover-revealable on desktop).
    pub mounted: bool,
}

/// Close-action visibility for a Chromium page tab (`ChromiumTabStrip._update_close_visibility`,
/// GPUI `browser.rs`).
///
/// Below `min_tab_width` (64 pt) close is hidden and unmounted so growing/collapsing
/// slots cannot be clicked accidentally. Between `min_tab_width` and
/// [`CHROMIUM_NARROW_WIDTH`] (100 pt), only the selected tab exposes close so narrow
/// inactive tabs remain easy to select. At or above 100 pt, unselected tabs reveal
/// close on hover on desktop and never mount an invisible hit target on touch.
pub fn chromium_close_visibility(
    width: f32,
    min_tab_width: f32,
    selected: bool,
    hovered: bool,
    touch: bool,
) -> CloseActionVisibility {
    if !width.is_finite() || width < min_tab_width.max(1.0) {
        return CloseActionVisibility {
            visible: false,
            always_visible: false,
            mounted: false,
        };
    }
    let narrow = width < CHROMIUM_NARROW_WIDTH;
    let always_visible = selected;
    let hover_enabled = !narrow && !touch;
    let mounted = always_visible || hover_enabled;
    let visible = always_visible || (hovered && hover_enabled);
    CloseActionVisibility {
        visible,
        always_visible,
        mounted,
    }
}

/// Remaining inter-tab gap after a slot with collapse progress in `0.0..=1.0`.
pub fn slot_gap(collapsed: f32) -> f32 {
    TAB_GAP * (1.0 - collapsed.clamp(0.0, 1.0))
}

/// Animated horizontal geometry for one live or collapsing tab slot.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AnimatedSlot {
    /// Current content x coordinate.
    pub left: f32,
    /// Current visible width.
    pub width: f32,
    /// Collapse progress in `0.0..=1.0` (`0.0` for live tabs).
    pub collapsed: f32,
    /// Actively dragged slots keep their width in `row_width` so `+` stays
    /// steady, but do not expand the trailing edge (`animated_width`).
    pub dragged: bool,
}

/// Animated horizontal extent, viewport, `+`-action anchor, and scroll bound
/// derived from live/collapsing slots and settled strip layout.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AnimatedStripMetrics {
    /// Furthest trailing edge of non-dragged live and collapsing tabs.
    pub animated_width: f32,
    /// Total animated row width (live + collapsing widths and shrinking gaps),
    /// independent of in-flight drag or slide offsets.
    pub row_width: f32,
    /// Viewport width keeping growing/collapsing tabs visible up to `strip_available`.
    pub viewport_width: f32,
    /// Trailing edge for the `+` new-tab action (`row_width` clamped to `strip_available`).
    pub plus_edge: f32,
    /// Maximum horizontal scroll offset keeping settled and collapsing tabs reachable.
    pub scroll_limit: f32,
}

/// Scrollable tab content ends at the last button, before its trailing gap.
pub fn settled_content_width(count: usize, tab_width: f32) -> f32 {
    (count as f32 * (tab_width + TAB_GAP) - TAB_GAP).max(0.0)
}

/// Trailing edge for the `+` new-tab action, clamped to `strip_available`.
fn plus_edge(row_width: f32, strip_available: f32) -> f32 {
    row_width.max(0.0).min(strip_available.max(0.0))
}

/// Maximum horizontal scroll offset that keeps both settled tabs and any
/// mid-animation collapsing slots reachable inside `viewport_width`.
pub fn animated_scroll_limit(settled_content: f32, row_width: f32, viewport_width: f32) -> f32 {
    let animated_content = (row_width - TAB_GAP).max(0.0);
    (settled_content.max(0.0).max(animated_content) - viewport_width.max(0.0)).max(0.0)
}

/// Compute all animated strip row, viewport, `+`-edge, and scroll metrics in one pass.
pub fn animated_strip_metrics(
    slots: impl IntoIterator<Item = AnimatedSlot>,
    strip_width: f32,
    strip_available: f32,
    settled_content: f32,
) -> AnimatedStripMetrics {
    let mut animated_width = 0.0_f32;
    let mut row_width = 0.0_f32;
    for slot in slots {
        let extent = slot.width.max(0.0) + slot_gap(slot.collapsed);
        row_width += extent;
        if !slot.dragged {
            animated_width = animated_width.max(slot.left + extent);
        }
    }
    let viewport_width = animated_viewport_width(strip_width, strip_available, animated_width);
    let plus_edge = plus_edge(row_width, strip_available);
    let scroll_limit = animated_scroll_limit(settled_content, row_width, viewport_width);
    AnimatedStripMetrics {
        animated_width,
        row_width,
        viewport_width,
        plus_edge,
        scroll_limit,
    }
}

/// Horizontal scroll offset after revealing a selected tab at `[tab_x, tab_x + tab_width]`
/// within `viewport_width`, clamped to `0..=scroll_limit`.
pub fn reveal_scroll_offset(
    current_scroll: f32,
    tab_x: f32,
    tab_width: f32,
    viewport_width: f32,
    scroll_limit: f32,
) -> f32 {
    current_scroll
        .max(tab_x + tab_width.max(0.0) - viewport_width.max(0.0))
        .min(tab_x)
        .clamp(0.0, scroll_limit.max(0.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bounds_motion_clamps_early_and_late_frames() {
        assert_eq!(bounds_weight(-0.1), 0.0);
        assert_eq!(bounds_weight(0.0), 0.0);
        assert_eq!(bounds_weight(0.1), 0.75);
        assert_eq!(bounds_weight(0.2), 1.0);
        assert_eq!(bounds_weight(1.0), 1.0);
    }

    #[test]
    fn interrupted_slide_restarts_from_the_displayed_position() {
        let slide = |from: f64, to: f64, elapsed| from + (to - from) * bounds_weight(elapsed);
        let displayed = slide(0.0, 100.0, 0.1);
        assert_eq!(slide(displayed, 0.0, 0.0), 75.0);
        assert_eq!(slide(displayed, 0.0, 0.1), 18.75);
        assert_eq!(slide(displayed, 0.0, 0.2), 0.0);
    }

    fn workspace_input(available_width: f32, tab_count: usize) -> LayoutInput {
        LayoutInput {
            available_width,
            tab_count,
            external_drop_hint: None,
            min_tab_width: 32.0,
            max_tab_width: 240.0,
            compact_ordinal_width: Some(10.0),
            touch: false,
            navigation_width: 2.0 * NAVIGATION_BUTTON_WIDTH,
            closing_available: None,
        }
    }

    #[test]
    fn desktop_overflow_reveals_tab_forty_then_releases_the_navigation_space() {
        let available = 650. - 88.;
        let crowded = layout(workspace_input(available, 40));
        assert!(crowded.overflow);
        assert_eq!(crowded.strip_width, available - 2. * NAVIGATION_BUTTON_WIDTH);
        let last = &crowded.tabs[39];
        let limit = settled_content_width(40, crowded.tab_width) - crowded.strip_width;
        let right = reveal_scroll_offset(0., last.x, last.width, crowded.strip_width, limit);
        assert!(right > 0.);
        assert_eq!(right + crowded.strip_width, last.x + last.width);
        let first = &crowded.tabs[0];
        assert_eq!(reveal_scroll_offset(right, first.x, first.width, crowded.strip_width, limit), 0.);

        let pair = layout(workspace_input(available, 2));
        assert!(!pair.overflow);
        assert_eq!(pair.strip_available, available);
        let end = pair.tabs[1].x + pair.tabs[1].width;
        assert_eq!(pair.strip_width, end + TAB_GAP);
        assert_eq!(plus_edge(pair.content_width, pair.strip_available), pair.strip_width);
    }

    #[test]
    fn touch_reveal_fits_the_ordinal_and_close_for_forty_tabs() {
        for width in [800., 400., 240.] {
            let strip = layout(LayoutInput {
                touch: true,
                compact_ordinal_width: Some(18.),
                ..workspace_input(width, 40)
            });
            assert!(strip.overflow);
            let limit = strip.content_width - strip.strip_width;
            let mut scroll = 0.;
            for selected in [1, 9, 40, 1] {
                let slot = &strip.tabs[selected - 1];
                scroll = reveal_scroll_offset(scroll, slot.x, slot.width, strip.strip_width, limit);
                assert!(slot.width >= 18. + TOUCH_CLOSE_ROOM);
                assert!(slot.x >= scroll && slot.x + slot.width <= scroll + strip.strip_width);
            }
        }
    }

    /// Golden fixture matching Godot `TabStrip._fit` + `TabStripNavigation.layout`
    /// for desktop, narrow, overflowing, closing-mode, touch, and external-hint strips.
    #[test]
    fn golden_godot_tab_widths_and_positions() {
        // 1. Desktop wide: 3 tabs capped at 240 pt -> stride 243, strip_width 729.
        let wide = layout(workspace_input(1000.0, 3));
        assert!(!wide.overflow);
        assert_eq!(wide.tab_width, 240.0);
        assert_eq!(wide.strip_width, 729.0);
        assert_eq!(
            wide.tabs,
            vec![
                TabSlot { x: 0.0, width: 240.0 },
                TabSlot { x: 243.0, width: 240.0 },
                TabSlot { x: 486.0, width: 240.0 },
            ]
        );

        // 2. Desktop medium: 5 tabs share 800 pt -> 800 / 5 - 3 = 157 pt, stride 160.
        let medium = layout(workspace_input(800.0, 5));
        assert!(!medium.overflow);
        assert_eq!(medium.tab_width, 157.0);
        assert_eq!(medium.strip_width, 800.0);
        let xs: Vec<f32> = medium.tabs.iter().map(|t| t.x).collect();
        assert_eq!(xs, vec![0.0, 160.0, 320.0, 480.0, 640.0]);

        // 3. Overflow: 15 tabs in 400 pt -> min = max(32, 10+8) = 32, 15*35 = 525 > 400.
        let over = layout(workspace_input(400.0, 15));
        assert!(over.overflow);
        assert_eq!(over.strip_available, 344.0);
        assert_eq!(over.tab_width, 32.0);
        assert_eq!(over.content_width, 15.0 * 35.0);
        assert_eq!(over.tabs[0], TabSlot { x: 0.0, width: 32.0 });
        assert_eq!(over.tabs[14], TabSlot { x: 14.0 * 35.0, width: 32.0 });

        // 4. Touch compact floor: ordinal 14 pt -> min = max(32, 14 + 36) = 50 pt.
        let touch = layout(LayoutInput {
            compact_ordinal_width: Some(14.0),
            touch: true,
            ..workspace_input(360.0, 8)
        });
        assert_eq!(touch.min_tab_width, 50.0);
        assert!(touch.overflow);
        assert_eq!(touch.tab_width, 50.0);
        assert_eq!(touch.strip_available, 304.0);

        // 5. Closing mode keeps tab width at 100 pt (3 slots * 103 = 309) in 1000 pt bar.
        let closing = layout(LayoutInput {
            closing_available: Some(309.0),
            ..workspace_input(1000.0, 3)
        });
        assert!(!closing.overflow);
        assert_eq!(closing.tab_width, 100.0);
        assert_eq!(closing.strip_width, 309.0);
        assert_eq!(closing.tabs[2], TabSlot { x: 206.0, width: 100.0 });
    }

    /// Golden fixture matching Godot `tab_placement_test.gd` (`TabStrip._placement`).
    #[test]
    fn golden_godot_drop_slot_and_external_hint() {
        // 3 tabs of width 100 (stride 103), no open placeholder.
        let cases_no_gap: &[(f32, usize, Option<usize>)] = &[
            (-20.0, 0, None),
            (0.0, 0, None),
            (24.9, 0, None),   // first tab leading quarter -> before 0
            (25.0, 1, Some(0)), // first tab middle half -> hover 0, index 1
            (50.0, 1, Some(0)),
            (75.0, 1, Some(0)),
            (75.1, 1, None),   // first tab trailing quarter -> after 0
            (102.0, 1, None),  // gap after tab 0 (within > 0.75)
            (110.0, 1, None),  // second tab leading quarter -> before 1
            (153.0, 2, Some(1)),
            (285.0, 3, None),  // third tab trailing quarter -> end
            (500.0, 3, None),  // past end
        ];
        for &(x, index, hover_index) in cases_no_gap {
            assert_eq!(
                drop_slot(x, 3, 100.0, None),
                DropPlacement { index, hover_index },
                "no gap at x={x}"
            );
        }

        // Open placeholder at slot 1: tab 0 at [0..100], placeholder at [103..203],
        // tab 1 at [206..306], tab 2 at [309..409].
        let cases_gap_1: &[(f32, usize, Option<usize>)] = &[
            (150.0, 1, None),   // inside placeholder -> holds 1
            (215.0, 1, None),   // tab 1 leading quarter -> before 1
            (256.0, 1, Some(1)), // tab 1 middle half (i=1 >= gap=1) -> holds 1, hover 1
            (300.0, 2, None),   // tab 1 trailing quarter -> after 1 (index 2)
            (400.0, 3, None),   // tab 2 trailing quarter -> index 3
        ];
        for &(x, index, hover_index) in cases_gap_1 {
            assert_eq!(
                drop_slot(x, 3, 100.0, Some(1)),
                DropPlacement { index, hover_index },
                "gap=1 at x={x}"
            );
        }
    }

    /// Mirrors `tab_placement_test.gd::test_a_resting_pointer_never_flips_its_slot`
    /// and `test_moving_right_never_moves_the_slot_left`.
    #[test]
    fn stationary_pointer_is_stable_and_sweep_is_monotonic() {
        for &width in &[40.0, 104.0, 157.0, 220.0] {
            for count in 1..=8 {
                let stride = width + TAB_GAP;
                let max_x = (count + 2) as f32 * stride;
                let mut prev = 0;
                let mut x = -20.0;
                while x <= max_x {
                    let first = drop_slot(x, count, width, None);
                    assert!(
                        first.index >= prev,
                        "non-monotonic for width={width} count={count} at x={x}: {prev} -> {}",
                        first.index
                    );
                    prev = first.index;
                    let settled = drop_slot(x, count, width, Some(first.index));
                    assert_eq!(
                        settled.index, first.index,
                        "slot flipped for width={width} count={count} at x={x}: {} -> {}",
                        first.index, settled.index
                    );
                    x += 2.0;
                }
            }
        }
    }

    /// Mirrors `tab_placement_test.gd::test_an_incoming_slot_keeps_the_held_tab_under_the_pointer`.
    #[test]
    fn incoming_slot_preserves_tab_width_and_held_hover_target() {
        let base = LayoutInput {
            available_width: 420.0 - 36.0, // TabStrip with inline plus (reserved = 36)
            tab_count: 3,
            external_drop_hint: None,
            min_tab_width: 104.0,
            max_tab_width: 200.0,
            compact_ordinal_width: None,
            touch: false,
            navigation_width: 0.0,
            closing_available: None,
        };
        let before = layout(base);
        assert_eq!(before.tab_width, 125.0);
        let middle = (before.tab_width + TAB_GAP) + before.tab_width * 0.5;
        let first = external_drop_hint(middle, 17.0, 0.0, 420.0, 34.0, 3, before.tab_width, None);
        assert_eq!(first.index, 2);
        assert_eq!(first.hover_index, Some(1));
        assert_eq!(first.placeholder_x, 2.0 * 128.0);
        assert_eq!(first.indicator_x, 256.0);

        let after = layout(LayoutInput {
            external_drop_hint: Some(first.index),
            ..base
        });
        assert_eq!(after.tab_width, before.tab_width);
        assert_eq!(after.slot_count, 4);
        assert_eq!(after.incoming_slot, Some(TabSlot { x: 256.0, width: 125.0 }));
        assert_eq!(after.tabs[0].x, 0.0);
        assert_eq!(after.tabs[1].x, 128.0);
        assert_eq!(after.tabs[2].x, 384.0);

        // Pointer held on the middle of tab 1 keeps targeting tab 1 and slot 2.
        let held = external_drop_hint(
            middle,
            17.0,
            0.0,
            420.0,
            34.0,
            3,
            after.tab_width,
            Some(first.index),
        );
        assert_eq!(held.index, first.index);
        assert_eq!(held.hover_index, Some(1));

        // Vertically outside the strip clears hover while keeping insertion index.
        let outside = external_drop_hint(middle, -5.0, 0.0, 420.0, 34.0, 3, after.tab_width, None);
        assert_eq!(outside.index, 2);
        assert_eq!(outside.hover_index, None);

        // Indicator x clamps to [2, strip_width - 2] under scroll.
        assert_eq!(indicator_x(0, 125.0, 50.0, 420.0), 2.0);
        assert_eq!(indicator_x(5, 125.0, 0.0, 420.0), 418.0);
    }

    /// Mirrors `tab_placement_test.gd::test_chromium_swaps_at_half_overlap_from_any_grab_point`.
    #[test]
    fn midpoint_drop_swaps_at_half_overlap_from_any_grab_point() {
        for grab in [10.0, 100.0, 190.0] {
            assert_eq!(midpoint_drop_slot(grab + 102.0, grab, 2, 200.0, 0), 0);
            assert_eq!(midpoint_drop_slot(grab + 104.0, grab, 2, 200.0, 0), 1);
            assert_eq!(midpoint_drop_slot(grab + 104.0, grab, 2, 200.0, 1), 1);
            assert_eq!(midpoint_drop_slot(grab + 99.0, grab, 2, 200.0, 1), 0);
            assert_eq!(midpoint_drop_slot(grab + 500.0, grab, 2, 200.0, 0), 2);
        }
    }

    #[test]
    fn autoscroll_direction_matches_strip_edge_band() {
        assert_eq!(autoscroll_direction(10.0, 400.0), -1.0);
        assert_eq!(autoscroll_direction(32.0, 400.0), 0.0);
        assert_eq!(autoscroll_direction(200.0, 400.0), 0.0);
        assert_eq!(autoscroll_direction(368.0, 400.0), 0.0);
        assert_eq!(autoscroll_direction(390.0, 400.0), 1.0);
    }

    #[test]
    fn close_area_extends_right_and_down_by_scaled_margin() {
        let origin = [100.0, 50.0];
        let size = [300.0, 42.0];
        // Unscaled (1x): right edge 100 + 300 + 60 = 460, bottom edge 50 + 42 + 40 = 132.
        assert!(in_close_area([100.0, 50.0], origin, size, 1.0));
        assert!(in_close_area([459.9, 131.9], origin, size, 1.0));
        assert!(!in_close_area([99.9, 60.0], origin, size, 1.0));
        assert!(!in_close_area([150.0, 49.9], origin, size, 1.0));
        assert!(!in_close_area([460.0, 80.0], origin, size, 1.0));
        assert!(!in_close_area([200.0, 132.0], origin, size, 1.0));

        // Zoomed (0.5x and 2.0x): margins scale with the sheet.
        assert!(in_close_area([429.9, 111.9], origin, size, 0.5));
        assert!(!in_close_area([430.0, 80.0], origin, size, 0.5));
        assert!(!in_close_area([200.0, 112.0], origin, size, 0.5));
        assert!(in_close_area([519.9, 171.9], origin, size, 2.0));
        assert!(!in_close_area([520.0, 80.0], origin, size, 2.0));
        assert!(!in_close_area([200.0, 172.0], origin, size, 2.0));
    }

    #[test]
    fn animated_viewport_keeps_collapsing_tabs_visible_within_available_width() {
        assert_eq!(animated_viewport_width(206.0, 600.0, 309.0), 309.0);
        assert_eq!(animated_viewport_width(400.0, 544.0, 700.0), 544.0);
        assert_eq!(animated_viewport_width(309.0, 600.0, 200.0), 309.0);
        assert_eq!(animated_viewport_width(0.0, 600.0, 0.0), 0.0);
    }

    #[test]
    fn chromium_close_visibility_matches_desktop_narrow_and_touch_rules() {
        let hidden = CloseActionVisibility {
            visible: false,
            always_visible: false,
            mounted: false,
        };
        let always = CloseActionVisibility {
            visible: true,
            always_visible: true,
            mounted: true,
        };
        // Below minimum width (e.g. growing from 16 pt): hidden and unmounted even if selected.
        assert_eq!(chromium_close_visibility(40.0, 64.0, true, true, false), hidden);
        assert_eq!(chromium_close_visibility(63.9, 64.0, true, false, true), hidden);
        // Narrow [64, 100): selected always shows close; inactive hides even on hover.
        assert_eq!(chromium_close_visibility(64.0, 64.0, true, false, false), always);
        assert_eq!(chromium_close_visibility(80.0, 64.0, true, false, true), always);
        assert_eq!(chromium_close_visibility(80.0, 64.0, false, true, false), hidden);
        assert_eq!(chromium_close_visibility(99.9, 64.0, false, true, true), hidden);
        // Wide >= 100: selected always shows; desktop unselected mounts for hover only; touch never mounts unselected.
        assert_eq!(chromium_close_visibility(100.0, 64.0, true, false, false), always);
        assert_eq!(chromium_close_visibility(160.0, 64.0, true, false, true), always);
        assert_eq!(
            chromium_close_visibility(160.0, 64.0, false, false, false),
            CloseActionVisibility {
                visible: false,
                always_visible: false,
                mounted: true,
            }
        );
        assert_eq!(
            chromium_close_visibility(160.0, 64.0, false, true, false),
            CloseActionVisibility {
                visible: true,
                always_visible: false,
                mounted: true,
            }
        );
        assert_eq!(chromium_close_visibility(160.0, 64.0, false, false, true), hidden);
        assert_eq!(chromium_close_visibility(160.0, 64.0, false, true, true), hidden);
    }

    #[test]
    fn animated_strip_metrics_combine_row_viewport_plus_and_scroll_bounds() {
        assert_eq!(settled_content_width(0, 64.), 0.);
        assert_eq!(settled_content_width(10, 64.), 667.);
        // Two live tabs + one collapsing trailing tab (collapsed = 0.75) + one dragged tab.
        let slots = [
            AnimatedSlot { left: 0.0, width: 100.0, collapsed: 0.0, dragged: false },
            AnimatedSlot { left: 260.0, width: 100.0, collapsed: 0.0, dragged: true },
            AnimatedSlot { left: 103.0, width: 25.0, collapsed: 0.75, dragged: false },
        ];
        let metrics = animated_strip_metrics(slots, 206.0, 600.0, 203.0);
        // Dragged tab is excluded from animated_width, collapsing slot gap shrinks by (1 - 0.75).
        assert!((metrics.animated_width - (103.0 + 25.0 + 0.75)).abs() < 1e-4);
        // Row width still sums both live tabs + collapsing slot so `+` never jumps during drag.
        assert!((metrics.row_width - (103.0 + 103.0 + 25.75)).abs() < 1e-4);
        assert_eq!(metrics.viewport_width, 206.0);
        assert!((metrics.plus_edge - 231.75).abs() < 1e-4);
        assert!((metrics.scroll_limit - (231.75 - 3.0 - 206.0)).abs() < 1e-4);

        // Overflowing scrolled strip: plus_edge clamps to strip_available; scroll_limit stays smooth.
        let mut overflow_slots: Vec<AnimatedSlot> = (0..9)
            .map(|i| AnimatedSlot {
                left: i as f32 * 67.0,
                width: 64.0,
                collapsed: 0.0,
                dragged: false,
            })
            .collect();
        overflow_slots.push(AnimatedSlot {
            left: 9.0 * 67.0,
            width: 16.0,
            collapsed: 0.75,
            dragged: false,
        });
        let overflow = animated_strip_metrics(overflow_slots, 544.0, 544.0, 9.0 * 67.0 - 3.0);
        assert_eq!(overflow.viewport_width, 544.0);
        assert_eq!(overflow.plus_edge, 544.0);
        assert_eq!(overflow.scroll_limit, 72.75);
        // Selected surviving tab 9 stays in view without snapping scroll left.
        assert_eq!(reveal_scroll_offset(123.0, 8.0 * 67.0, 64.0, 544.0, 123.0), 123.0);
        // Selecting tab 1 scrolls back to the start.
        assert_eq!(reveal_scroll_offset(123.0, 0.0, 64.0, 544.0, 123.0), 0.0);
    }

    /// Mirrors `tab_close_mode_test.gd`: pin the pointer and touch close-exit
    /// timeout literals so symbol-only tests cannot hide a duration regression.
    #[test]
    fn close_exit_durations_match_pointer_and_touch_contract() {
        assert_eq!(CLOSE_EXIT_DURATION, Duration::from_millis(300));
        assert_eq!(TOUCH_CLOSE_EXIT_DURATION, Duration::from_secs(2));
    }

    /// Mirrors `tab_placement_test.gd::test_the_middle_of_a_tab_targets_that_tab`
    /// and covers the full `1..=12` tab range and `x < -20` sweep stability.
    #[test]
    fn middle_of_every_tab_targets_that_tab_and_extended_counts_stay_stable() {
        for &width in &[40.0, 104.0, 157.0, 220.0] {
            let stride = width + TAB_GAP;
            for count in 1..=12 {
                for i in 0..count {
                    let middle = i as f32 * stride + width * 0.5;
                    assert_eq!(
                        drop_slot(middle, count, width, None).hover_index,
                        Some(i),
                        "width={width} count={count} tab={i}"
                    );
                }
            }
            for count in 9..=12 {
                let max_x = (count + 2) as f32 * stride;
                let mut prev = 0;
                let mut x = -50.0;
                while x <= max_x {
                    let first = drop_slot(x, count, width, None);
                    assert!(
                        first.index >= prev,
                        "non-monotonic for width={width} count={count} at x={x}: {prev} -> {}",
                        first.index
                    );
                    prev = first.index;
                    let settled = drop_slot(x, count, width, Some(first.index));
                    assert_eq!(
                        settled.index, first.index,
                        "slot flipped for width={width} count={count} at x={x}: {} -> {}",
                        first.index, settled.index
                    );
                    x += 4.0;
                }
            }
        }
    }

    /// Mirrors `window_scale_smoke.gd` width sweep (`1600 -> 533 -> 800`): the tab
    /// strip reflows within the native window width without distorting tab minimums
    /// or leaking overflow across resizes.
    #[test]
    fn strip_reflows_cleanly_across_wide_narrow_and_medium_widths() {
        let mut strip_widths = Vec::new();
        for width in [1600.0_f32, 533.0, 800.0] {
            let computed = layout(workspace_input(width, 4));
            assert!(!computed.overflow, "4 tabs must fit at width={width}");
            assert!(
                computed.strip_width <= width + 1e-3,
                "strip overflowed width={width}: {}",
                computed.strip_width
            );
            assert!(
                computed.tab_width >= computed.min_tab_width && computed.tab_width <= 240.0,
                "tab width out of bounds at width={width}: {}",
                computed.tab_width
            );
            strip_widths.push((computed.strip_width, computed.tab_width));
        }
        assert!(strip_widths[1].1 < strip_widths[0].1);
        assert!(strip_widths[2].1 > strip_widths[1].1);
        assert!(strip_widths[2].1 <= strip_widths[0].1);
    }
}
