//! Graffitty: the offscreen frame for LinearLight scenes on a surface that
//! cannot blend them in place: no sRGB view, and no COPY_SRC for the
//! sampled fallback (GLES and WebGL surfaces are COLOR_TARGET only). The
//! scene renders into a target-sized texture, which one pass then draws onto
//! the surface. Scenes without LinearLight render straight to the surface.

/// One triangle over the target; each pixel takes the frame's texel as is.
const PRESENT_SHADER: &str = r#"
@group(0) @binding(0) var t_frame: texture_2d<f32>;

@vertex
fn vs_present(@builtin(vertex_index) vertex_id: u32) -> @builtin(position) vec4<f32> {
    let corner = vec2<f32>(f32((vertex_id << 1u) & 2u), f32(vertex_id & 2u));
    return vec4<f32>(corner * 2.0 - 1.0, 0.0, 1.0);
}

@fragment
fn fs_present(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    return textureLoad(t_frame, vec2<i32>(position.xy), 0);
}
"#;

/// What the surface offers this frame, for `needs_offscreen`.
#[derive(Clone, Copy, Debug)]
pub(super) struct SurfaceFrame {
    /// The scene has LinearLight quads or paths.
    pub linear_scene: bool,
    /// The surface texture has an sRGB view: LinearLight blends in place.
    pub srgb_view: bool,
    /// The surface texture allows COPY_SRC: the sampled fallback works in place.
    pub copies: bool,
    /// Render targets the core makes allow an sRGB view (`linear_format`).
    pub view_formats: bool,
    /// The sampled fallback is on (`linear_sampled`).
    pub sampled: bool,
}

/// Whether the frame renders offscreen: only for LinearLight that the
/// surface cannot blend in place but an offscreen texture can, through its
/// sRGB view or, failing that, over copies.
pub(super) fn needs_offscreen(frame: SurfaceFrame) -> bool {
    frame.linear_scene && !frame.srgb_view && (frame.view_formats || (frame.sampled && !frame.copies))
}

/// The offscreen frame and its binding for the present pass.
#[derive(Clone)]
pub(super) struct OffscreenFrame {
    pub texture: wgpu::Texture,
    pub view: wgpu::TextureView,
    pub binding: wgpu::BindGroup,
}

/// The present pass's pipeline, for one target format.
pub(super) struct Present {
    pub format: wgpu::TextureFormat,
    pipeline: wgpu::RenderPipeline,
}

impl Present {
    pub(super) fn new(device: &wgpu::Device, format: wgpu::TextureFormat, texture_layout: &wgpu::BindGroupLayout) -> Self {
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("present_offscreen"),
            source: wgpu::ShaderSource::Wgsl(PRESENT_SHADER.into()),
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("present_offscreen_layout"),
            bind_group_layouts: &[Some(texture_layout)],
            immediate_size: 0,
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("present_offscreen"),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: Some("vs_present"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some("fs_present"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState { format, blend: None, write_mask: wgpu::ColorWrites::ALL })],
            }),
            primitive: wgpu::PrimitiveState { topology: wgpu::PrimitiveTopology::TriangleList, ..Default::default() },
            depth_stencil: None,
            multisample: Default::default(),
            multiview_mask: None,
            cache: None,
        });
        Self { format, pipeline }
    }

    /// Draws `frame` over every pixel of `target`, unblended.
    pub(super) fn draw(&self, encoder: &mut wgpu::CommandEncoder, frame: &wgpu::BindGroup, target: &wgpu::TextureView) {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("present_offscreen"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: target,
                depth_slice: None,
                resolve_target: None,
                // Every pixel is replaced; clearing spares tilers a load.
                ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT), store: wgpu::StoreOp::Store },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, frame, &[]);
        pass.draw(0..3, 0..1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_linear_light_the_surface_cannot_blend_goes_offscreen() {
        let gl = SurfaceFrame { linear_scene: true, srgb_view: false, copies: false, view_formats: false, sampled: true };
        assert!(needs_offscreen(gl), "GLES/WebGL surface: COLOR_TARGET only");
        // Ordinary scenes stay direct whatever the surface lacks.
        assert!(!needs_offscreen(SurfaceFrame { linear_scene: false, ..gl }));
        // A surface with an sRGB view blends in place.
        assert!(!needs_offscreen(SurfaceFrame { srgb_view: true, view_formats: true, ..gl }));
        // A readable surface takes the sampled fallback in place.
        assert!(!needs_offscreen(SurfaceFrame { copies: true, ..gl }));
        // Vulkan without mutable swapchain formats: the offscreen frame's
        // sRGB view beats per-part copies, readable surface or not.
        assert!(needs_offscreen(SurfaceFrame { view_formats: true, copies: true, ..gl }));
        // Sampled fallback off and no view formats: Normal blending, direct.
        assert!(!needs_offscreen(SurfaceFrame { sampled: false, ..gl }));
    }
}
