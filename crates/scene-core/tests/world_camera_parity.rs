//! Independent parity and edge-case tests for `world_follow` and `world_sheet`:
//! exact rest, portrait near clipping, pan/zoom projection parity across rotated
//! cameras, extreme navigation bounds/overscan coverage, and interrupted switches.
use graffitty_scene_core::Pose;
use graffitty_scene_core::camera_motion::{CameraMotion, Frame};
use graffitty_scene_core::glam::{Mat3, Quat, Vec2, Vec3};
use graffitty_scene_core::main_detent::compose_view;
use graffitty_scene_core::world_follow::{
    DOLLY_OCTAVES, DOLLY_RELEASE, Follow, FollowBlend, IMAGE_REACH, OVERSCAN, REACH, Reach,
    SwitchDolly, bounded_zoom, follow_eye, image_rect, overscan_tan,
};
use graffitty_scene_core::world_sheet::{
    PieceCamera, Rebind, Wall, canvas_sheet_to_screen, project_rect, screen_to_sheet, sheet_at,
    sheet_point, sheet_to_screen, visible_outline, window_outline, window_warp,
};

const LANDSCAPE: [f32; 2] = [1600., 1000.];
const PORTRAIT: [f32; 2] = [390., 844.];
const NEAR: f32 = 0.05;
const DISTANCE: f32 = 4.0;

fn authored_frame(eye: Vec3, direction: Vec3, up: Vec3) -> Frame {
    let half = 30f32.to_radians().tan();
    Frame {
        transform: Pose::from_translation(eye).looking_to(direction, up),
        rect: [-half, -half, 2. * half, 2. * half],
    }
}

fn view_depth(camera: Frame, point: Vec3) -> f32 {
    let local = camera.transform.rotation.inverse() * (point - camera.transform.translation);
    -local.z
}

fn close_2d(a: [f32; 2], b: [f32; 2], eps: f32) -> bool {
    (a[0] - b[0]).abs() <= eps && (a[1] - b[1]).abs() <= eps
}

fn polygon_area(points: &[[f32; 2]]) -> f32 {
    let mut sum = 0.0_f64;
    for i in 0..points.len() {
        let a = points[i];
        let b = points[(i + 1) % points.len()];
        sum += f64::from(a[0]) * f64::from(b[1]) - f64::from(b[0]) * f64::from(a[1]);
    }
    (sum.abs() * 0.5) as f32
}

/// Applies `follow_eye` to a keep-width authored `Frame` the same way
/// `world_preview::followed_wall` does.
fn move_frame_by_follow(frame: Frame, distance: f32, viewport: [f32; 2], follow: Follow, reach: Reach) -> Frame {
    let aspect = viewport[0] / viewport[1].max(1.);
    let tan_half_y = frame.rect[2] * 0.5 / aspect.max(1e-6);
    let rot = frame.transform.rotation;
    let centre = Vec2::new(viewport[0] * 0.5, viewport[1] * 0.5);
    let mut transform = frame.transform;
    transform.translation = follow_eye(
        transform.translation,
        rot * Vec3::NEG_Z,
        rot * Vec3::Y,
        distance,
        tan_half_y,
        viewport[1],
        centre,
        follow,
        reach,
    );
    Frame { transform, rect: frame.rect }
}

fn piece_camera(viewport: [f32; 2]) -> PieceCamera {
    PieceCamera {
        focal: viewport[1] * 0.5 / 30f32.to_radians().tan(),
        distance: DISTANCE,
        viewport,
    }
}

fn piece_point_at(camera: PieceCamera, [x, y]: [f32; 2]) -> [f32; 3] {
    let unit = camera.distance / camera.focal;
    [
        (x - camera.viewport[0] * 0.5) * unit,
        (camera.viewport[1] * 0.5 - y) * unit,
        -camera.distance,
    ]
}

fn piece_to_screen(camera: PieceCamera, [x, y, z]: [f32; 3]) -> Option<[f32; 2]> {
    (-z >= NEAR).then(|| {
        [
            camera.viewport[0] * 0.5 + x / -z * camera.focal,
            camera.viewport[1] * 0.5 - y / -z * camera.focal,
        ]
    })
}

