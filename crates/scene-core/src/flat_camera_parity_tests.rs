//! Flat 3D and Flat 2D adaptive camera parity: what GPUI displays must match
//! Godot's one-frame camera, landmark by landmark, while easing, at rest, and
//! across manual navigation takeover and resume.
//!
//! `Godot` mirrors `TerminalWorld.gd` (`_camera_fx_frame`,
//! `_contain_adaptive_camera_frame`) and `WorkspaceView.gd`
//! (`_take_over_adaptive_navigation`). `Gpui` forwards directly to the shared
//! [`FlatAdaptiveProjection`] used by GPUI's `advance_typing` and `framing`.
use crate::{
    Pose,
    adaptive_projection::{
        AdaptiveProjection, Flat3dTarget, FlatAdaptiveProjection, FlatCanvasPose,
    },
    camera_motion::Frame,
    sheet_projection::{
        Sheet, flat_base_frame, lean_frame_shifted, ray_offset, wall_point, window_fraction,
    },
    typing_camera::{adaptive_fit, contain_adaptive_sheet, contain_canvas, frame_sheet},
};
use glam::{Vec2, Vec3};

const DT: f32 = 1. / 60.;
const NEAR: f32 = 0.05; // GPUI flat_world::NEAR; Godot cam.near
const IN: f32 = 10.;
const OUT: f32 = 1.5;
const TOL: f32 = 0.02; // window px

/// The typing destination both frontends receive (adaptive_fit + framing_tilt).
#[derive(Clone, Copy)]
pub struct Goal {
    pub center: Vec2,
    pub zoom: f32,
    pub tilt: Vec2,
    pub content: [f32; 4],
    pub visible: [f32; 4], // normalized, top-left origin
}

/// What the GPUI camera must expose to be compared.
pub trait Shown {
    /// One frame. `None` means idle: ease back to rest or navigation.
    fn step(&mut self, size: Vec2, dock: Vec2, goal: Option<Goal>, dt: f32);
    /// Window px where a sheet point is displayed: 2D canvas transform, then the wall frame.
    fn window_point(&self, size: Vec2, dock: Vec2, sheet: Vec2) -> Vec2;
    /// Manual pan/zoom adopts the displayed framing (framing.rs pan_by / drag_pan).
    fn take_over(&mut self, size: Vec2, dock: Vec2);
    /// Typing resumes after a takeover.
    fn resume(&mut self);
}

struct Gpui {
    proj: FlatAdaptiveProjection,
    nav_scale: f32,
    nav_offset: Vec2,
    pose: FlatCanvasPose,
}

impl Default for Gpui {
    fn default() -> Self {
        Self {
            proj: FlatAdaptiveProjection::default(),
            nav_scale: 1.0,
            nav_offset: Vec2::ZERO,
            pose: FlatCanvasPose::default(),
        }
    }
}

impl Shown for Gpui {
    fn step(&mut self, size: Vec2, dock: Vec2, goal: Option<Goal>, dt: f32) {
        let points: Vec<Vec3> = goal
            .map(|g| grid(g.content).map(|p| wall_point(size, p)).collect())
            .unwrap_or_default();
        let target = goal.map(|g| Flat3dTarget {
            center: g.center,
            zoom: g.zoom,
            tilt: g.tilt,
            content_points: &points,
            visible: g.visible,
            near: NEAR,
        });
        self.pose = self.proj.project_3d(
            size,
            dock,
            self.nav_scale,
            self.nav_offset,
            target,
            dt,
            IN,
            OUT,
            None,
        );
    }

    fn window_point(&self, size: Vec2, dock: Vec2, sheet: Vec2) -> Vec2 {
        let scale = self.nav_scale * self.pose.zoom;
        let offset = self.nav_offset * self.pose.zoom + self.pose.offset;
        let frame = self
            .proj
            .wall_frame(size, dock)
            .unwrap_or_else(|| lean_frame_shifted(size, self.pose.tilt, dock));
        screen(frame, size, sheet * scale + offset)
    }

