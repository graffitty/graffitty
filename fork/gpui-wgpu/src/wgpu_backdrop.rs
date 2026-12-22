//! Graffitty: the copy of the frame that `QuadComposite::BlurredBackdrop`
//! quads sample, with its mip chain, as gpui-apple's `copy_backdrop` (Godot's
//! panel_backdrop.gdshader reads the screen texture's mips).

const MIP_SHADER: &str = include_str!("backdrop_mips.wgsl");

/// How each mip level blurs the one above, as the Godot renderer of the
/// platform: `panel_backdrop.gdshader` reads `log2(radius)` into the chain, so
/// the chain sets the blur amount.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum MipKernel {
    /// Godot Mobile (Android, iOS): `blur_raster.glsl`'s 13-tap downsample.
    Raster,
    /// Godot Forward+ (desktop): `copy.glsl`'s 2x2 average and 7-tap
    /// Gaussian. About 2.3 times the Raster spread at the same radius.
    Forward,
}

impl MipKernel {
    pub(crate) const TARGET: Self =
        if cfg!(any(target_os = "android", target_os = "ios")) { Self::Raster } else { Self::Forward };
}

/// One mip level below the top: its render target and the level above as
/// source; for `Forward`, also the scratch level between the two passes.
struct Level {
    target: wgpu::TextureView,
    above: wgpu::BindGroup,
    scratch: Option<(wgpu::TextureView, wgpu::BindGroup)>,
}

/// One copy at the target's size and format.
struct Mips {
    texture: wgpu::Texture,
    /// `Forward`: the horizontal pass's results, levels 1.. at their sizes.
    _scratch: Option<wgpu::Texture>,
    /// The whole chain with the mip sampler, bound as the backdrop pipeline's
    /// texture group.
    group: wgpu::BindGroup,
    levels: Vec<Level>,
}

pub(crate) struct Backdrop {
    pub(crate) format: wgpu::TextureFormat,
    pub(crate) kernel: MipKernel,
    /// `Raster`: one pass. `Forward`: horizontal, then vertical.
    pipelines: Vec<wgpu::RenderPipeline>,
    layout: wgpu::BindGroupLayout,
    level_sampler: wgpu::Sampler,
    mip_sampler: wgpu::Sampler,
    mips: Option<Mips>,
}

impl Backdrop {
    pub(crate) fn new(device: &wgpu::Device, format: wgpu::TextureFormat, texture_layout: &wgpu::BindGroupLayout) -> Self {
        Self::with_kernel(device, format, texture_layout, MipKernel::TARGET)
    }