#[test]
fn exact_rest_preserves_eye_sheet_corners_overscan_and_rebind() {
    let rolled_up = Quat::from_axis_angle(Vec3::NEG_Z, 0.25) * Vec3::Y;
    let frames = [
        authored_frame(Vec3::ZERO, Vec3::NEG_Z, Vec3::Y),
        authored_frame(Vec3::new(3.5, -1.2, 7.0), Vec3::new(-0.4, 0.2, -1.0), rolled_up),
    ];

    for viewport in [LANDSCAPE, PORTRAIT, [1170., 2532.]] {
        let aspect = viewport[0] / viewport[1];
        let origin = Vec2::new(0., 44.);
        let view = (0.75, 118.5, -24.25);
        let follow = Follow::between(view, view, origin);
        assert_eq!(follow.zoom, 1.0);
        assert!(follow.offset.length() < 1e-5, "rest offset must be zero: {:?}", follow.offset);
        assert_eq!(bounded_zoom(1.0, REACH), 1.0);
        assert_eq!(bounded_zoom(1.0, IMAGE_REACH), 1.0);

        // Overscanned image at rest cancels `overscan_tan` exactly.
        let bounds = [12., 44., viewport[0], viewport[1]];
        let rect = image_rect(bounds, Follow::REST);
        let expected_w = viewport[0] * OVERSCAN;
        let expected_h = viewport[1] * OVERSCAN;
        assert!((rect[2] - expected_w).abs() < 1e-2);
        assert!((rect[3] - expected_h).abs() < 1e-2);
        assert!((rect[0] + rect[2] * 0.5 - (bounds[0] + bounds[2] * 0.5)).abs() < 1e-2);
        assert!((rect[1] + rect[3] * 0.5 - (bounds[1] + bounds[3] * 0.5)).abs() < 1e-2);
        let tan = 0.55;
        assert!((overscan_tan(tan) / tan - OVERSCAN).abs() < 1e-6);

        for rest in frames {
            let moved = move_frame_by_follow(rest, DISTANCE, viewport, follow, REACH);
            assert!(
                moved.transform.translation.distance(rest.transform.translation) < 1e-5,
                "rest must not move eye"
            );
            let wall = Wall::resting(rest, DISTANCE, aspect);
            let map = sheet_to_screen(wall, rest, viewport).expect("rest map");
            let inv = screen_to_sheet(wall, rest, viewport).expect("rest inverse");
            let corners = [
                ([0., 0.], [0., 0.]),
                ([1., 0.], [viewport[0], 0.]),
                ([1., 1.], viewport),
                ([0., 1.], [0., viewport[1]]),
                ([0.5, 0.5], [viewport[0] * 0.5, viewport[1] * 0.5]),
            ];
            for (uv, want) in corners {
                let got = sheet_point(map, uv, NEAR).expect("rest point in front");
                assert!(close_2d(got, want, 1e-2), "{viewport:?} {uv:?}: {got:?} != {want:?}");
            }
            for uv in [[0.1, 0.2], [0.5, 0.5], [0.87, 0.73]] {
                let px = sheet_point(map, uv, NEAR).unwrap();
                let back = sheet_at(inv, px, NEAR).expect("rest inverse hits sheet");
                assert!(close_2d(back, uv, 1e-3), "{back:?} != {uv:?}");
            }
            let outline = visible_outline(wall, rest, viewport, NEAR);
            assert!(outline.len() >= 4, "rest wall must cover full viewport: {outline:?}");
            for &p in &outline {
                let on_edge = p[0].abs() <= 1e-2
                    || (p[0] - viewport[0]).abs() <= 1e-2
                    || p[1].abs() <= 1e-2
                    || (p[1] - viewport[1]).abs() <= 1e-2;
                assert!(
                    p[0] >= -1e-2
                        && p[0] <= viewport[0] + 1e-2
                        && p[1] >= -1e-2
                        && p[1] <= viewport[1] + 1e-2
                        && on_edge,
                    "rest outline vertex left viewport boundary: {p:?} in {viewport:?}"
                );
            }
            for corner in [[0., 0.], [viewport[0], 0.], viewport, [0., viewport[1]]] {
                assert!(
                    outline.iter().any(|&p| close_2d(p, corner, 1e-2)),
                    "rest outline missing viewport corner {corner:?}: {outline:?}"
                );
            }
            let area = polygon_area(&outline);
            let want_area = viewport[0] * viewport[1];
            assert!(
                (area - want_area).abs() <= want_area * 1e-4,
                "rest outline area {area} != viewport area {want_area}: {outline:?}"
            );

            let full = [0., 0., viewport[0], viewport[1]];
            let rebind = Rebind::new(piece_camera(viewport), rest, full, rest, full, DISTANCE).expect("rest rebind");
            assert!((rebind.linear - Mat3::IDENTITY).abs_diff_eq(Mat3::ZERO, 1e-5));
            assert!(rebind.translation.length() < 1e-5);
        }
    }

    // Stateful motion helpers stay idle at rest.
    let mut dolly = SwitchDolly::default();
    assert_eq!(dolly.sample(None, false, 0.0), 1.0);
    assert!(!dolly.moving());
    assert_eq!(dolly.sample(Some((1, 0.0, 1.0)), false, 0.0), 1.0);
    assert_eq!(dolly.sample(Some((1, 1.0, 1.0)), false, 0.5), 1.0);
    assert_eq!(dolly.sample(None, false, 0.6), 1.0);
    assert!(!dolly.moving());

    let mut blend: FollowBlend<u32> = FollowBlend::default();
    assert_eq!(blend.sample(None, Follow::REST), Follow::REST);
    assert_eq!(blend.sample(Some((1, 0.5)), Follow::REST), Follow::REST);
}