    fn take_over(&mut self, size: Vec2, dock: Vec2) {
        let (scale, offset) = self
            .proj
            .takeover_navigation(size, dock)
            .unwrap_or_else(|| {
                (
                    self.nav_scale * self.pose.zoom,
                    self.nav_offset * self.pose.zoom + self.pose.offset,
                )
            });
        self.nav_scale = scale;
        self.nav_offset = offset;
        self.proj.take_over_navigation();
        self.pose = FlatCanvasPose::default();
    }

    fn resume(&mut self) {
        self.proj.resume();
    }
}

fn gpui() -> impl Shown {
    Gpui::default()
}

/// Godot's displayed frame. Base = flat wall camera, Main = whole sheet, focus = sheet center.
#[derive(Default)]
struct Godot {
    proj: AdaptiveProjection,
    nav: Option<(f32, Vec2)>,
    shown: Option<Frame>,
}
impl Godot {
    fn reference(&self, size: Vec2, dock: Vec2) -> Frame {
        let base = flat_base_frame(size, dock);
        let s = Sheet::flat(size);
        self.nav.map_or(base, |(z, c)| {
            frame_sheet(base, z, (c - size * 0.5) / size * 2., Vec2::ZERO, Vec3::ZERO, s.u, s.v)
        })
    }
    fn frame(&self, size: Vec2, dock: Vec2) -> Frame {
        self.shown.unwrap_or_else(|| self.reference(size, dock))
    }
}
impl Shown for Godot {
    fn step(&mut self, size: Vec2, dock: Vec2, goal: Option<Goal>, dt: f32) {
        let (base, s, reference) = (flat_base_frame(size, dock), Sheet::flat(size), self.reference(size, dock));
        let fitted = goal.map_or(reference, |g| {
            let pan = (g.center / size - Vec2::splat(0.5)) * 2.;
            let points: Vec<Vec3> = grid(g.content).map(|p| wall_point(size, p)).collect();
            contain_adaptive_sheet(base, g.zoom, pan, g.tilt, Vec3::ZERO, s.u, s.v, &points, g.visible, NEAR).frame
        });
        self.proj.target(reference, fitted, Vec3::ZERO);
        self.proj.advance(dt, IN, OUT);
        self.shown = Some(self.proj.apply(reference, Vec3::ZERO));
    }
    fn window_point(&self, size: Vec2, dock: Vec2, sheet: Vec2) -> Vec2 {
        screen(self.frame(size, dock), size, sheet)
    }
    fn take_over(&mut self, size: Vec2, dock: Vec2) {
        let (mid, span) = (size * 0.5, Vec2::new(0., 32.));
        let shown = self.frame(size, dock);
        let anchor = canvas_at(shown, size, mid);
        let extent = |f: Frame| screen(f, size, anchor + span).distance(screen(f, size, anchor - span));
        let before = extent(shown);
        self.proj.take_over_navigation();
        let (zoom, center) = self.nav.unwrap_or((1., mid));
        self.nav = Some((zoom * before / extent(self.reference(size, dock)), center));
        let (zoom, center) = self.nav.unwrap();
        self.nav = Some((zoom, center + anchor - canvas_at(self.reference(size, dock), size, mid)));
        self.shown = None;
    }
    fn resume(&mut self) {
        self.proj.resume();
    }
}

fn grid(r: [f32; 4]) -> impl Iterator<Item = Vec2> {
    (0..81).map(move |i| Vec2::new(r[0], r[1]) + Vec2::new(r[2], r[3]) * Vec2::new((i % 9) as f32, (i / 9) as f32) / 8.)
}
fn screen(frame: Frame, size: Vec2, sheet: Vec2) -> Vec2 {
    let q = frame.transform.rotation;
    let rel = wall_point(size, sheet) - frame.transform.translation;
    let camera = Vec3::new(rel.dot(q * Vec3::X), rel.dot(q * Vec3::Y), -rel.dot(q * Vec3::Z));
    window_fraction(frame.rect, camera, NEAR).map_or(Vec2::NAN, |f| f * size)
}
fn canvas_at(frame: Frame, size: Vec2, window: Vec2) -> Vec2 {
    let ray = frame.transform.rotation * ray_offset(frame.rect, window / size).extend(-1.);
    Sheet::flat(size).intersect(frame.transform.translation, ray).unwrap() * size
}
fn goal(size: Vec2, visible: [f32; 4], content: [f32; 4], tilt: Vec2) -> Goal {
    let px = [visible[0] * size.x, visible[1] * size.y, visible[2] * size.x, visible[3] * size.y];
    let (center, zoom) = adaptive_fit(size, px, content, Vec2::new(9., 18.), 3.);
    Goal { center, zoom, tilt, content, visible }
}

