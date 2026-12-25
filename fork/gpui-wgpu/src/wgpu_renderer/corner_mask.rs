//! Graffitty: cuts the corners of a window that draws its own frame, last of
//! all, so terminals, worlds and video are rounded alike.
//!
//! The mask multiplies what is already drawn by its coverage, only inside
//! the four corner squares. Frames end up premultiplied in every alpha mode
//! (OpenGL reports `Opaque`), so it scales the color and the alpha.
use super::*;

const SHADER: &str = r#"
struct Mask { size: vec2<f32>, radius: f32, unused: f32 }
@group(0) @binding(0) var<uniform> mask: Mask;

@vertex
fn vs(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
    let corner = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u));
    return vec4<f32>(corner * 2. - 1., 0., 1.);
}

@fragment
fn fs(@builtin(position) at: vec4<f32>) -> @location(0) vec4<f32> {
    let half_size = mask.size * 0.5;
    let q = abs(at.xy - half_size) - half_size + mask.radius;
    let outside = length(max(q, vec2<f32>(0.))) - mask.radius;
    return vec4<f32>(0., 0., 0., clamp(0.5 - outside, 0., 1.));
}
"#;

pub(super) struct CornerMask {
    pipeline: wgpu::RenderPipeline,
    uniform: wgpu::Buffer,
    bind_group: wgpu::BindGroup,
    /// What the pipeline was built for.
    format: wgpu::TextureFormat,
}

/// The four corner squares of a `width` by `height` frame, as scissors.
fn squares(width: u32, height: u32, radius: f32) -> [[u32; 4]; 4] {
    let side = (radius.ceil() as u32).min(width / 2).min(height / 2);
    let (right, bottom) = (width - side, height - side);
    [[0, 0, side, side], [right, 0, side, side], [0, bottom, side, side], [right, bottom, side, side]]
}

impl CornerMask {
    fn new(device: &wgpu::Device, format: wgpu::TextureFormat) -> Self {
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("corner_mask"),
            source: wgpu::ShaderSource::Wgsl(SHADER.into()),
        });
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("corner_mask_layout"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: NonZeroU64::new(16),
                },
                count: None,
            }],
        });
        let scale = wgpu::BlendComponent {
            src_factor: wgpu::BlendFactor::Zero,
            dst_factor: wgpu::BlendFactor::SrcAlpha,
            operation: wgpu::BlendOperation::Add,
        };
        let pipeline = create_render_pipeline(
            device,
            "corner_mask",
            ["vs", "fs"],
            &[Some(&layout)],
            wgpu::PrimitiveTopology::TriangleList,
            &[Some(wgpu::ColorTargetState {
                format,
                blend: Some(wgpu::BlendState { color: scale, alpha: scale }),
                write_mask: wgpu::ColorWrites::ALL,
            })],
            1,
            &module,
        );
        let uniform = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("corner_mask_uniform"),
            size: 16,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("corner_mask"),
            layout: &layout,
            entries: &[wgpu::BindGroupEntry { binding: 0, resource: uniform.as_entire_binding() }],
        });
        Self { pipeline, uniform, bind_group, format }
    }
}

impl WgpuRendererCore {
    /// Rounds the finished `texture` to `radius` device pixels.
    pub(super) fn mask_corners(&mut self, texture: &wgpu::Texture, radius: f32) {
        let format = texture.format();
        let device = &self.resources.device;
        if self.corner_mask.as_ref().is_none_or(|mask| mask.format != format) {
            self.corner_mask = Some(CornerMask::new(device, format));
        }
        let Some(mask) = &self.corner_mask else { return };
        let (width, height) = (texture.width(), texture.height());
        let radius = radius.min(width.min(height) as f32 / 2.);
        self.resources.queue.write_buffer(&mask.uniform, 0, bytemuck::cast_slice(&[width as f32, height as f32, radius, 0.]));
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("corner_mask") });
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("corner_mask"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    resolve_target: None,
                    depth_slice: None,
                    ops: wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store },
                })],
                ..Default::default()
            });
            pass.set_pipeline(&mask.pipeline);
            pass.set_bind_group(0, &mask.bind_group, &[]);
            for [x, y, w, h] in squares(width, height, radius) {
                if w > 0 && h > 0 {
                    pass.set_scissor_rect(x, y, w, h);
                    pass.draw(0..3, 0..1);
                }
            }
        }
        self.resources.queue.submit([encoder.finish()]);
    }
}

#[cfg(test)]
mod tests {
    use super::squares;

    #[test]
    fn only_the_corners_are_touched_and_never_overlap() {
        assert_eq!(squares(100, 60, 11.5), [[0, 0, 12, 12], [88, 0, 12, 12], [0, 48, 12, 12], [88, 48, 12, 12]]);
        assert_eq!(squares(10, 9, 12.), [[0, 0, 4, 4], [6, 0, 4, 4], [0, 5, 4, 4], [6, 5, 4, 4]]);
    }
}
