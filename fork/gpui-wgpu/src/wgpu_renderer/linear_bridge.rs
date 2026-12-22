//! Graffitty: batched sRGB shader bridge for overlapping LinearLight quad runs
//! on sampleable targets without an sRGB view (GLES, WebGL).
//!
//! Decodes the touched region of the UNORM target into a grow-only native sRGB
//! scratch (`fs_decode` via `textureLoad`), blends all quads of the run with
//! existing `fs_linear_quad` in one pass, and encodes the region back to the
//! UNORM target (`fs_encode` via `textureLoad`). Source and scratch are never
//! read and written in the same render pass.

use super::linear_group::{NOWHERE, area_union};
use super::{Count, PassCount, count, count_pass, create_render_pipeline, texture_bind_group};
use std::ops::Range;

/// Minimum overlapping parts in a LinearLight quad run before switching from
/// per-part copies to the batched sRGB bridge (device data: 2 parts tie; 3+
/// parts win cleanly).
pub(super) const MIN_OVERLAP_PARTS: usize = 3;

const BRIDGE_SHADER: &str = r#"
@group(0) @binding(0) var t_source: texture_2d<f32>;

@vertex
fn vs_bridge(@builtin(vertex_index) vertex_id: u32) -> @builtin(position) vec4<f32> {
    let corner = vec2<f32>(f32((vertex_id << 1u) & 2u), f32(vertex_id & 2u));
    return vec4<f32>(corner * 2.0 - 1.0, 0.0, 1.0);
}

fn srgb_to_linear(srgb: vec3<f32>) -> vec3<f32> {
    let cutoff = srgb < vec3<f32>(0.04045);
    let higher = pow((srgb + vec3<f32>(0.055)) / vec3<f32>(1.055), vec3<f32>(2.4));
    let lower = srgb / vec3<f32>(12.92);
    return select(higher, lower, cutoff);
}

fn linear_to_srgb(linear: vec3<f32>) -> vec3<f32> {
    let cutoff = linear < vec3<f32>(0.0031308);
    let safe = max(linear, vec3<f32>(0.0031308));
    let higher = vec3<f32>(1.055) * pow(safe, vec3<f32>(1.0 / 2.4)) - vec3<f32>(0.055);
    let lower = linear * vec3<f32>(12.92);
    return select(higher, lower, cutoff);
}

@fragment
fn fs_decode(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    let pixel = textureLoad(t_source, vec2<i32>(position.xy), 0);
    return vec4<f32>(srgb_to_linear(pixel.rgb), pixel.a);
}

@fragment
fn fs_encode(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    let light = textureLoad(t_source, vec2<i32>(position.xy), 0);
    return vec4<f32>(linear_to_srgb(saturate(light.rgb)), light.a);
}
"#;

/// Native sRGB scratch format for `target_format`, usable without
/// `DownlevelFlags::VIEW_FORMATS` (computed once at core creation).
pub(super) fn scratch_format(
    adapter: &wgpu::Adapter,
    target_format: wgpu::TextureFormat,
) -> Option<wgpu::TextureFormat> {
    let srgb = target_format.add_srgb_suffix();
    if srgb == target_format {
        return None;
    }
    let features = adapter.get_texture_format_features(srgb);
    let usages = wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING;
    (features.allowed_usages.contains(usages)
        && features.flags.contains(wgpu::TextureFormatFeatureFlags::BLENDABLE))
    .then_some(srgb)
}

/// Bridge only when a quad run has at least `MIN_OVERLAP_PARTS` overlapping
/// parts, or the sampleable target has no `COPY_SRC` fallback. Disjoint and
/// small 2-part runs keep the sampled copy path so grouped and ungrouped draws
/// stay byte-for-byte identical.
pub(super) fn should_bridge(part_count: usize, has_copy_fallback: bool) -> bool {
    part_count >= MIN_OVERLAP_PARTS || (!has_copy_fallback && part_count > 0)
}

