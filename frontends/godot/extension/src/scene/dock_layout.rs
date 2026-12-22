//! Godot bindings for shared dock band layout math (`graffitty_scene_core::dock_layout`).
use super::*;
use godot::classes::{IRefCounted, RefCounted};
use graffitty_scene_core::dock_layout::{self, BandSide, Rect};

fn to_core_rect(r: Rect2) -> Rect {
    Rect::new(r.position.x, r.position.y, r.size.x, r.size.y)
}

fn to_gd_rect(r: Rect) -> Rect2 {
    Rect2::new(Vector2::new(r.x, r.y), Vector2::new(r.width, r.height))
}

#[derive(GodotClass)]
#[class(base=RefCounted)]
struct SceneDockLayout {
    base: Base<RefCounted>,
}

#[godot_api]
impl IRefCounted for SceneDockLayout {
    fn init(base: Base<RefCounted>) -> Self {
        Self { base }
    }
}

#[godot_api]
impl SceneDockLayout {
    #[func]
    fn center_minimum(&self, touch: bool) -> f32 {
        dock_layout::center_minimum(touch)
    }

    #[func]
    fn rows_total(&self, heights: PackedFloat32Array, gap: f32) -> f32 {
        dock_layout::rows_total(heights.as_slice(), gap)
    }

    #[func]
    fn band_height_limit(
        &self,
        area_height: f32,
        other_rows_total: f32,
        reserved_extra: f32,
        gap: f32,
    ) -> f32 {
        dock_layout::band_height_limit(area_height, other_rows_total, reserved_extra, gap)
    }

    #[func]
    fn fit_band_heights(
        &self,
        top: bool,
        heights: PackedFloat32Array,
        floors: PackedFloat32Array,
        limit: f32,
        gap: f32,
    ) -> PackedFloat32Array {
        let fitted = dock_layout::fit_band_rows(
            BandSide::from_top(top),
            heights.as_slice(),
            limit,
            gap,
            floors.as_slice(),
        );
        PackedFloat32Array::from(fitted.as_slice())
    }

    #[func]
    fn band_span(&self, area: Rect2, left_inset: f32, right_inset: f32, gap: f32) -> Vector2 {
        let (start, width) =
            dock_layout::band_span(area.position.x, area.size.x, left_inset, right_inset, gap);
        Vector2::new(start, width)
    }

    #[allow(clippy::too_many_arguments)]
    #[func]
    fn band_row_rects(
        &self,
        top: bool,
        area: Rect2,
        left_inset: f32,
        right_inset: f32,
        outer_offset: f32,
        heights: PackedFloat32Array,
        gap: f32,
    ) -> Array<Rect2> {
        dock_layout::band_row_rects(
            BandSide::from_top(top),
            to_core_rect(area),
            left_inset,
            right_inset,
            outer_offset,
            heights.as_slice(),
            gap,
        )
        .into_iter()
        .map(to_gd_rect)
        .collect()
    }

    #[func]
    fn band_row_cells(&self, row_rect: Rect2, weights: PackedFloat32Array, gap: f32) -> Array<Rect2> {
        dock_layout::band_row_cells(to_core_rect(row_rect), weights.as_slice(), gap)
            .into_iter()
            .map(to_gd_rect)
            .collect()
    }

    #[func]
    fn sidebar_width_limit(
        &self,
        area_width: f32,
        other_occupied: bool,
        center_min: f32,
        gap: f32,
    ) -> f32 {
        dock_layout::sidebar_width_limit(area_width, other_occupied, center_min, gap)
    }

    #[allow(clippy::too_many_arguments)]
    #[func]
    fn sidebar_column_rect(
        &self,
        left_side: bool,
        area: Rect2,
        left_occupied: bool,
        right_occupied: bool,
        left_width: f32,
        right_width: f32,
        center_min: f32,
        gap: f32,
    ) -> Rect2 {
        let (left, right) = dock_layout::sidebar_column_rects(
            to_core_rect(area),
            left_occupied,
            right_occupied,
            left_width,
            right_width,
            center_min,
            gap,
        );
        to_gd_rect(if left_side { left } else { right })
    }

    #[func]
    fn sidebar_toggle_fold(&self, width: f32, expanded: f32, scale: f32) -> Vector2 {
        let (next_width, next_expanded) = dock_layout::sidebar_toggle_fold(width, expanded, scale);
        Vector2::new(next_width, next_expanded)
    }

    #[func]
    fn sidebar_rescaled_width(
        &self,
        width: f32,
        previous_max_scale: f32,
        current_max_scale: f32,
    ) -> f32 {
        dock_layout::sidebar_rescaled_width(width, previous_max_scale, current_max_scale)
    }

    #[func]
    fn sidebar_remember_expanded(
        &self,
        width: f32,
        before: f32,
        expanded: f32,
        scale: f32,
    ) -> f32 {
        dock_layout::sidebar_remember_expanded(width, before, expanded, scale)
    }
}
