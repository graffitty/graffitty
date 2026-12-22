//! Replay the same collision chain as Godot's scene_core_conformance.gd.
use glam::Vec2;
use graffitty_scene_core::pane_physics::{Movable, PanePhysics, Placement, Rect, Rectangles};

#[test]
fn dragging_across_a_pane_releases_the_chain_on_the_short_axis() {
    let trace: serde_json::Value = serde_json::from_str(include_str!(
        "../../../frontends/godot/project/tests/fixtures/scene_core_godot.json"
    ))
    .unwrap();
    let pane = |x| Rect {
        position: Vec2::new(x, 200.),
        size: Vec2::new(320., 200.),
    };
    let mut rects: Rectangles = [
        ("held".into(), pane(200.)),
        ("free".into(), pane(200.)),
        ("third".into(), pane(520.)),
    ]
    .into();
    let mut movable: Movable = [
        ("free".into(), Placement::Free),
        ("third".into(), Placement::Free),
    ]
    .into();
    let area = Rect {
        position: Vec2::ZERO,
        size: Vec2::new(1200., 800.),
    };
    let mut physics = PanePhysics::default();
    let samples = trace["physics"].as_array().unwrap();
    assert_eq!(samples.len(), 24);
    for frame in 0..720 {
        if frame < 30 {
            rects["held"].position.x += 2.;
        }
        if frame == 60 {
            movable.insert("held".into(), Placement::Free);
        }
        if frame == 120 {
            rects.shift_remove("third");
            movable.shift_remove("third");
        }
        rects = physics.step(&rects, &movable, area, 1. / 60., |_, r| r);
        if frame % 30 != 0 {
            continue;
        }
        let sample = &samples[frame / 30];
        assert_eq!(
            physics.sleeping(),
            sample[1].as_bool().unwrap(),
            "frame {frame}"
        );
        assert_eq!(rects.len(), sample[0].as_object().unwrap().len());
        for (key, rect) in &rects {
            for (axis, value) in rect.position.to_array().into_iter().enumerate() {
                let expected = sample[0][key][0][axis].as_f64().unwrap() as f32;
                assert!(
                    (value - expected).abs() <= 0.002 + expected.abs() * 0.00002,
                    "{frame} {key} axis {axis}: {value} vs {expected}"
                );
            }
        }
    }
}