    pub(crate) fn with_kernel(
        device: &wgpu::Device,
        format: wgpu::TextureFormat,
        texture_layout: &wgpu::BindGroupLayout,
        kernel: MipKernel,
    ) -> Self {
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("backdrop_mips"),
            source: wgpu::ShaderSource::Wgsl(MIP_SHADER.into()),
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("backdrop_mips_layout"),
            bind_group_layouts: &[Some(texture_layout)],
            immediate_size: 0,
        });
        let pipeline = |entry_point| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(entry_point),
                layout: Some(&pipeline_layout),
                vertex: wgpu::VertexState { module: &module, entry_point: Some("vs_mip"), compilation_options: Default::default(), buffers: &[] },
                fragment: Some(wgpu::FragmentState {
                    module: &module,
                    entry_point: Some(entry_point),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState { format, blend: None, write_mask: wgpu::ColorWrites::ALL })],
                }),
                primitive: wgpu::PrimitiveState { topology: wgpu::PrimitiveTopology::TriangleList, ..Default::default() },
                depth_stencil: None,
                multisample: Default::default(),
                multiview_mask: None,
                cache: None,
            })
        };
        let pipelines = match kernel {
            MipKernel::Raster => vec![pipeline("fs_mip")],
            MipKernel::Forward => vec![pipeline("fs_mip_forward_h"), pipeline("fs_mip_forward_v")],
        };
        let linear = |label, mipmap_filter| {
            device.create_sampler(&wgpu::SamplerDescriptor {
                label: Some(label),
                mag_filter: wgpu::FilterMode::Linear,
                min_filter: wgpu::FilterMode::Linear,
                mipmap_filter,
                ..Default::default()
            })
        };
        Self {
            format,
            kernel,
            pipelines,
            layout: texture_layout.clone(),
            level_sampler: linear("backdrop_level_sampler", wgpu::MipmapFilterMode::Nearest),
            mip_sampler: linear("backdrop_mip_sampler", wgpu::MipmapFilterMode::Linear),
            mips: None,
        }
    }

    /// Copy the source and rebuild only the mip levels sampled this frame.
    /// The caller includes level zero in the count from [`levels_for_radius`].
    pub(crate) fn capture_levels(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        source: &wgpu::Texture,
        levels: u32,
    ) -> &wgpu::BindGroup {
        let (width, height, format) = (source.width(), source.height(), source.format());
        if !self.mips.as_ref().is_some_and(|m| (m.texture.width(), m.texture.height(), m.texture.format()) == (width, height, format)) {
            self.mips = Some(self.allocate(device, width, height, format));
        }
        let mips = self.mips.as_ref().expect("allocated above");
        encoder.copy_texture_to_texture(
            source.as_image_copy(),
            mips.texture.as_image_copy(),
            wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
        );
        let blit = |encoder: &mut wgpu::CommandEncoder, pipeline, target: &wgpu::TextureView, source: &wgpu::BindGroup| {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("backdrop_mip"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: target,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT), store: wgpu::StoreOp::Store },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, source, &[]);
            pass.draw(0..3, 0..1);
        };
        for level in mips.levels.iter().take(levels.saturating_sub(1) as usize) {
            match &level.scratch {
                None => blit(encoder, &self.pipelines[0], &level.target, &level.above),
                Some((scratch, scratch_group)) => {
                    blit(encoder, &self.pipelines[0], scratch, &level.above);
                    blit(encoder, &self.pipelines[1], &level.target, scratch_group);
                }
            }
        }
        &mips.group
    }

    fn allocate(&self, device: &wgpu::Device, width: u32, height: u32, format: wgpu::TextureFormat) -> Mips {
        let count = mip_count(width, height);
        // One texture; a bind group per level below the top, plus the whole chain.
        crate::wgpu_renderer::count(crate::wgpu_renderer::Count::Texture, 1);
        crate::wgpu_renderer::count(crate::wgpu_renderer::Count::BindGroup, u64::from(count));
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("backdrop_mips"),
            size: wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
            mip_level_count: count,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::COPY_DST | wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        });
        let level = |base: u32| {
            texture.create_view(&wgpu::TextureViewDescriptor { base_mip_level: base, mip_level_count: Some(1), ..Default::default() })
        };
        let group = |view: &wgpu::TextureView, sampler: &wgpu::Sampler| {
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("backdrop_group"),
                layout: &self.layout,
                entries: &[
                    wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(view) },
                    wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::Sampler(sampler) },
                ],
            })
        };
        // Levels 1.. at their own sizes: the half-size chain.
        let scratch = (self.kernel == MipKernel::Forward && count > 1).then(|| {
            crate::wgpu_renderer::count(crate::wgpu_renderer::Count::Texture, 1);
            crate::wgpu_renderer::count(crate::wgpu_renderer::Count::BindGroup, u64::from(count - 1));
            device.create_texture(&wgpu::TextureDescriptor {
                label: Some("backdrop_mip_scratch"),
                size: wgpu::Extent3d { width: (width / 2).max(1), height: (height / 2).max(1), depth_or_array_layers: 1 },
                mip_level_count: count - 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::RENDER_ATTACHMENT,
                view_formats: &[],
            })
        });
        let levels = (1..count)
            .map(|i| Level {
                target: level(i),
                above: group(&level(i - 1), &self.level_sampler),
                scratch: scratch.as_ref().map(|scratch| {
                    let view = scratch.create_view(&wgpu::TextureViewDescriptor {
                        base_mip_level: i - 1,
                        mip_level_count: Some(1),
                        ..Default::default()
                    });
                    let source = group(&view, &self.level_sampler);
                    (view, source)
                }),
            })
            .collect();
        let whole = texture.create_view(&Default::default());
        let group = group(&whole, &self.mip_sampler);
        Mips { texture, _scratch: scratch, group, levels }
    }
}

/// Mip levels a `fs_backdrop` read at `radius` touches: trilinear at
/// `log2(max(radius, 1))` reads up to level `ceil` of it.
pub(crate) fn levels_for_radius(radius: f32) -> u32 {
    let lod = radius.max(1.).log2().ceil();
    if lod.is_finite() { lod as u32 + 1 } else { u32::MAX }
}

/// The full chain down to 1x1.
fn mip_count(width: u32, height: u32) -> u32 {
    width.max(height).max(1).ilog2() + 1
}

#[cfg(test)]
mod tests {
    #[test]
    fn mip_chain_ends_at_one_texel() {
        assert_eq!(super::mip_count(1, 1), 1);
        assert_eq!(super::mip_count(1080, 2400), 12);
        assert_eq!(super::mip_count(2048, 16), 12);
    }

    #[test]
    fn reads_touch_levels_up_to_the_ceiling_of_log2_radius() {
        use super::levels_for_radius;
        assert_eq!(levels_for_radius(0.), 1);
        assert_eq!(levels_for_radius(f32::NAN), 1);
        assert_eq!(levels_for_radius(1.), 1);
        assert_eq!(levels_for_radius(2.), 2);
        assert_eq!(levels_for_radius(12.), 5, "lod 3.58 reads levels 3 and 4");
        assert_eq!(levels_for_radius(24.), 6);
        assert_eq!(levels_for_radius(32.), 6, "lod 5 exactly");
        assert_eq!(levels_for_radius(f32::INFINITY), u32::MAX);
    }

    #[test]
    fn mip_shader_is_valid_wgsl() {
        let module = naga::front::wgsl::parse_str(super::MIP_SHADER).expect("shader should parse");
        naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::empty())
            .validate(&module)
            .expect("shader should validate");
    }
}