const WIDE: Vec2 = Vec2::new(1600., 900.);
const TALL: Vec2 = Vec2::new(900., 1100.);
const FULL: [f32; 4] = [0., 0., 1., 1.];
const DOCKED: [f32; 4] = [0.2, 0.05, 0.78, 0.83];
const SHIFT: Vec2 = Vec2::new(0.18, -0.21);
const LEAN: Vec2 = Vec2::new(0.07, -0.05); // about 4 degrees

/// Largest landmark distance (window px) between the two cameras this frame.
fn gap(a: &impl Shown, b: &impl Shown, size: Vec2, dock: Vec2, content: [f32; 4]) -> f32 {
    let window = (0..25).map(|i| Vec2::new((i % 5) as f32, (i / 5) as f32) / 4. * size);
    window.chain(grid(content).step_by(4))
        .map(|p| a.window_point(size, dock, p).distance(b.window_point(size, dock, p)))
        .fold(0., |m, d| if d.is_nan() { f32::INFINITY } else { m.max(d) })
}

/// Type for `typing` frames, then idle as long; returns the worst gap and its frame.
fn run(size: Vec2, dock: Vec2, g: Goal, typing: usize, takeover: Option<usize>) -> (f32, usize) {
    let (mut godot, mut gpui) = (Godot::default(), gpui());
    let mut worst = (0f32, 0);
    let frames = if takeover.is_some() { 4 * typing } else { 2 * typing };
    for f in 0..frames {
        let phase = f / typing; // 0 type, 1 idle, 2 resume, 3 idle
        if f == 2 * typing {
            godot.resume();
            gpui.resume();
        }
        let goal = (phase % 2 == 0).then_some(g);
        godot.step(size, dock, goal, DT);
        gpui.step(size, dock, goal, DT);
        let d = gap(&godot, &gpui, size, dock, g.content);
        if d > worst.0 { worst = (d, f); }
        if Some(f) == takeover {
            godot.take_over(size, dock);
            gpui.take_over(size, dock);
            let d = gap(&godot, &gpui, size, dock, g.content);
            assert!(d <= TOL, "takeover handoff differs by {d} px");
        }
    }
    worst
}

#[test]
fn godot_drops_lean_before_widening_for_wide_docked_content() {
    // Wide docked content: Godot keeps zoom 1, drops lean to 0, then widens.
    // A canvas pre-pass (`contain_canvas`) would instead shrink zoom to 0.891 and keep lean.
    let g = goal(WIDE, DOCKED, [100., 300., 1400., 300.], -LEAN);
    let (base, s) = (flat_base_frame(WIDE, Vec2::ZERO), Sheet::flat(WIDE));
    let pan = (g.center / WIDE - Vec2::splat(0.5)) * 2.;
    let points: Vec<Vec3> = grid(g.content).map(|p| wall_point(WIDE, p)).collect();
    let godot = contain_adaptive_sheet(base, g.zoom, pan, g.tilt, Vec3::ZERO, s.u, s.v, &points, g.visible, NEAR);
    let flat = frame_sheet(base, g.zoom, pan, Vec2::ZERO, Vec3::ZERO, s.u, s.v);
    assert_eq!((g.zoom, godot.tilt_weight), (1., 0.));
    assert!((godot.frame.rect[2] / flat.rect[2] - 1.1218).abs() < 1e-3);
    assert!((contain_canvas(WIDE, g.visible, g.content, g.center, g.zoom).1 - 0.8914).abs() < 1e-3);
    let (d, f) = run(WIDE, Vec2::ZERO, g, 360, None);
    assert!(d <= TOL, "wide docked lean: {d} px at frame {f}");
}

