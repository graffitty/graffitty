//! Godot bindings for shared tab strip geometry and motion (`graffitty_scene_core::tab_strip`).
use super::*;
use godot::classes::{IRefCounted, RefCounted};
use graffitty_scene_core::tab_strip::{self, LayoutInput};

#[derive(GodotClass)]
#[class(base=RefCounted)]
struct SceneTabStrip {
    base: Base<RefCounted>,
}

#[godot_api]
impl IRefCounted for SceneTabStrip {
    fn init(base: Base<RefCounted>) -> Self {
        Self { base }
    }
}

#[godot_api]
impl SceneTabStrip {
    #[func]
    fn bounds_duration(&self) -> f64 {
        tab_strip::BOUNDS_DURATION.as_secs_f64()
    }

    #[func]
    fn close_exit_duration(&self) -> f64 {
        tab_strip::CLOSE_EXIT_DURATION.as_secs_f64()
    }

    #[func]
    fn touch_close_exit_duration(&self) -> f64 {
        tab_strip::TOUCH_CLOSE_EXIT_DURATION.as_secs_f64()
    }

    #[func]
    fn bounds_weight(&self, elapsed_seconds: f64) -> f64 {
        tab_strip::bounds_weight(elapsed_seconds)
    }

    #[allow(clippy::too_many_arguments)]
    #[func]
    fn layout(
        &self,
        available_width: f32,
        tab_count: i32,
        external_drop_hint: i32,
        min_tab_width: f32,
        max_tab_width: f32,
        compact_ordinal_width: f32,
        touch: bool,
        navigation_width: f32,
        closing_available: f32,
    ) -> VarDictionary {
        let fitted = tab_strip::layout(LayoutInput {
            available_width,
            tab_count: tab_count.max(0) as usize,
            external_drop_hint: (external_drop_hint >= 0).then_some(external_drop_hint as usize),
            min_tab_width,
            max_tab_width,
            compact_ordinal_width: (compact_ordinal_width >= 0.0).then_some(compact_ordinal_width),
            touch,
            navigation_width,
            closing_available: (closing_available >= 0.0).then_some(closing_available),
        });
        let xs: Vec<f32> = fitted.tabs.iter().map(|slot| slot.x).collect();
        let tab_xs = PackedFloat32Array::from(xs.as_slice());
        let mut out = VarDictionary::new();
        out.set("min_tab_width", fitted.min_tab_width);
        out.set("overflow", fitted.overflow);
        out.set("strip_available", fitted.strip_available);
        out.set("strip_width", fitted.strip_width);
        out.set("tab_width", fitted.tab_width);
        out.set("stride", fitted.stride);
        out.set("slot_count", fitted.slot_count as i64);
        out.set("content_width", fitted.content_width);
        out.set("tab_xs", &tab_xs);
        out.set(
            "incoming_x",
            fitted.incoming_slot.map_or(-1.0f32, |slot| slot.x),
        );
        out
    }

    #[func]
    fn tab_width(
        &self,
        available_width: f32,
        tab_count: i32,
        min_tab_width: f32,
        max_tab_width: f32,
        closing_available: f32,
    ) -> f32 {
        tab_strip::tab_width(
            available_width,
            tab_count.max(0) as usize,
            min_tab_width,
            max_tab_width,
            (closing_available >= 0.0).then_some(closing_available),
        )
    }

    #[func]
    fn drop_slot(&self, x: f32, count: i32, tab_width: f32, gap: i32) -> VarDictionary {
        let place = tab_strip::drop_slot(
            x,
            count.max(0) as usize,
            tab_width,
            (gap >= 0).then_some(gap as usize),
        );
        let mut out = VarDictionary::new();
        out.set("index", place.index as i64);
        out.set(
            "hover_index",
            place.hover_index.map_or(-1i64, |index| index as i64),
        );
        out
    }

    #[allow(clippy::too_many_arguments)]
    #[func]
    fn external_drop_hint(
        &self,
        local_x: f32,
        local_y: f32,
        scroll_x: f32,
        strip_width: f32,
        strip_height: f32,
        count: i32,
        tab_width: f32,
        current_hint: i32,
    ) -> VarDictionary {
        let hint = tab_strip::external_drop_hint(
            local_x,
            local_y,
            scroll_x,
            strip_width,
            strip_height,
            count.max(0) as usize,
            tab_width,
            (current_hint >= 0).then_some(current_hint as usize),
        );
        let mut out = VarDictionary::new();
        out.set("index", hint.index as i64);
        out.set(
            "hover_index",
            hint.hover_index.map_or(-1i64, |index| index as i64),
        );
        out.set("placeholder_x", hint.placeholder_x);
        out.set("indicator_x", hint.indicator_x);
        out
    }

    #[func]
    fn indicator_x(&self, index: i32, tab_width: f32, scroll_x: f32, strip_width: f32) -> f32 {
        tab_strip::indicator_x(index.max(0) as usize, tab_width, scroll_x, strip_width)
    }

    #[func]
    fn midpoint_drop_slot(
        &self,
        pointer_x: f32,
        grab_offset: f32,
        count: i32,
        tab_width: f32,
        gap: i32,
    ) -> i64 {
        tab_strip::midpoint_drop_slot(
            pointer_x,
            grab_offset,
            count.max(0) as usize,
            tab_width,
            gap.max(0) as usize,
        ) as i64
    }

    #[func]
    fn autoscroll_direction(&self, x: f32, strip_width: f32) -> f32 {
        tab_strip::autoscroll_direction(x, strip_width)
    }

    #[func]
    fn in_close_area(&self, point: Vector2, origin: Vector2, size: Vector2, scale: f32) -> bool {
        tab_strip::in_close_area(
            [point.x, point.y],
            [origin.x, origin.y],
            [size.x, size.y],
            scale,
        )
    }

    #[func]
    fn animated_viewport_width(
        &self,
        strip_width: f32,
        strip_available: f32,
        animated_width: f32,
    ) -> f32 {
        tab_strip::animated_viewport_width(strip_width, strip_available, animated_width)
    }

    #[func]
    fn chromium_narrow_width(&self) -> f32 {
        tab_strip::CHROMIUM_NARROW_WIDTH
    }

    #[func]
    fn chromium_close_visible(
        &self,
        width: f32,
        min_tab_width: f32,
        selected: bool,
        hovered: bool,
        touch: bool,
    ) -> bool {
        tab_strip::chromium_close_visibility(width, min_tab_width, selected, hovered, touch).visible
    }

    /// Each sample holds the visible button width and elapsed collapse time.
    /// ScrollContainer already owns the viewport and clamps its offset.
    #[func]
    fn chromium_scroll_limit(
        &self,
        tab_count: i32,
        tab_width: f32,
        viewport: f32,
        samples: PackedVector2Array,
    ) -> f32 {
        let settled = tab_strip::settled_content_width(tab_count.max(0) as usize, tab_width);
        let slots = samples.as_slice().iter().map(|sample| tab_strip::AnimatedSlot {
            left: 0.,
            width: sample.x,
            collapsed: tab_strip::bounds_weight(f64::from(sample.y)) as f32,
            dragged: false,
        });
        tab_strip::animated_strip_metrics(slots, viewport, viewport, settled).scroll_limit
    }
}
