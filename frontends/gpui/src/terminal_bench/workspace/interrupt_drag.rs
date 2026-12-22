//! Replay Godot's session_interrupt_drag_smoke.gd against live terminal streams.
use super::{WorkspaceTrial, pin_resources};
use crate::{Desktop, pane_drag::Handle, session_transition::Mode};
use gpui::*;
use graffitty_protocol::pane_id;
use serde_json::json;
use std::{path::PathBuf, time::Duration};

type View = WindowHandle<Desktop>;

async fn draw(view: View, cx: &mut AsyncApp, image: Option<PathBuf>) {
    cx.background_executor()
        .timer(Duration::from_millis(16))
        .await;
    cx.update(|app| app.global_mut::<WorkspaceTrial>().capture = image);
    cx.update_window(view.into(), |_, win, app| {
        win.refresh();
        win.draw(app).clear(app);
    })
    .unwrap();
}

fn switch(view: View, cx: &mut AsyncApp, target: &str, effect: Mode) {
    view.update(cx, |ui, _, _| {
        ui.session_effect = effect;
        ui.request(json!({"type":"session_switch","name":target}))
    })
    .unwrap()
    .expect("request workspace");
}

async fn settle(view: View, cx: &mut AsyncApp, target: &str) {
    let mut stable = 0;
    for _ in 0..300 {
        draw(view, cx, None).await;
        let ready = view
            .update(cx, |ui, _, _| {
                pin_resources(ui);
                ui.workspace == target
                    && ui.workspace_topology_ready
                    && ui.session_switching.is_none()
                    && ui.session_flight.is_none()
                    && ui.departure.is_none()
                    && ui.retired_tabs.is_empty()
                    && ui.fit_motion.is_none()
                    && ui.glide.is_none()
                    && ui.geometry.is_none()
                    && ui.drop_motion.is_none()
                    && !ui.workspace_edit_pending()
                    && ui.pane.is_some_and(|id| ui.frames.contains_key(&id))
            })
            .unwrap();
        stable = if ready { stable + 1 } else { 0 };
        if stable == 12 {
            return;
        }
    }
    panic!("destination did not settle in {target}");
}

pub(super) fn run(view: View, cx: &mut App) {
    let dir = PathBuf::from(std::env::var_os("GRAFFITTY_TEST_GRID_DIR").unwrap());
    let alpha = std::env::var("GRAFFITTY_TEST_HOME").unwrap();
    let beta = std::env::var("GRAFFITTY_TEST_AWAY").unwrap();
    assert_ne!(alpha, beta);
    cx.spawn(async move |cx| {
        settle(view, cx, &alpha).await;
        let destinations = [("beta", &beta, &alpha), ("alpha", &alpha, &beta)];
        for (name, target, _) in destinations {
            switch(view, cx, target, Mode::None);
            settle(view, cx, target).await;
            draw(view, cx, Some(dir.join(format!("reference-{name}.png")))).await;
        }
        for (label, effect) in [
            ("fly-away-and-in", Mode::FlyAwayAndIn),
            ("fly-away", Mode::FlyAway),
        ] {
            for (name, target, other) in destinations {
                let shot = |stage: &str| Some(dir.join(format!("{label}-{name}-{stage}.png")));
                let mut interrupted = false;
                for (i, count) in [1, 3, 8, 20, 2].into_iter().enumerate() {
                    let next = if i % 2 == 0 { target } else { other };
                    if i > 0
                        && view
                            .update(cx, |ui, _, _| {
                                ui.session_flight.is_some() && ui.workspace != *next
                            })
                            .unwrap()
                    {
                        interrupted = true;
                    }
                    switch(view, cx, next, effect);
                    for _ in 0..count {
                        draw(view, cx, None).await;
                    }
                }
                assert!(interrupted, "{label}-{name} missed every active flight");
                switch(view, cx, target, effect);
                settle(view, cx, target).await;
                draw(view, cx, shot("landed")).await;

                let from = view
                    .update(cx, |ui, win, _| {
                        let tab = ui.tab.unwrap();
                        let area = ui.tab_area(tab).unwrap();
                        let key = pane_id::address(ui.pane.unwrap());
                        assert!(!ui.state.layout.tabs[&tab].enabled);
                        let r = ui.pane_rects[&key];
                        let (scale, x, y) = ui.sheet_projection(win, area);
                        let from = point(
                            px(x + (r[0] + r[2] / 2. - area[0]) * scale),
                            px(ui.tab_bar_height() + y + (r[1] + 14. - area[1]) * scale),
                        );
                        ui.start_geometry(Handle::Position(key), from, scale, win);
                        assert!(ui.geometry.is_some());
                        from
                    })
                    .unwrap();
                for i in 0..10 {
                    let pos = from + point(px(4. * i as f32), px(2. * i as f32));
                    view.update(cx, |ui, win, _| ui.drag_geometry(pos, false, win))
                        .unwrap()
                        .unwrap();
                    draw(view, cx, shot(&format!("drag-{i}"))).await;
                }
                let end = from + point(px(36.), px(18.));
                view.update(cx, |ui, win, _| ui.drag_geometry(end, true, win))
                    .unwrap()
                    .unwrap();
                settle(view, cx, target).await;
                draw(view, cx, shot("dropped")).await;
                eprintln!("Captured {label}-{name}");
            }
        }
        cx.update(|app| app.quit());
    })
    .detach();
}