#[test]
fn portrait_near_clipping_keeps_visible_slice_and_rejects_behind_near() {
    let aspect = PORTRAIT[0] / PORTRAIT[1];
    let rest = authored_frame(Vec3::ZERO, Vec3::NEG_Z, Vec3::Y);
    let wall = Wall::resting(rest, DISTANCE, aspect);
    // Tall portrait wall has vertical half-extent > distance, making pitch near-clip easy to hit.
    assert!(wall.up.length() > DISTANCE, "portrait wall must exceed distance vertically");

    // Case 1: top edge crosses behind the near plane while lower half stays ahead.
    let pitched = authored_frame(Vec3::new(0., 2.0, -3.0), Vec3::new(0., -0.7, -1.0), Vec3::Y);
    let map = sheet_to_screen(wall, pitched, PORTRAIT).expect("pitched portrait map");
    let inv = screen_to_sheet(wall, pitched, PORTRAIT).expect("pitched portrait inverse");
    assert!(sheet_point(map, [0.5, 0.0], NEAR).is_none(), "top edge must clip behind near");
    assert!(project_rect(map, [0., 0., 1., 1.], NEAR).is_none(), "full rect fails when top crosses near");
    let lower_rect = project_rect(map, [0.1, 0.5, 0.8, 0.4], NEAR).expect("lower portrait sub-rect stays ahead");
    assert!(lower_rect[2] > 0. && lower_rect[3] > 0., "projected sub-rect must be non-empty: {lower_rect:?}");

    let outline = visible_outline(wall, pitched, PORTRAIT, NEAR);
    assert!(outline.len() >= 3, "clipped portrait outline must stay visible: {outline:?}");
    for p in &outline {
        assert!(
            p[0].is_finite()
                && p[1].is_finite()
                && p[0] >= -1e-2
                && p[0] <= PORTRAIT[0] + 1e-2
                && p[1] >= -1e-2
                && p[1] <= PORTRAIT[1] + 1e-2,
            "outline vertex left portrait viewport: {p:?}"
        );
    }
    let centroid = outline.iter().fold([0., 0.], |acc, p| [acc[0] + p[0], acc[1] + p[1]]);
    let centroid = [centroid[0] / outline.len() as f32, centroid[1] / outline.len() as f32];
    let uv = sheet_at(inv, centroid, NEAR).expect("clipped polygon centroid must hit sheet");
    assert!(view_depth(pitched, wall.point(uv)) >= NEAR - 1e-3);

    // Every sampled pixel across the portrait viewport either misses or hits at depth >= NEAR.
    for iy in 0..=24 {
        for ix in 0..=12 {
            let px = [ix as f32 * PORTRAIT[0] / 12., iy as f32 * PORTRAIT[1] / 24.];
            if let Some(hit_uv) = sheet_at(inv, px, NEAR) {
                let world = wall.point(hit_uv);
                let depth = view_depth(pitched, world);
                assert!(depth >= NEAR - 1e-3, "pixel {px:?} sampled behind near (depth={depth})");
                let back = sheet_point(map, hit_uv, NEAR * 0.99).expect("inverse hit must project forward");
                assert!(close_2d(back, px, 1e-1), "round-trip mismatch {px:?} vs {back:?}");
            }
        }
    }

    // Case 2: single corner ([1, 0]) crosses behind near while the other 3 stay ahead.
    let corner_clip = authored_frame(Vec3::new(1.5, 3.0, -3.2), Vec3::new(-0.6, -0.6, -1.0), Vec3::Y);
    let corner_map = sheet_to_screen(wall, corner_clip, PORTRAIT).expect("corner-clip map");
    assert!(sheet_point(corner_map, [1., 0.], NEAR).is_none(), "top-right corner behind near");
    for ahead_uv in [[0., 0.], [0., 1.], [1., 1.]] {
        assert!(sheet_point(corner_map, ahead_uv, NEAR).is_some(), "corner {ahead_uv:?} must stay ahead");
    }
    let clipped = visible_outline(wall, corner_clip, PORTRAIT, NEAR);
    assert!(clipped.len() >= 3, "single-corner portrait clip keeps visible polygon");
    for p in &clipped {
        assert!(p[0] >= -1e-2 && p[0] <= PORTRAIT[0] + 1e-2 && p[1] >= -1e-2 && p[1] <= PORTRAIT[1] + 1e-2);
    }

    // Case 3: portrait wall completely behind camera draws nothing.
    let passed = authored_frame(Vec3::new(0., 0., -DISTANCE - 0.5), Vec3::NEG_Z, Vec3::Y);
    assert!(visible_outline(wall, passed, PORTRAIT, NEAR).is_empty());
    let passed_inv = screen_to_sheet(wall, passed, PORTRAIT).expect("parallel behind-wall inverse");
    assert!(sheet_at(passed_inv, [PORTRAIT[0] * 0.5, PORTRAIT[1] * 0.5], NEAR).is_none());
}

