//! Flat-world incandescent particles. Integrate the same 120 Hz substeps as TerminalParticles2D.
use super::*;

/// Flat 3D lens parameters for per-particle depth-of-field
/// blur.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Lens {
    pub focus_depth: f32,
    pub blur_radius: f32,
    pub world_per_px: f32,
}

/// Pack 12-bit quantized seed (`[0, 4095/4096]`) and 6-bit-fractional blur
/// (`[0, 16]`) into one f32 so `Instance` stays 48 bytes (`3 × vec4<f32>`).
pub(super) fn pack_seed_blur(seed: f32, blur: f32) -> f32 {
    let seed_q = (seed.clamp(0., 1.) * 4095.).round() / 4096.;
    let blur_q = (blur.clamp(0., 16.) * 64.).round();
    blur_q + seed_q
}

pub(super) fn unpack_blur(packed: f32) -> f32 {
    packed.floor().max(0.) / 64.
}

#[derive(Clone, Copy)]
#[repr(C)]
pub(super) struct Instance {
    pub position_velocity: [f32; 4],
    pub size_age_seed_unit: [f32; 4],
    pub tint: [f32; 4],
}
impl Instance {
    /// From pane coordinates to the world canvas.
    pub(super) fn project(&mut self, origin: [f32; 2], zoom: f32) {
        for axis in 0..2 {
            self.position_velocity[axis] = origin[axis] + self.position_velocity[axis] * zoom;
        }
        self.size_age_seed_unit[3] *= zoom;
    }
}
pub(super) struct Ember {
    updated: Instant,
    position: [f32; 2],
    /// Out-of-plane depth offset from the wall in world-local logical
    /// pixels.
    z: f32,
    velocity: [f32; 3],
    age: f32,
    life: f32,
    distance: f32,
    size: f32,
    seed: f32,
    spin: f32,
    angle: f32,
    unit: f32,
    hue: f32,
    brightness: f32,
    tint: Rgba,
    /// The key's burst, whose rendered glyph recolors it (ParticleTints).
    source: Option<u64>,
}
impl Ember {
    pub(super) fn new(
        now: Instant,
        source: [f32; 2],
        tint_source: Option<u64>,
        unit: f32,
        scale: f32,
        tint: Rgba,
        mut random: impl FnMut() -> f32,
    ) -> Self {
        let direction = (20. + 140. * random()).to_radians();
        let speed = 200. + 520. * random();
        let seed = random().min(0.999999);
        let spin = (2. * seed - 1.) * std::f32::consts::TAU;
        Self {
            updated: now,
            position: source.map(|v| v + (4. * random() - 2.) * unit),
            z: 0.,
            velocity: [
                speed * direction.cos(),
                -speed * direction.sin(),
                -speed * (0.12 + 0.20 * seed),
            ],
            age: 0.,
            distance: 0.,
            life: 0.3 + 0.65 * random(),
            size: (1.3 + 1.3 * random()) * scale,
            seed,
            spin,
            angle: random() * std::f32::consts::TAU,
            unit,
            hue: ((random() + random() + random() - 1.5) * 20.).to_radians(),
            brightness: 0.9 + 0.18 * random(),
            tint,
            source: tint_source,
        }
    }
    pub(super) fn tint_source(&self) -> Option<u64> {
        self.source
    }
    pub(super) fn retint(&mut self, tint: Rgba) {
        self.tint = tint;
    }
    pub(super) fn advance(&mut self, now: Instant, lens: Option<Lens>, zoom: f32) -> Option<Instance> {
        let mut remaining = now.duration_since(self.updated).as_secs_f32().min(0.25);
        self.updated = now;
        while remaining > 0. {
            let dt = remaining.min(1. / 120.);
            remaining -= dt;
            self.age += dt;
            if self.age >= self.life {
                return None;
            }
            self.velocity[1] += 900. * dt;
            for v in &mut self.velocity {
                *v *= 1. - 0.8 * dt;
            }
            self.position[0] += self.velocity[0] * self.unit * dt;
            self.position[1] += self.velocity[1] * self.unit * dt;
            self.z += self.velocity[2] * self.unit * dt;
            self.distance += self.velocity.iter().map(|v| v * v).sum::<f32>().sqrt() * dt;
            self.angle += self.spin * dt;
        }
        let age = self.age / self.life;
        let heat = (age * (1.35 - 0.5 * (self.life - 0.3) / 0.65)).clamp(0., 1.);
        let flash = (1. - heat / 0.12).max(0.) * 0.1;
        let k = ((heat - 0.25) / 0.75).max(0.);
        let dim = 1. - 0.55 * k * k * (3. - 2. * k);
        let rgb = [self.tint.r, self.tint.g, self.tint.b];
        let (sin, cos) = self.hue.sin_cos();
        let mean = rgb.iter().sum::<f32>() / 3.;
        let mut tint = [0.; 4];
        for i in 0..3 {
            let cross = (rgb[(i + 2) % 3] - rgb[(i + 1) % 3]) / 3f32.sqrt();
            let varied =
                ((rgb[i] * cos + cross * sin + mean * (1. - cos)) * self.brightness).clamp(0., 1.);
            tint[i] = (varied + (1. - varied) * flash) * dim * (1. - [0., 0.06, 0.12][i] * heat);
        }
        tint[3] = (1. - age)
            * (0.8 + 0.2 * (self.angle * 3.).sin())
            * (-1.3863 * self.distance / 380.).exp();
        // Match `terminal_particles`: thin-lens CoC from 3D depth.
        let blur = lens
            .filter(|l| l.blur_radius > 0. && l.world_per_px > 0.)
            .map_or(0., |l| {
                let focus = l.focus_depth.max(0.051);
                let depth = (focus + self.z * zoom * l.world_per_px).max(0.01);
                let screen_blur = ((1. - focus / depth).abs() * l.blur_radius).min(16.);
                (screen_blur * (depth / focus) / (self.unit * zoom).max(1e-4)).clamp(0., 16.)
            });
        Some(Instance {
            position_velocity: [
                self.position[0],
                self.position[1],
                self.velocity[0],
                self.velocity[1],
            ],
            size_age_seed_unit: [self.size, age, pack_seed_blur(self.seed, blur), self.unit],
            tint,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{Ember, Instance, Lens, pack_seed_blur, unpack_blur};
    use std::time::{Duration, Instant};

    #[test]
    fn seed_and_blur_pack_without_precision_loss_in_48_byte_instance() {
        assert_eq!(std::mem::size_of::<Instance>(), 48);
        for (seed, blur) in [(0.0, 0.0), (0.5, 0.0), (0.999999, 3.25), (0.125, 16.0)] {
            let packed = pack_seed_blur(seed, blur);
            assert!((unpack_blur(packed) - blur).abs() < 1e-5, "{blur}");
            let unpacked_seed = ((packed.fract() * 4096.).floor() + 0.5).floor() / 4096.;
            assert!((unpacked_seed - seed).abs() <= 1. / 4096. + 1e-6, "{seed} -> {unpacked_seed}");
        }
    }

    #[test]
    fn a_seeded_burst_scales_spread_flight_and_thickness_once_per_cell_height() {
        use super::super::{Mirror, Rc, Settings, TerminalFx};
        let mut mirror = Mirror::new(80, 24, (10, 26), Default::default()).unwrap();
        let frame = Rc::new(mirror.frame(14).unwrap().0);
        let mut settings = Settings::default();
        settings.effects = serde_json::from_value(serde_json::json!({
            "terminal": {"typing_particles": {"amount": 8}}
        })).unwrap();
        let burst = |ratio: f32| {
            let mut fx = TerminalFx::default();
            fx.select(1);
            fx.seed = 731;
            let cell = [10. * ratio, 26. * ratio];
            fx.pulse_at(1, Some(&frame), cell, &settings, Some(' '), None, Some([0, 0]));
            assert_eq!(fx.embers.len(), 8);
            (fx.ripple.last_key.unwrap(), fx.embers)
        };
        let lens = Lens { focus_depth: 32., blur_radius: 12., world_per_px: 0.0125 };
        for lens in [None, Some(lens)] {
            for ratio in [0.25, 0.5, 2.] {
                let (start, mut reference) = burst(1.);
                let (scaled_start, mut scaled) = burst(ratio);
                for tick in 0..5 {
                    let elapsed = Duration::from_secs_f32(tick as f32 / 60.);
                    for (a, b) in reference.iter_mut().zip(&mut scaled) {
                        let normal = a.advance(start + elapsed, lens, 1.).unwrap();
                        let large = b.advance(scaled_start + elapsed, lens, 1.).unwrap();
                        let proportional = |x: f32, y: f32| {
                            assert!((x * ratio - y).abs() < 0.0001, "frame {tick}: {x} × {ratio} vs {y}");
                        };
                        for axis in 0..2 {
                            proportional(normal.position_velocity[axis], large.position_velocity[axis]);
                        }
                        proportional(a.z, b.z);
                        for i in 0..3 {
                            proportional(a.velocity[i] * a.unit, b.velocity[i] * b.unit);
                        }
                        let [size, age, _, unit] = normal.size_age_seed_unit;
                        let [other_size, other_age, _, other_unit] = large.size_age_seed_unit;
                        assert_eq!((unit, other_unit), (1., ratio));
                        proportional(size * unit, other_size * other_unit);
                        assert_eq!((a.age, a.life, age), (b.age, b.life, other_age));
                    }
                }
            }
        }
    }

    #[test]
    fn a_flying_spark_follows_the_camera() {
        let start = Instant::now();
        let mut ember = Ember::new(start, [100., 50.], None, 1., 1., super::rgb(0xffffff), || 0.5);
        let local = ember.advance(start + Duration::from_millis(50), None, 1.).unwrap();
        for (origin, zoom) in [([0., 0.], 1.), ([-60., 20.], 1.5)] {
            let mut shown = local;
            shown.project(origin, zoom);
            assert_eq!(shown.position_velocity[0], origin[0] + local.position_velocity[0] * zoom);
            assert_eq!(shown.position_velocity[1], origin[1] + local.position_velocity[1] * zoom);
            assert_eq!(shown.size_age_seed_unit[3], local.size_age_seed_unit[3] * zoom);
        }
    }

    #[test]
    fn flat_3d_ember_integrates_z_and_computes_dof_blur() {
        let start = Instant::now();
        let mut ember = Ember::new(start, [100., 100.], None, 1., 1., super::rgb(0xffffff), || 0.5);
        assert_eq!(ember.z, 0.);
        let lens = Lens { focus_depth: 32., blur_radius: 12., world_per_px: 0.0125 };
        // At birth (z == 0), blur is 0; after 100 ms in flight, z < 0 produces DoF blur > 0.
        let at_birth = ember.advance(start, Some(lens), 1.).unwrap();
        assert_eq!(unpack_blur(at_birth.size_age_seed_unit[2]), 0.);
        let in_flight = ember.advance(start + Duration::from_millis(120), Some(lens), 1.).unwrap();
        assert!(ember.z < 0., "ember flies toward camera: z={}", ember.z);
        assert!(unpack_blur(in_flight.size_age_seed_unit[2]) > 0.);
        // Without a Flat 3D lens, blur stays 0.
        let flat_2d = ember.advance(start + Duration::from_millis(130), None, 1.).unwrap();
        assert_eq!(unpack_blur(flat_2d.size_age_seed_unit[2]), 0.);
    }
}