/// Union bounding area of `sampled_parts` output (scene coordinates).
pub(super) fn parts_area(parts: &[(Range<usize>, [f32; 4])]) -> [f32; 4] {
    parts.iter().fold(NOWHERE, |acc, &(_, area)| area_union(acc, area))
}

fn scratch_extent(current: Option<[u32; 2]>, needed: [u32; 2], max_dim: u32) -> [u32; 2] {
    let limit = max_dim.max(1);
    let [cur_w, cur_h] = current.unwrap_or([0, 0]);
    [cur_w.max(needed[0]).clamp(1, limit), cur_h.max(needed[1]).clamp(1, limit)]
}

struct Scratch {
    texture: wgpu::Texture,
    view: wgpu::TextureView,
    binding: wgpu::BindGroup,
}

/// Lazy pipelines and grow-only sRGB scratch for batched LinearLight quad runs.
pub(super) struct LinearBridge {
    srgb_format: wgpu::TextureFormat,
    decode: wgpu::RenderPipeline,
    quads: wgpu::RenderPipeline,
    encode: wgpu::RenderPipeline,
    scratch: Option<Scratch>,
}

impl LinearBridge {
    pub(super) fn new(
        device: &wgpu::Device,
        target_format: wgpu::TextureFormat,
        srgb_format: wgpu::TextureFormat,
        globals_layout: &wgpu::BindGroupLayout,
        instances_layout: &wgpu::BindGroupLayout,
        texture_layout: &wgpu::BindGroupLayout,
        main_module: &wgpu::ShaderModule,
    ) -> Self {
        let bridge_module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("linear_bridge"),
            source: wgpu::ShaderSource::Wgsl(BRIDGE_SHADER.into()),
        });
        let unblended = |format| [Some(wgpu::ColorTargetState { format, blend: None, write_mask: wgpu::ColorWrites::ALL })];
        let decode = create_render_pipeline(
            device, "linear_bridge_decode", ["vs_bridge", "fs_decode"],
            &[Some(texture_layout)], wgpu::PrimitiveTopology::TriangleList,
            &unblended(srgb_format), 1, &bridge_module,
        );
        let encode = create_render_pipeline(
            device, "linear_bridge_encode", ["vs_bridge", "fs_encode"],
            &[Some(texture_layout)], wgpu::PrimitiveTopology::TriangleList,
            &unblended(target_format), 1, &bridge_module,
        );
        let quads = create_render_pipeline(
            device, "linear_bridge_quads", ["vs_quad", "fs_linear_quad"],
            &[Some(globals_layout), Some(instances_layout)], wgpu::PrimitiveTopology::TriangleStrip,
            &[Some(wgpu::ColorTargetState {
                format: srgb_format,
                blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                write_mask: wgpu::ColorWrites::ALL,
            })],
            1, main_module,
        );
        Self { srgb_format, decode, quads, encode, scratch: None }
    }

    pub(super) fn clear_scratch(&mut self) {
        if let Some(scratch) = self.scratch.take() {
            scratch.texture.destroy();
        }
    }

    #[cfg(test)]
    pub(super) fn scratch_texture(&self) -> Option<&wgpu::Texture> {
        self.scratch.as_ref().map(|scratch| &scratch.texture)
    }

    pub(super) fn ensure_scratch(
        &mut self,
        device: &wgpu::Device,
        texture_layout: &wgpu::BindGroupLayout,
        sampler: &wgpu::Sampler,
        needed_width: u32,
        needed_height: u32,
    ) {
        if self.scratch.as_ref().is_some_and(|s| s.texture.width() >= needed_width && s.texture.height() >= needed_height) {
            return;
        }
        let current = self.scratch.as_ref().map(|s| [s.texture.width(), s.texture.height()]);
        let [width, height] = scratch_extent(current, [needed_width, needed_height], device.limits().max_texture_dimension_2d);
        // Drop without destroy(): deferred layer commands in `captures.commands`
        // may still reference the old scratch; wgpu keeps it alive until submit
        // finishes. Explicit destroy() runs only in `clear_scratch()` after flush.
        self.scratch = None;
        count(Count::Texture, 1);
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("linear_bridge_srgb"),
            size: wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: self.srgb_format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let binding = texture_bind_group(device, texture_layout, sampler, "linear_bridge_srgb_bind_group", &view);
        self.scratch = Some(Scratch { texture, view, binding });
    }

    /// Pass 1 (sRGB scratch attachment): decodes `region` from UNORM `source`
    /// and blends `instances` with `fs_linear_quad`. Caller must end the target
    /// pass first so `source` is read-only here.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn draw_srgb_pass(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        source_binding: &wgpu::BindGroup,
        scene_binding: &wgpu::BindGroup,
        quad_instances: &wgpu::BindGroup,
        instances: Range<u32>,
        source_size: [u32; 2],
        ([rx, ry], [rw, rh]): ([u32; 2], [u32; 2]),
    ) {
        let scratch = self.scratch.as_ref().expect("ensure_scratch called first");
        count_pass(PassCount::Pass, 1);
        count_pass(PassCount::LinearPass, 1);
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("linear_bridge_srgb_pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &scratch.view,
                resolve_target: None,
                ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT), store: wgpu::StoreOp::Store },
                depth_slice: None,
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        // Match `source` coordinates even when grow-only `scratch` is larger.
        pass.set_viewport(0.0, 0.0, source_size[0] as f32, source_size[1] as f32, 0.0, 1.0);
        pass.set_scissor_rect(rx, ry, rw, rh);
        pass.set_pipeline(&self.decode);
        pass.set_bind_group(0, source_binding, &[]);
        pass.draw(0..3, 0..1);

        pass.set_pipeline(&self.quads);
        pass.set_bind_group(0, scene_binding, &[]);
        pass.set_bind_group(1, quad_instances, &[]);
        pass.draw(0..4, instances);
    }

    /// Pass 2 (resumed UNORM target): encodes `region` back from sRGB scratch
    /// and restores full target scissor for subsequent draws on `pass`.
    pub(super) fn draw_encode_back(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        source_size: [u32; 2],
        ([rx, ry], [rw, rh]): ([u32; 2], [u32; 2]),
    ) {
        let scratch = self.scratch.as_ref().expect("ensure_scratch called first");
        pass.set_scissor_rect(rx, ry, rw, rh);
        pass.set_pipeline(&self.encode);
        pass.set_bind_group(0, &scratch.binding, &[]);
        pass.draw(0..3, 0..1);
        pass.set_scissor_rect(0, 0, source_size[0], source_size[1]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn should_bridge_skips_disjoint_runs_and_handles_missing_copy_src() {
        assert!(!should_bridge(0, true));
        assert!(!should_bridge(0, false));
        assert!(!should_bridge(1, true), "single disjoint part stays on sampled copy");
        assert!(!should_bridge(2, true), "2-part overlap stays on sampled copy");
        assert!(should_bridge(3, true), "3+ overlapping parts use bridge");
        assert!(should_bridge(12, true), "heavy overlap uses bridge");
        assert!(should_bridge(1, false), "sampleable target without COPY_SRC uses bridge");
    }

    #[test]
    fn scratch_extent_grows_monotonically_and_clamps() {
        assert_eq!(scratch_extent(None, [48, 24], 4096), [48, 24]);
        assert_eq!(scratch_extent(Some([48, 24]), [96, 64], 4096), [96, 64]);
        assert_eq!(scratch_extent(Some([96, 64]), [48, 24], 4096), [96, 64]);
        assert_eq!(scratch_extent(Some([100, 500]), [500, 100], 4096), [500, 500]);
        assert_eq!(scratch_extent(Some([100, 100]), [9999, 0], 2048), [2048, 100]);
    }
}
