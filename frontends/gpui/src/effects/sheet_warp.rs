//! The sheet's wave as one warp of the whole Flat 2D canvas: the uniforms
//! shared by sheet_filter (Metal) and sheet_warp.wgsl (wgpu).
use super::*;

// Keep this layout in step with Sheet in sheet.metal and sheet_warp.wgsl. Positions and distances
// are in device pixels, including the camera and backing scales.
#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct Uniforms {
    pub(super) output: [f32; 4],
    pub(super) center: [f32; 2],
    pub(super) cursor: [f32; 2],
    pub(super) amplitude: f32,
    pub(super) phase: f32,
    pub(super) wavelength: f32,
    pub(super) falloff: f32,
    pub(super) rings: [[f32; 4]; 8],
    pub(super) count: u32,
    pub(super) has_sparks: u32,
    pub(super) _padding: [u32; 2],
}

impl Uniforms {
    pub(super) fn new(
        wave: Option<&SheetWave>,
        bounds: Bounds<Pixels>,
        target: Bounds<Pixels>,
        backing: f32,
        zoom: f32,
    ) -> Self {
        let unit = backing * zoom;
        let position = |p: [f32; 2]| {
            [
                f32::from(bounds.left()) * backing + p[0] * unit,
                f32::from(bounds.top()) * backing + p[1] * unit,
            ]
        };
        let flat = SheetWave {
            center: [0.; 2],
            source: [0.; 2],
            amplitude: 0.,
            phase: 0.,
            wavelength: 1.,
            falloff: 1.,
            rings: Vec::new(),
        };
        let wave = wave.unwrap_or(&flat);
        #[cfg(debug_assertions)]
        if (wave.phase - 2.75).abs() < 0.0001 && std::env::var_os("GRAFFITTY_TEST_RIPPLE_1100").is_some() {
            static LOG: std::sync::Once = std::sync::Once::new();
            LOG.call_once(|| eprintln!("Frozen sheet center {:?} cursor {:?} wavelength {} falloff {} zoom {}", position(wave.center), position(wave.source), unit * wave.wavelength, unit * wave.falloff, zoom));
        }
        let mut rings = [[0.; 4]; 8];
        for (slot, &(pos, radius, amplitude)) in rings.iter_mut().zip(&wave.rings) {
            let [x, y] = position(pos);
            *slot = [
                x,
                y,
                radius * unit,
                0.375 * amplitude.to_radians().tan() / zoom.max(0.001),
            ];
        }
        Self {
            output: [
                target.left(),
                target.top(),
                target.size.width,
                target.size.height,
            ]
            .map(|v| (f32::from(v) * backing).round()),
            center: position(wave.center),
            cursor: position(wave.source),
            amplitude: 0.375 * (wave.amplitude / zoom.max(1.)).to_radians().tan(),
            phase: wave.phase,
            wavelength: unit * wave.wavelength,
            falloff: unit * wave.falloff,
            rings,
            count: wave.rings.len().min(rings.len()) as u32,
            has_sparks: 0,
            _padding: [0; 2],
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{SheetWave, Uniforms};
    use gpui::Bounds;

    #[test]
    fn shader_count_tracks_only_uploaded_rings() {
        let bounds = Bounds::default();
        for count in [0, 1, 8, 9, 32] {
            let wave = SheetWave {
                center: [0.; 2],
                source: [0.; 2],
                amplitude: 0.,
                phase: 0.,
                wavelength: 1.,
                falloff: 1.,
                rings: (1..=count).map(|i| ([0.; 2], i as f32, 1.)).collect(),
            };
            let sheet = Uniforms::new(Some(&wave), bounds, bounds, 2., 1.);
            assert_eq!(sheet.count as usize, count.min(sheet.rings.len()));
            for (index, ring) in sheet.rings.iter().enumerate() {
                let radius = if index < count { (index + 1) as f32 * 2. } else { 0. };
                assert_eq!(ring[2], radius);
            }
        }
    }
}

/// The warped canvas (and optional linear-light needle sparks and cursor bolt) on wgpu:
/// `source` is the window-sized layer, the output covers `uniforms.output`.
#[cfg(not(native_metal))]
pub(super) fn filter(
    uniforms: &Uniforms,
    commands: &gpui_wgpu::LayerCommands,
    source: &gpui::LayerTexture,
    sparks: &[sparks::Instance],
    bolt: Option<&WorldBolt>,
    world_origin_device: [f32; 2],
    backing: f32,
    shade: [[f32; 4]; 2],
) -> Option<gpui::LayerTexture> {
    super::spark_pass_wgpu::composite_sheet(
        commands,
        source,
        uniforms,
        sparks,
        bolt,
        world_origin_device,
        backing,
        shade,
    )
}