#[test]
fn pan_and_zoom_match_wall_projection_across_landscape_portrait_and_rolled_cameras() {
    let rolled_up = Quat::from_axis_angle(Vec3::new(-0.2, 0.1, -1.0).normalize(), 0.35) * Vec3::Y;
    let cameras = [
        authored_frame(Vec3::ZERO, Vec3::NEG_Z, Vec3::Y),
        authored_frame(Vec3::new(-2.0, 1.5, 3.0), Vec3::new(0.4, -0.2, -1.0), rolled_up),
    ];

    for viewport in [LANDSCAPE, PORTRAIT] {
        let aspect = viewport[0] / viewport[1];
        // Pure pan and moderate zoom+pan strictly inside REACH's linear knee.
        let cases = [
            Follow { zoom: 1.0, offset: Vec2::new(64., -38.) },
            Follow { zoom: 1.0, offset: Vec2::new(-120., 95.) },
            Follow { zoom: 0.92, offset: Vec2::new(45., -22.) },
            Follow { zoom: 1.12, offset: Vec2::new(-30., 18.) },
        ];
        for rest in cameras {
            let wall = Wall::resting(rest, DISTANCE, aspect);
            for follow in cases {
                assert!(
                    (bounded_zoom(follow.zoom, REACH) - follow.zoom).abs() < 1e-6,
                    "test case must sit inside REACH knee"
                );
                let moved = move_frame_by_follow(rest, DISTANCE, viewport, follow, REACH);
                let map = sheet_to_screen(wall, moved, viewport).expect("moved map");
                for uv in [[0.15, 0.2], [0.5, 0.5], [0.85, 0.8], [0.2, 0.9]] {
                    let rest_px = Vec2::new(uv[0] * viewport[0], uv[1] * viewport[1]);
                    let want = follow.apply(rest_px);
                    let got = sheet_point(map, uv, NEAR).expect("followed wall stays in front");
                    assert!(
                        close_2d(got, [want.x, want.y], 0.05),
                        "viewport={viewport:?} follow={follow:?} uv={uv:?}: got={got:?} want={want:?}"
                    );
                }
            }
        }

        // `image_rect` near-rest parity and monotonic pan saturation within bounds.
        let bounds = [0., 40., viewport[0], viewport[1]];
        let centre = Vec2::new(bounds[0] + bounds[2] * 0.5, bounds[1] + bounds[3] * 0.5);
        let gentle = Follow { zoom: 1.02, offset: Vec2::new(8., -5.) };
        let [x, y, w, h] = image_rect(bounds, gentle);
        assert!((w / (bounds[2] * OVERSCAN) - gentle.zoom).abs() < 1e-5);
        assert!((h / (bounds[3] * OVERSCAN) - gentle.zoom).abs() < 1e-5);
        let expected_centre = gentle.apply(centre);
        assert!(
            close_2d([x + w * 0.5, y + h * 0.5], [expected_centre.x, expected_centre.y], 0.05),
            "image_rect must match wall pan near rest"
        );

        let mut last_x = image_rect(bounds, Follow::REST)[0];
        for step in 1..=25 {
            let pan = step as f32 * 40.;
            let rect = image_rect(bounds, Follow { zoom: 1.0, offset: Vec2::new(pan, 0.) });
            assert!(rect[0] >= last_x - 1e-5 && rect[0] <= bounds[0] + 1e-2, "monotonic bounded pan at {pan}");
            last_x = rect[0];
        }
    }

    // `Follow::between` + `compose_view` stays invariant across dock/inset refits.
    let origin = Vec2::new(0., 38.);
    let centre = Vec2::new(720., 440.);
    let nav = (0.72, [95., -48.]);
    let base = Follow::between((1.0, 0., 0.), compose_view(nav.0, nav.1, (1.0, 0., 0.)), origin);
    for fit in [(0.82, 180., 20.), (1.15, -40., 60.), (0.55, 320., -10.)] {
        let f = Follow::between(fit, compose_view(nav.0, nav.1, fit), origin);
        assert!((f.zoom - base.zoom).abs() < 1e-6);
        assert!((f.lateral(centre) - base.lateral(centre)).length() < 1e-3);
    }

    // `canvas_sheet_to_screen` pan + zoom round-trip.
    let captured = (0.8, 120., 40.);
    let current = (1.6, -80., 110.);
    let map = canvas_sheet_to_screen(captured, current, LANDSCAPE);
    let p = sheet_point(map, [0.5, 0.25], NEAR).unwrap();
    // Captured pixel (800, 250) -> canvas ((800-120)/0.8, (250-40)/0.8) = (850, 262.5) -> current (-80+1360, 110+420).
    assert!(close_2d(p, [1280., 530.], 1e-2), "canvas map mismatch: {p:?}");
}

