use super::*;
use godot::{
    builtin::AnyArray,
    classes::{IRefCounted, RefCounted},
};
use graffitty_scene_core::{
    main_detent::{self, MainDetent, WheelZoomAccumulator},
    navigation::NavigationGraph,
};

#[derive(GodotClass)]
#[class(base=RefCounted)]
struct SceneMainDetent {
    base: Base<RefCounted>,
    detent: MainDetent,
    wheel: WheelZoomAccumulator,
}
#[godot_api]
impl IRefCounted for SceneMainDetent {
    fn init(base: Base<RefCounted>) -> Self {
        Self {
            base,
            detent: MainDetent::default(),
            wheel: WheelZoomAccumulator::default(),
        }
    }
}
#[godot_api]
impl SceneMainDetent {
    #[func]
    fn begin_detent(&mut self, now_ms: i64) -> VarDictionary {
        let mut out = VarDictionary::new();
        match self.detent.begin(now_ms.max(0) as u64) {
            Some((center, zoom)) => {
                out.set("held", true);
                out.set("center", g2(center));
                out.set("zoom", zoom);
            }
            None => {
                out.set("held", false);
            }
        }
        out
    }
    #[func]
    fn evaluate_detent(
        &mut self,
        center: Vector2,
        zoom: f32,
        main_center: Vector2,
        main_zoom: f32,
        viewport: Vector2,
    ) -> bool {
        self.detent
            .evaluate(v2(center), zoom, v2(main_center), main_zoom, v2(viewport))
    }
    #[func]
    fn release_detent(&mut self) {
        self.detent.release();
    }
    #[func]
    fn is_detent_held(&self) -> bool {
        self.detent.is_held()
    }
    #[func]
    fn queue_wheel_zoom(
        &mut self,
        notches: f32,
        anchor: Vector2,
        current_zoom: f32,
        main_zoom: f32,
    ) {
        let main = (main_zoom > 0.0 && main_zoom.is_finite()).then_some(main_zoom);
        self.wheel.queue(notches, v2(anchor), current_zoom, main);
    }
    #[func]
    fn advance_wheel_zoom(&mut self, dt: f32) -> VarDictionary {
        let step = self.wheel.advance(dt);
        let mut out = VarDictionary::new();
        out.set("factor", step.factor);
        out.set("anchor", g2(step.anchor));
        out.set("settled", step.settled);
        out.set("active", self.wheel.active());
        out
    }
    #[func]
    fn cancel_wheel_zoom(&mut self) {
        self.wheel.cancel();
    }
    #[func]
    fn wheel_active(&self) -> bool {
        self.wheel.active()
    }
    #[func]
    fn clamp_zoom(&self, zoom: f32) -> f32 {
        main_detent::clamp_zoom(zoom)
    }
    #[func]
    fn zoomed_out(&self, zoom: f32) -> bool {
        main_detent::zoomed_out(zoom, 1.)
    }
    #[func]
    fn changes_zoom(&self, factor: f32) -> bool {
        main_detent::changes_zoom(factor)
    }
    #[func]
    fn pan_departure(&self, at_main: bool, zoom: f32, departure: f32, rebased_zoom: f32) -> f32 {
        main_detent::pan_departure(
            at_main,
            zoom,
            departure.is_finite().then_some(departure),
            rebased_zoom,
        )
        .unwrap_or(f32::NAN)
    }
    #[func]
    fn is_pan_only(&self, overview: bool, zoom: f32, departure: f32) -> bool {
        main_detent::is_pan_only_excursion(
            overview,
            zoom,
            departure.is_finite().then_some(departure),
        )
    }
    #[func]
    fn should_return_to_main(
        &self,
        overview: bool,
        navigation_in_progress: bool,
        zoom: f32,
        departure_zoom: f32,
        main_rect: Rect2,
        pane_rect: Rect2,
    ) -> bool {
        let pan_only = main_detent::is_pan_only_excursion(
            overview,
            zoom,
            departure_zoom.is_finite().then_some(departure_zoom),
        );
        main_detent::should_return_to_main_on_typing(
            pan_only,
            navigation_in_progress,
            [
                main_rect.position.x,
                main_rect.position.y,
                main_rect.size.x,
                main_rect.size.y,
            ],
            [
                pane_rect.position.x,
                pane_rect.position.y,
                pane_rect.size.x,
                pane_rect.size.y,
            ],
        )
    }
}

#[derive(GodotClass)]
#[class(base=RefCounted)]
struct SceneNavigationGraph {
    base: Base<RefCounted>,
    graph: NavigationGraph,
}
#[godot_api]
impl IRefCounted for SceneNavigationGraph {
    fn init(base: Base<RefCounted>) -> Self {
        Self {
            base,
            graph: NavigationGraph::default(),
        }
    }
}
#[godot_api]
impl SceneNavigationGraph {
    #[func]
    fn replace(&mut self, adjacency: AnyArray) {
        let edges: Vec<Vec<(usize, f64)>> = adjacency
            .iter_shared()
            .map(|links| {
                links
                    .to::<AnyArray>()
                    .iter_shared()
                    .filter_map(|link| {
                        let pair = link.to::<AnyArray>();
                        let next = pair.get(0)?.try_to::<i64>().ok()?;
                        let raw_cost = pair.get(1)?;
                        let cost = if raw_cost.get_type() == VariantType::INT {
                            raw_cost.try_to::<i64>().ok()? as f64
                        } else {
                            raw_cost.try_to::<f64>().ok()?
                        };
                        Some((usize::try_from(next).ok()?, cost))
                    })
                    .collect()
            })
            .collect();
        self.graph.replace(edges);
    }
    #[func]
    fn clear(&mut self) {
        self.graph.clear();
    }
    #[func]
    fn reweight(&mut self, positions: PackedVector3Array) -> bool {
        self.graph.reweight(
            &positions
                .as_slice()
                .iter()
                .copied()
                .map(v3)
                .collect::<Vec<_>>(),
        )
    }
    #[func]
    fn route(&self, from: i64, to: i64) -> PackedInt32Array {
        let (Ok(from), Ok(to)) = (usize::try_from(from), usize::try_from(to)) else {
            return PackedInt32Array::new();
        };
        self.graph
            .route(from, to)
            .into_iter()
            .map(|node| node as i32)
            .collect()
    }
}