#[test]
fn leaning_with_dock_shift_matches_godot_while_easing_and_at_rest() {
    for (name, size, visible, content) in [
        ("mid full", WIDE, FULL, [600., 350., 400., 200.]),
        ("corner docked", WIDE, DOCKED, [1150., 650., 380., 200.]),
        ("tall corner docked", TALL, DOCKED, [500., 800., 300., 200.]),
    ] {
        let (d, f) = run(size, SHIFT, goal(size, visible, content, LEAN), 360, None);
        assert!(d <= TOL, "{name}: {d} px at frame {f}");
    }
}

#[test]
fn takeover_while_leaning_hands_over_godots_framing_and_resumes_alike() {
    let g = goal(WIDE, DOCKED, [1150., 650., 380., 200.], LEAN);
    let (d, f) = run(WIDE, SHIFT, g, 90, Some(45));
    assert!(d <= TOL, "takeover: {d} px at frame {f}");
}

#[test]
fn untilted_flat_3d_matches_godot_and_uses_crisp_2d_canvas_without_wall_warp() {
    for (name, size, dock, visible, content) in [
        ("mid full", WIDE, Vec2::ZERO, FULL, [600., 350., 400., 200.]),
        ("corner docked+shift", WIDE, SHIFT, DOCKED, [1150., 650., 380., 200.]),
    ] {
        let g = goal(size, visible, content, Vec2::ZERO);
        let (d, f) = run(size, dock, g, 360, None);
        assert!(d <= TOL, "untilted {name}: {d} px at frame {f}");
    }

    // Verify GPUI's 2D canvas carries the full magnification and `wall_frame` stays `None`.
    let g = goal(WIDE, DOCKED, [1150., 650., 380., 200.], Vec2::ZERO);
    let mut gpui = Gpui::default();
    for _ in 0..120 {
        gpui.step(WIDE, SHIFT, Some(g), DT);
    }
    assert!(gpui.pose.zoom > 1.05, "2D canvas must carry zoom for crisp text");
    assert!(gpui.proj.wall_frame(WIDE, SHIFT).is_none());
}

#[test]
fn flat_2d_canvas_matches_godot_flat_2d_world() {
    let canvas_frame = |center: Vec2| Frame {
        transform: Pose::from_translation(Vec3::new(center.x, center.y, 1.0)).looking_to(-Vec3::Z, Vec3::Y),
        rect: [-0.5, -0.5, 1.0, 1.0],
    };
    for (name, size, visible, content) in [
        ("2d mid full", WIDE, FULL, [600., 350., 400., 200.]),
        ("2d corner docked", WIDE, DOCKED, [1150., 650., 380., 200.]),
        ("2d wide docked", WIDE, DOCKED, [100., 300., 1400., 300.]),
        ("2d tall corner docked", TALL, DOCKED, [500., 800., 300., 200.]),
    ] {
        let g = goal(size, visible, content, Vec2::ZERO);
        let (mut godot, mut gpui) = (AdaptiveProjection::default(), FlatAdaptiveProjection::default());
        let reference = canvas_frame(size * 0.5);
        let marks: Vec<Vec2> = (0..25)
            .map(|i| Vec2::new((i % 5) as f32, (i / 5) as f32) / 4. * size)
            .chain(grid(content).step_by(4))
            .collect();
        let mut worst = 0f32;
        for f in 0..720 {
            let typing = f < 360;
            let mut target = reference;
            let (z, o) = if typing {
                let (c, z) = contain_canvas(size, visible, content, g.center, g.zoom);
                target = canvas_frame(c);
                target.rect = reference.rect.map(|v| v / z);
                (z, size * 0.5 - c * z)
            } else {
                (1.0, Vec2::ZERO)
            };
            godot.target(reference, target, Vec3::ZERO);
            godot.advance(DT, IN, OUT);
            let gf = godot.apply(reference, Vec3::ZERO);
            let eye = gf.transform.translation;
            let gz = 1.0 / (gf.rect[2] * eye.z.max(1e-4));
            let go = size * 0.5 - Vec2::new(eye.x, eye.y) * gz;

            let pose = gpui.project_2d(size, z, o, DT, IN, OUT);
            assert!(gpui.wall_frame(size, Vec2::ZERO).is_none());
            for m in &marks {
                worst = worst.max((*m * gz + go).distance(*m * pose.zoom + pose.offset));
            }
        }
        assert!(worst <= TOL, "{name}: {worst} px");
    }
}
