//! Replay the frozen camera samples from scene_core_conformance.gd without a renderer.
use graffitty_scene_core::{
    Pose,
    camera_motion::{CameraMotion, Frame},
    glam::{Mat3, Vec3},
};
use serde_json::Value;

fn compare(values: &[f32], expected: &Value, step: usize) {
    let reference = expected.as_array().unwrap();
    assert_eq!(values.len(), reference.len());
    for (&value, item) in values.iter().zip(reference) {
        let target = item.as_f64().unwrap() as f32;
        assert!(
            (value - target).abs() <= 0.002 + target.abs() * 0.00002,
            "camera sample {step}: {value} vs {target}"
        );
    }
}

#[test]
fn both_camera_paths_match_frozen_godot_samples_through_reversals_and_resize() {
    let trace: Value = serde_json::from_str(include_str!(
        "../../../frontends/godot/project/tests/fixtures/scene_core_godot.json"
    ))
    .unwrap();
    let samples = trace["camera"].as_array().unwrap();
    let a = Frame {
        transform: Pose::from_xyz(2., 3., 8.)
            .looking_to(Vec3::new(0.1, -0.2, -1.).normalize(), Vec3::Y),
        rect: [-0.4, -0.3, 0.8, 0.6],
    };
    let b = Frame {
        transform: Pose::from_xyz(32., 5., -8.)
            .looking_to(Vec3::new(-0.3, 0.1, -1.).normalize(), Vec3::Y),
        rect: [-0.2, -0.2, 0.5, 0.4],
    };
    let route = [Vec3::new(12., 10., 5.), Vec3::new(24., 6., -6.)];
    let mut step = 0;
    for waypoints in [&[][..], &route[..]] {
        let mut camera = CameraMotion::new(a);
        camera.retarget_seconds(b, 2.1, waypoints);
        for i in 0..180 {
            match i {
                45 => assert!(camera.retarget_on_path_seconds(a, 1.7)),
                75 => assert!(camera.retarget_on_path_seconds(b, 1.4)),
                100 => camera.retarget_remaining(Frame {
                    rect: [-0.4, -0.1, 0.8, 0.3],
                    ..b
                }),
                _ => {}
            }
            let frame = camera.advance_seconds(1. / 60.);
            if i % 5 != 0 {
                continue;
            }
            let expected = &samples[step];
            let pose = &expected[0]["transform"];
            let basis = Mat3::from_quat(frame.transform.rotation);
            for axis in 0..3 {
                compare(&basis.col(axis).to_array(), &pose[axis], step);
            }
            compare(&frame.transform.translation.to_array(), &pose[3], step);
            compare(&frame.rect, &expected[0]["rect"], step);
            compare(&camera.velocity().to_array(), &expected[1], step);
            compare(&camera.angular_velocity().to_array(), &expected[2], step);
            compare(&camera.framing_velocity().to_array(), &expected[3], step);
            assert_eq!(camera.moving(), expected[4].as_bool().unwrap());
            step += 1;
        }
    }
    assert_eq!(step, samples.len());
}
