use godot::prelude::*;
use graffitty_scene_core::main_follow::{self, ActivityEffect, Follow, SizeOwner};

#[derive(GodotClass)]
#[class(init, base=RefCounted)]
struct SceneMainFollow {
    state: Follow,
}

fn area(r: Rect2) -> [f32; 4] {
    [r.position.x, r.position.y, r.size.x, r.size.y]
}

#[godot_api]
impl SceneMainFollow {
    #[func]
    fn observe(
        &mut self,
        tab: i64,
        owner: GString,
        fit: Rect2,
        current: Rect2,
        enabled: bool,
        pending: bool,
    ) -> bool {
        self.state.observe(
            tab.try_into().ok(),
            SizeOwner::parse(&owner.to_string()),
            area(fit),
            Some(area(current)),
            enabled,
            pending,
        )
    }
    #[func]
    fn claimed(&mut self) {
        self.state.claimed();
    }
    #[func]
    fn reconnect(&mut self) {
        self.state.reconnect();
    }
    #[func]
    fn activity(&self, owner: GString, discrete: bool, pending: bool) -> GString {
        match main_follow::activity(SizeOwner::parse(&owner.to_string()), discrete, pending) {
            ActivityEffect::RefreshHold => "hold",
            ActivityEffect::RequestClaim => "claim",
            ActivityEffect::None => "",
        }
        .into()
    }
    #[func]
    fn claim_settled(ack: i64, topology: i64, elapsed_ms: i64) -> bool {
        main_follow::claim_settled(
            ack.try_into().ok(),
            topology.try_into().ok(),
            elapsed_ms.max(0) as u64,
        )
    }
    #[func]
    fn interval_ms() -> i64 {
        main_follow::ACTIVITY_MS as i64
    }
    #[func]
    fn same_area(a: Rect2, b: Rect2) -> bool {
        main_follow::same_area(area(a), area(b))
    }
}