#[test]
fn extreme_navigation_stays_finite_monotonic_bounded_and_covered() {
    // Monotonicity and asymptotic bounds across extreme zooms.
    let min_world = 1. / (1. + REACH.back);
    let max_world = 1. / (1. - REACH.forward);
    let min_img = 1. / (1. + IMAGE_REACH.back);
    let max_img = 1. / (1. - IMAGE_REACH.forward);

    let zoom_sweep = [
        0.0_f32,
        f32::MIN_POSITIVE,
        1e-9,
        1e-4,
        0.01,
        0.1,
        0.5,
        1.0,
        1.5,
        4.0,
        50.0,
        1e5,
        1e6,
        f32::MAX,
    ];
    let centre = Vec2::new(640., 400.);
    let mut prev_w = 0.0_f32;
    let mut prev_i = 0.0_f32;
    for z in zoom_sweep {
        let bw = bounded_zoom(z, REACH);
        let bi = bounded_zoom(z, IMAGE_REACH);
        assert!(bw.is_finite() && bw >= min_world * (1. - 1e-5) && bw <= max_world * (1. + 1e-5), "{z}: {bw}");
        assert!(bi.is_finite() && bi >= min_img * (1. - 1e-5) && bi <= max_img * (1. + 1e-5), "{z}: {bi}");
        assert!(bw >= prev_w - 1e-6 && bi >= prev_i - 1e-6, "non-monotonic at {z}");
        prev_w = bw;
        prev_i = bi;

        // `follow_eye` stays finite and within Z and lateral reach bounds even when the pane map overflows.
        let follow = Follow { zoom: z, offset: Vec2::ZERO };
        let eye = follow_eye(
            Vec3::ZERO,
            Vec3::NEG_Z,
            Vec3::Y,
            DISTANCE,
            0.5,
            800.,
            centre,
            follow,
            REACH,
        );
        assert!(eye.is_finite(), "non-finite eye at zoom {z}");
        let wall_depth = DISTANCE + eye.z; // wall is at z = -DISTANCE
        assert!(
            wall_depth >= DISTANCE * (1. - REACH.forward) - 1e-3
                && wall_depth <= DISTANCE * (1. + REACH.back) + 1e-3,
            "wall depth {wall_depth} left reach bounds at zoom {z}"
        );
        let lateral = eye.x.hypot(eye.y);
        assert!(
            lateral <= REACH.side * DISTANCE / bw.min(1.) + 1e-3,
            "lateral travel {lateral} exceeded REACH.side at zoom {z}"
        );
    }

    // Degenerate camera inputs (parallel up/forward, tiny distance/height/tan) stay finite.
    let degen = follow_eye(
        Vec3::new(1., 2., 3.),
        Vec3::Y,
        Vec3::Y,
        0.0,
        0.0,
        0.0,
        Vec2::ZERO,
        Follow { zoom: 0.0, offset: Vec2::new(1e4, -1e4) },
        REACH,
    );
    assert!(degen.is_finite(), "degenerate follow_eye produced non-finite {degen:?}");

    // `image_rect` ALWAYS covers `bounds` across extreme zooms, pans, and landscape/portrait/offset bounds.
    let bound_sets = [
        [0., 40., 1920., 1080.],
        [0., 60., 390., 844.],
        [240., 44., 1100., 700.],
    ];
    for bounds in bound_sets {
        for zoom in [0.0_f32, 1e-6, 0.02, 0.3, 1.0, 2.5, 1e4] {
            for pan in [-1e5_f32, -5000., -200., 0., 200., 5000., 1e5] {
                let follow = Follow { zoom, offset: Vec2::new(pan, -pan * 0.75) };
                let rect = image_rect(bounds, follow);
                let [x, y, w, h] = rect;
                assert!(
                    x.is_finite() && y.is_finite() && w.is_finite() && h.is_finite() && w > 0. && h > 0.,
                    "non-finite image_rect for {bounds:?} z={zoom} pan={pan}"
                );
                assert!(
                    x <= bounds[0] + 1e-2 && y <= bounds[1] + 1e-2,
                    "exposed top-left edge: rect={rect:?} bounds={bounds:?} z={zoom} pan={pan}"
                );
                assert!(
                    x + w >= bounds[0] + bounds[2] - 1e-2 && y + h >= bounds[1] + bounds[3] - 1e-2,
                    "exposed bottom-right edge: rect={rect:?} bounds={bounds:?} z={zoom} pan={pan}"
                );
            }
        }
    }

    // `Rebind::new` rejects invalid/non-finite parameters and areas.
    let ok = authored_frame(Vec3::ZERO, Vec3::NEG_Z, Vec3::Y);
    let pieces = piece_camera(PORTRAIT);
    let full = [0., 0., PORTRAIT[0], PORTRAIT[1]];
    assert!(Rebind::new(pieces, ok, full, ok, full, 0.0).is_none());
    assert!(Rebind::new(pieces, ok, full, ok, full, -2.0).is_none());
    assert!(Rebind::new(pieces, ok, full, ok, full, f32::INFINITY).is_none());
    assert!(Rebind::new(PieceCamera { distance: 0.0, ..pieces }, ok, full, ok, full, DISTANCE).is_none());
    assert!(Rebind::new(PieceCamera { focal: 0.0, ..pieces }, ok, full, ok, full, DISTANCE).is_none());
    let zero_rect = Frame { rect: [0., 0., 0., 0.], ..ok };
    assert!(Rebind::new(pieces, zero_rect, full, ok, full, DISTANCE).is_none());
    assert!(Rebind::new(pieces, ok, [0., 0., 0., PORTRAIT[1]], ok, full, DISTANCE).is_none());
    assert!(Rebind::new(pieces, ok, full, ok, [0., 0., PORTRAIT[0], 0.], DISTANCE).is_none());
    assert!(Rebind::new(pieces, ok, [f32::NAN, 0., PORTRAIT[0], PORTRAIT[1]], ok, full, DISTANCE).is_none());
}

