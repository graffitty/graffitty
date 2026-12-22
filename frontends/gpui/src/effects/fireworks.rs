//! A shell and its fragments use the same gravity in pane-local pixels.
use super::*;
use std::time::Duration;

const CAPACITY: usize = 2048;

pub(super) struct Particle {
    start: Instant,
    life: f32,
    origin: [f32; 2],
    velocity: [f32; 2],
    unit: f32,
    scale: f32,
    diameter: f32,
    tint: Rgba,
    fragments: usize,
    /// A shell's key; fragments keep the color they split with.
    source: Option<u64>,
    jitter: [f32; 3],
}

impl Particle {
    pub(super) fn tint_source(&self) -> Option<u64> {
        self.source
    }
    pub(super) fn retint(&mut self, tint: Rgba) {
        self.tint = vary(tint, self.jitter);
    }
    fn position(&self, t: f32) -> [f32; 2] {
        [
            self.origin[0] + self.unit * self.velocity[0] * t,
            self.origin[1] + self.unit * (self.velocity[1] + 310. * t) * t,
        ]
    }
}

impl TerminalFx {
    pub(super) fn launch_fireworks(
        &mut self,
        now: Instant,
        origin: [f32; 2],
        unit: f32,
        scale: f32,
        tint: Rgba,
        count: usize,
        source: Option<u64>,
    ) {
        if self.fireworks.is_empty() {
            self.firework_frame = Some(now);
        }
        let shells = (count / 6).max(1).min(CAPACITY - self.fireworks.len());
        for _ in 0..shells {
            let angle = (90. + 13. * (self.random() - 0.5)).to_radians();
            let speed = 260. + 160. * self.random();
            let life = 0.35 + 0.25 * self.random();
            let diameter = (2. + 1.5 * self.random()) * unit * scale;
            let jitter = jitter(|| self.random());
            self.fireworks.push(Particle {
                start: now,
                life,
                origin,
                velocity: [angle.cos() * speed, -angle.sin() * speed],
                unit,
                scale,
                diameter,
                tint: vary(tint, jitter),
                fragments: count,
                source,
                jitter,
            });
        }
    }

    pub(super) fn paint_fireworks(&mut self, now: Instant, paint: &mut Paint) {
        if self.fireworks.is_empty() {
            return;
        }
        let previous = self.firework_frame.replace(now).unwrap_or(now);
        let max_step = Duration::from_millis(250);
        let mut expired_shells = Vec::new();
        self.fireworks.retain_mut(|p| {
            // A stalled frame advances at most 250 ms, including newly launched shells.
            let elapsed = now.duration_since(previous.max(p.start));
            p.start += elapsed.saturating_sub(max_step);
            if now.duration_since(p.start).as_secs_f32() < p.life {
                return true;
            }
            if p.fragments > 0 {
                // Use the expiration time even if a frame arrives late.
                let start = p.start + Duration::from_secs_f32(p.life);
                expired_shells.push((
                    start,
                    p.position(p.life),
                    p.unit,
                    p.scale,
                    p.tint,
                    p.fragments,
                ));
            }
            false
        });
        for (start, origin, unit, scale, tint, count) in expired_shells {
            for _ in 0..count.min(CAPACITY - self.fireworks.len()) {
                let angle = std::f32::consts::TAU * self.random();
                let speed = (260. + 160. * self.random()) * 0.7;
                let life = 0.35 + 0.49 * self.random();
                if now.duration_since(start).as_secs_f32() >= life {
                    continue;
                }
                let diameter = (2. + 1.5 * self.random()) * unit * scale;
                // Each fragment varies its shell's own varied color.
                let jitter = jitter(|| self.random());
                self.fireworks.push(Particle {
                    start,
                    life,
                    origin,
                    velocity: [angle.cos() * speed, -angle.sin() * speed],
                    unit,
                    scale,
                    diameter,
                    tint: vary(tint, jitter),
                    fragments: 0,
                    source: None,
                    jitter,
                });
            }
        }
        for p in &self.fireworks {
            let t = now.duration_since(p.start).as_secs_f32();
            let mut color = p.tint;
            color.a *= 1. - t / p.life;
            paint.particle_dots.push(ParticleDot {
                center: p.position(t),
                diameter: p.diameter,
                color,
            });
        }
        paint.active |= !paint.particle_dots.is_empty();
    }
}

#[cfg(test)]
mod tests {
    use super::{Duration, Instant, Paint, TerminalFx, rgb};

    #[test]
    fn a_stalled_frame_keeps_the_split_visible() {
        let mut fx = TerminalFx::default();
        let now = Instant::now();
        fx.launch_fireworks(now, [100., 200.], 1., 1., rgb(0xffffff), 24, None);
        let mut paint = Paint::default();
        fx.paint_fireworks(now + Duration::from_secs(6), &mut paint);
        assert_eq!(paint.particle_dots.len(), 4);
        for milliseconds in [6200, 6400] {
            paint = Paint::default();
            fx.paint_fireworks(now + Duration::from_millis(milliseconds), &mut paint);
        }
        assert_eq!(paint.particle_dots.len(), 96);
    }

    #[test]
    fn each_shell_splits_at_its_expiration_position() {
        for (count, expected_shells) in [(6, 1), (11, 1), (12, 2), (24, 4)] {
            let mut fx = TerminalFx::default();
            let now = Instant::now();
            fx.launch_fireworks(now, [100., 200.], 1., 1., rgb(0xffffff), count, None);
            assert_eq!(fx.fireworks.len(), expected_shells);
            let splits: Vec<_> = fx
                .fireworks
                .iter()
                .map(|shell| {
                    (
                        now + Duration::from_secs_f32(shell.life),
                        shell.position(shell.life),
                    )
                })
                .collect();
            let mut paint = Paint::default();
            for ms in [200, 400] {
                fx.paint_fireworks(now + Duration::from_millis(ms), &mut Paint::default());
            }
            fx.paint_fireworks(now + Duration::from_millis(610), &mut paint);
            assert_eq!(paint.particle_dots.len(), expected_shells * count);
            for (start, origin) in splits {
                assert!(origin[1] < 200.);
                assert_eq!(
                    fx.fireworks
                        .iter()
                        .filter(|p| p.origin == origin && p.start == start && p.fragments == 0)
                        .count(),
                    count
                );
            }
            let mut paint = Paint::default();
            for ms in [900, 1150, 1400, 1650] {
                fx.paint_fireworks(now + Duration::from_millis(ms), &mut Paint::default());
            }
            fx.paint_fireworks(now + Duration::from_secs(2), &mut paint);
            assert!(paint.particle_dots.is_empty());
        }
    }
}