#[test]
fn interrupted_switches_and_fits_stay_continuous_and_return_to_rest() {
    // 1. SwitchDolly: forward -> interrupted by backward -> interrupted by travelling flight -> rest.
    let mut dolly = SwitchDolly::default();
    let mid_fwd = dolly.sample(Some((1, 0.45, 1.0)), false, 0.1);
    assert!(mid_fwd > 1.0 && dolly.moving());
    // Interrupting switch starts at waiting phase 0 with exact continuity.
    let handoff = dolly.sample(Some((2, 0.0, -1.0)), false, 0.12);
    assert!((handoff - mid_fwd).abs() < 1e-6, "interrupt jumped: {mid_fwd} -> {handoff}");
    let mid_back = dolly.sample(Some((2, 0.35, -1.0)), false, 0.25);
    // Interrupt with a world-travelling switch (adds no new bump, eases back smoothly).
    let travel_start = dolly.sample(Some((3, 0.0, 1.0)), true, 0.26);
    assert!((travel_start - mid_back).abs() < 1e-6, "travelling interrupt jumped");
    let mut prev_oct = travel_start.log2().abs();
    for step in 1..=20 {
        let phase = step as f32 / 20.0;
        let oct = dolly.sample(Some((3, phase, 1.0)), true, 0.26 + phase as f64 * 0.4).log2().abs();
        assert!(oct <= prev_oct + 1e-6, "travelling ease must return monotonically to 0");
        prev_oct = oct;
    }
    assert!((dolly.sample(Some((3, 1.0, 1.0)), true, 0.7) - 1.0).abs() < 1e-6);

    // 2. SwitchDolly: dropped mid-flight -> partially released -> re-interrupted -> settled.
    let mut dolly2 = SwitchDolly::default();
    let peak = dolly2.sample(Some((10, 0.5, 1.0)), false, 1.0);
    assert!((peak.log2() - DOLLY_OCTAVES).abs() < 1e-6);
    let drop_start = dolly2.sample(None, false, 1.05);
    assert!((drop_start - peak).abs() < 1e-6, "drop must not jump");
    let mid_release = dolly2.sample(None, false, 1.05 + DOLLY_RELEASE * 0.4);
    assert!(mid_release > 1.0 && mid_release < peak);
    // Re-interrupt mid-release with a new switch.
    let reenter = dolly2.sample(Some((11, 0.0, -1.0)), false, 1.05 + DOLLY_RELEASE * 0.42);
    assert!((reenter - mid_release).abs() < 1e-6, "re-entering during release jumped");
    assert_eq!(dolly2.sample(Some((11, 1.0, -1.0)), false, 2.0), 1.0);
    assert_eq!(dolly2.sample(None, false, 2.1), 1.0);
    assert!(!dolly2.moving());

    // 3. FollowBlend: interrupted fit chain never jumps and lands exactly at REST.
    let mut blend: FollowBlend<u32> = FollowBlend::default();
    let overview = Follow { zoom: 0.45, offset: Vec2::new(260., 140.) };
    let focused = Follow { zoom: 1.35, offset: Vec2::new(-110., -60.) };
    assert_eq!(blend.sample(None, overview), overview);
    let mid_fit = blend.sample(Some((1, 0.35)), Follow::REST);
    // Second fit interrupts mid-way toward `focused`.
    let interrupt_fit = blend.sample(Some((2, 0.0)), focused);
    assert!((interrupt_fit.zoom - mid_fit.zoom).abs() < 1e-6);
    assert!((interrupt_fit.offset - mid_fit.offset).length() < 1e-4);
    let at_focused = blend.sample(Some((2, 1.0)), focused);
    assert!((at_focused.zoom - focused.zoom).abs() < 1e-5);
    assert!((at_focused.offset - focused.offset).length() < 1e-4);
    // Third fit returns to REST.
    let back_start = blend.sample(Some((3, 0.0)), Follow::REST);
    assert!((back_start.zoom - focused.zoom).abs() < 1e-5);
    assert_eq!(blend.sample(Some((3, 1.0)), Follow::REST), Follow::REST);
    assert_eq!(blend.sample(None, Follow::REST), Follow::REST);

    // 4. Portrait interrupted 3D CameraMotion flight: continuous sheet projection & Rebind parity.
    let aspect = PORTRAIT[0] / PORTRAIT[1];
    let rest = authored_frame(Vec3::ZERO, Vec3::NEG_Z, Vec3::Y);
    let wall = Wall::resting(rest, DISTANCE, aspect);
    let target_a = authored_frame(Vec3::new(1.2, 0.4, 0.6), Vec3::new(-0.25, -0.1, -1.0), Vec3::Y);
    let target_b = authored_frame(Vec3::new(-0.9, -0.3, 1.1), Vec3::new(0.15, 0.1, -1.0), Vec3::Y);
    let pieces = piece_camera(PORTRAIT);
    let full = [0., 0., PORTRAIT[0], PORTRAIT[1]];
    let mut motion = CameraMotion::new(rest);
    motion.retarget(target_a, 1.4, &[]);

    let sample_centre = |f: Frame| {
        let map = sheet_to_screen(wall, f, PORTRAIT).expect("flight frame map");
        let pt = sheet_point(map, [0.5, 0.5], NEAR).expect("centre ahead");
        let rebind = Rebind::new(pieces, rest, full, f, full, DISTANCE).expect("flight rebind");
        let rp = piece_to_screen(pieces, rebind.point(piece_point_at(pieces, [PORTRAIT[0] * 0.5, PORTRAIT[1] * 0.5])))
            .expect("rebound centre ahead");
        assert!(close_2d(pt, rp, 0.1), "rebind diverged from sheet_to_screen: {pt:?} vs {rp:?}");
        pt
    };

    let mut last = sample_centre(motion.frame());
    for step in 0..160 {
        if step == 40 {
            motion.retarget(target_b, 1.2, &[]);
        }
        let now = motion.advance(1. / 60.);
        let cur = sample_centre(now);
        assert!(
            (cur[0] - last[0]).hypot(cur[1] - last[1]) < 35.,
            "portrait interrupted flight jumped at step {step}: {last:?} -> {cur:?}"
        );
        let outline = visible_outline(wall, now, PORTRAIT, NEAR);
        assert!(outline.len() >= 3);
        for p in &outline {
            assert!(p[0] >= -1e-2 && p[0] <= PORTRAIT[0] + 1e-2 && p[1] >= -1e-2 && p[1] <= PORTRAIT[1] + 1e-2);
        }
        last = cur;
    }
    assert!(!motion.moving(), "interrupted flight must settle at target_b");
}

#[test]
fn rebind_and_window_warp_match_for_off_center_frustum_and_inset_areas() {
    let half = 30f32.to_radians().tan();
    // Dock-shifted asymmetric frustum (`centre_x = +0.15`, `centre_y = -0.10`) drawn into inset areas.
    let reference = Frame {
        transform: Pose::from_translation(Vec3::ZERO).looking_to(Vec3::NEG_Z, Vec3::Y),
        rect: [-half + 0.15, -half - 0.10, 2. * half, 2. * half],
    };
    let current = authored_frame(Vec3::new(0.4, -0.2, -0.5), Vec3::new(-0.15, 0.05, -1.0), Vec3::Y);
    let pieces = piece_camera(LANDSCAPE);

    for (ref_area, cur_area) in [
        ([0., 0., LANDSCAPE[0], LANDSCAPE[1]], [0., 0., LANDSCAPE[0], LANDSCAPE[1]]),
        ([120., 44., 1280., 800.], [200., 60., 1200., 760.]),
    ] {
        let wall = Wall::resting(reference, DISTANCE, ref_area[2] / ref_area[3]);
        let warp = window_warp(wall, current, ref_area, cur_area).expect("window_warp");
        let rebind = Rebind::new(pieces, reference, ref_area, current, cur_area, DISTANCE).expect("rebind");
        for [u, v] in [[0.1, 0.15], [0.5, 0.5], [0.85, 0.8]] {
            let captured_px = [ref_area[0] + u * ref_area[2], ref_area[1] + v * ref_area[3]];
            let got = piece_to_screen(pieces, rebind.point(piece_point_at(pieces, captured_px)))
                .expect("rebound point ahead");
            let want = sheet_point(warp, captured_px, NEAR).expect("warped point ahead");
            assert!(
                close_2d(got, want, 0.1),
                "areas {ref_area:?}->{cur_area:?} uv=({u:?},{v:?}): rebind={got:?} vs warp={want:?}"
            );
        }
        let outline = window_outline(wall, current, cur_area, NEAR);
        assert!(outline.len() >= 3, "window_outline must stay visible");
        for p in &outline {
            assert!(
                p[0] >= cur_area[0] - 1e-2
                    && p[0] <= cur_area[0] + cur_area[2] + 1e-2
                    && p[1] >= cur_area[1] - 1e-2
                    && p[1] <= cur_area[1] + cur_area[3] + 1e-2,
                "window_outline vertex {p:?} left area {cur_area:?}"
            );
        }
    }
}

// ---------------------------------------------------------------------------
// Regression tests for grazing high-res sheets and bounded lateral travel past REACH.
// ---------------------------------------------------------------------------

#[test]
fn sheet_to_screen_accepts_visible_grazing_wall_on_high_res_viewport() {
    let viewport = [2560., 1440.];
    let rest = authored_frame(Vec3::ZERO, Vec3::NEG_Z, Vec3::Y);
    let wall = Wall::resting(rest, DISTANCE, viewport[0] / viewport[1]);
    // 0.5° off the wall's plane: view-space |det|/vol is ~7.3e-3 (730x above 1e-5) and outline is visible.
    let d_plane = 12.0 * 0.5f32.to_radians().tan();
    let eye = Vec3::new(12.0, 0.0, -DISTANCE + d_plane);
    let camera = authored_frame(eye, wall.centre - eye, Vec3::Y);
    assert!(
        visible_outline(wall, camera, viewport, NEAR).len() >= 3,
        "wall is clearly visible in viewport"
    );
    assert!(
        sheet_to_screen(wall, camera, viewport).is_some(),
        "visible non-edge-on wall must not be rejected by view-space determinant guard"
    );
}

#[test]
fn follow_eye_bounds_lateral_overshoot_past_reach_knee() {
    let centre = Vec2::new(640., 400.);
    // Deep zoom-out about the origin (0, 0) keeps its pivot within the visible span.
    let follow = Follow { zoom: 0.05, offset: Vec2::ZERO };
    let eye = follow_eye(Vec3::ZERO, Vec3::NEG_Z, Vec3::Y, DISTANCE, 0.45, 800., centre, follow, REACH);
    let lateral_world = eye.x.hypot(eye.y);
    assert!(
        lateral_world <= REACH.side * DISTANCE / follow.zoom + 1e-3,
        "deep zoom-out flew camera {lateral_world} world units sideways (distance={DISTANCE})"
    );

    // Long pure pan is smoothly capped by REACH.side * distance.
    let pan = Follow { zoom: 1.0, offset: Vec2::new(1e5, -1e5) };
    let panned = follow_eye(Vec3::ZERO, Vec3::NEG_Z, Vec3::Y, DISTANCE, 0.45, 800., centre, pan, REACH);
    let pan_lateral = panned.x.hypot(panned.y);
    assert!(
        panned.is_finite() && pan_lateral <= REACH.side * DISTANCE + 1e-3,
        "long pan flew camera {pan_lateral} world units sideways (limit={})",
        REACH.side * DISTANCE
    );
}
