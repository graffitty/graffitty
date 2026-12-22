//! Scene instance storage shared by the buffer and WebGL texture transports.
//! Each upload reserves whole records so draws can index a single binding.
//! On growth, earlier draws retain the old binding until their pass completes.

use super::{
    Clock, Count, INSTANCE_TEXTURE_TEXEL_SIZE, LayerParams, Profile, WgpuLayer, WgpuRendererCore,
    WgpuResources, count, profile::profile,
};
use anyhow::{Context as _, Result};
use bytemuck::Zeroable;
use gpui::Scene;
use smallvec::SmallVec;
use std::num::NonZeroU64;

fn least_common_multiple(left: u64, right: u64) -> u64 {
    let mut first = left;
    let mut second = right;
    while second != 0 {
        let remainder = first % second;
        first = second;
        second = remainder;
    }
    left / first * right
}

pub(super) enum InstanceData {
    Storage(wgpu::Buffer),
    // WebGL2 has no storage buffers. A uint texture keeps the records available to both shader
    // stages while preserving integer and floating-point bit patterns exactly.
    Texture {
        texture: wgpu::Texture,
        view: wgpu::TextureView,
        width: u32,
        height: u32,
    },
}

#[derive(Clone, Copy)]
pub(super) struct InstanceArray<'a> {
    pub(super) bytes: &'a [u8],
    pub(super) stride: u64,
}

impl<'a> InstanceArray<'a> {
    /// # Safety
    /// Each record must use the shader's layout and have no uninitialized padding.
    pub(super) unsafe fn new<T>(instances: &'a [T]) -> Self {
        const {
            assert!(std::mem::size_of::<T>() > 0);
            assert!(std::mem::size_of::<T>() % wgpu::COPY_BUFFER_ALIGNMENT as usize == 0);
        }
        Self {
            bytes: unsafe {
                std::slice::from_raw_parts(
                    instances.as_ptr().cast(),
                    std::mem::size_of_val(instances),
                )
            },
            stride: std::mem::size_of::<T>() as u64,
        }
    }

    pub(super) fn reserve(self, end: &mut u64, alignment: u64) -> u64 {
        if self.bytes.is_empty() {
            return 0;
        }
        let offset = end.next_multiple_of(least_common_multiple(alignment, self.stride));
        *end = offset + (self.bytes.len() as u64).next_multiple_of(alignment);
        offset
    }
}

/// One frame allocation of instance data, ready to bind.
pub(super) struct InstanceBinding {
    pub(super) bind_group: wgpu::BindGroup,
    /// Both storage and texture shaders index the full allocation. Storage
    /// paths use this base in the vertex range; texture paths pass the vertex
    /// word base in the instance range (with `first_vertex = 0`). All other
    /// draws use the instance range directly.
    pub(super) first_instance: u32,
}

pub(super) struct InstanceBindings {
    pub(super) quads: InstanceBinding,
    pub(super) shadows: InstanceBinding,
    pub(super) underlines: InstanceBinding,
    pub(super) monochrome_sprites: InstanceBinding,
    pub(super) subpixel_sprites: InstanceBinding,
    pub(super) polychrome_sprites: InstanceBinding,
    pub(super) layers: InstanceBinding,
}

impl WgpuRendererCore {
    pub(super) fn create_instance_texture(
        device: &wgpu::Device,
        requested_capacity: u64,
        max_texture_dimension: u32,
    ) -> (InstanceData, u64) {
        let texel_count = requested_capacity.div_ceil(INSTANCE_TEXTURE_TEXEL_SIZE);
        let width = texel_count.min(u64::from(max_texture_dimension)).max(1) as u32;
        let height = texel_count
            .div_ceil(u64::from(width))
            .min(u64::from(max_texture_dimension))
            .max(1) as u32;
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("instance_texture"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba32Uint,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let capacity = u64::from(width) * u64::from(height) * INSTANCE_TEXTURE_TEXEL_SIZE;
        (
            InstanceData::Texture {
                texture,
                view,
                width,
                height,
            },
            capacity,
        )
    }

    pub(super) fn write_instances(
        &mut self,
        scene: &Scene,
        instance_offset: &mut u64,
    ) -> Result<InstanceBindings> {
        // Reserve the whole scene before uploading. Splitting the same scene
        // over two allocations on a growth frame can hide a device limit
        // until the next frame. Paths are streamed separately during drawing.
        // Keep each surface's scene index, including non-layer surfaces that
        // the draw loop skips. Layer parameters occupy seven RGBA texels.
        let layers: SmallVec<[LayerParams; 4]> = scene
            .surfaces
            .iter()
            .map(|surface| {
                #[allow(irrefutable_let_patterns)]
                let gpui::PaintSurfaceSource::Layer(texture) = &surface.source else {
                    return LayerParams::zeroed();
                };
                let Some(layer) = texture.get::<WgpuLayer>() else {
                    return LayerParams::zeroed();
                };
                LayerParams {
                    bounds: surface.bounds.into(),
                    content_mask: surface.content_mask.bounds.into(),
                    clip: surface.clip.into(),
                    region: layer.region,
                    grid: layer.sampling.as_ref().map_or([0.; 4], |entry| entry.1),
                    matte: layer.sampling.as_ref().map_or([0.; 4], |entry| entry.2),
                    texture_size: [layer.texture.width() as f32, layer.texture.height() as f32],
                    opacity: surface.opacity,
                    clip_radius: surface.corner_radii.top_left.0,
                }
            })
            .collect();
        // SAFETY: these are the fixed-layout records used by the WGSL decoders.
        let arrays = unsafe {
            [
                InstanceArray::new(&scene.quads),
                InstanceArray::new(&scene.shadows),
                InstanceArray::new(&scene.underlines),
                InstanceArray::new(&scene.monochrome_sprites),
                InstanceArray::new(&scene.subpixel_sprites),
                InstanceArray::new(&scene.polychrome_sprites),
                InstanceArray::new(&layers),
            ]
        };
        let [
            quads,
            shadows,
            underlines,
            monochrome_sprites,
            subpixel_sprites,
            polychrome_sprites,
            layers,
        ] = self.upload_instances(instance_offset, arrays)?;
        Ok(InstanceBindings {
            quads,
            shadows,
            underlines,
            monochrome_sprites,
            subpixel_sprites,
            polychrome_sprites,
            layers,
        })
    }

    pub(super) fn upload_instances<const N: usize>(
        &mut self,
        instance_offset: &mut u64,
        arrays: [InstanceArray<'_>; N],
    ) -> Result<[InstanceBinding; N]> {
        // Graffitty bench: opt-in direct slots (`direct_upload.rs`).
        if let Some(bindings) = self.direct_upload(arrays) {
            return Ok(bindings);
        }
        let mut start = *instance_offset;
        let mut offsets =
            arrays.map(|array| array.reserve(instance_offset, self.instance_data_alignment));
        if *instance_offset > self.instance_data_capacity
            && self.resources.captures.end.get() != 0
            && start == self.resources.captures.end.get()
        {
            self.resources.captures.flush(&self.resources.queue);
            start = 0;
            *instance_offset = 0;
            offsets =
                arrays.map(|array| array.reserve(instance_offset, self.instance_data_alignment));
        }
        if *instance_offset > self.instance_data_capacity {
            // Earlier draws keep the previous allocation alive through their
            // bindings. Only the new batch starts over in the larger buffer.
            if start != 0 {
                start = 0;
                *instance_offset = 0;
                offsets = arrays
                    .map(|array| array.reserve(instance_offset, self.instance_data_alignment));
            }
            let grow = Clock::start();
            self.grow_instance_data(*instance_offset)?;
            grow.stop(Profile::GrowNanos);
            profile(Profile::Grows, 1);
        }
        match &self.resources.instance_data {
            InstanceData::Storage(buffer) => {
                if let Some(size) = NonZeroU64::new(*instance_offset - start) {
                    let stage = Clock::start();
                    let mut upload = self
                        .resources
                        .queue
                        .write_buffer_with(buffer, start, size)
                        .context("allocate instance upload")?;
                    stage.stop(Profile::StageNanos);
                    count(Count::BufferWrite, 1);
                    profile(Profile::UploadBytes, size.get());
                    let write = Clock::start();
                    for (array, offset) in arrays.into_iter().zip(offsets) {
                        if array.bytes.is_empty() {
                            continue;
                        }
                        let from = (offset - start) as usize;
                        upload
                            .slice(from..from + array.bytes.len())
                            .copy_from_slice(array.bytes);
                    }
                    write.stop(Profile::WriteNanos);
                    let commit = Clock::start();
                    drop(upload);
                    commit.stop(Profile::CommitNanos);
                }
            }
            InstanceData::Texture { .. } => {
                let write = Clock::start();
                for (array, offset) in arrays.into_iter().zip(offsets) {
                    Self::write_instance_texture(&self.resources, offset, array.bytes);
                    profile(Profile::UploadBytes, array.bytes.len() as u64);
                }
                write.stop(Profile::WriteNanos);
            }
        }
        let group = self.instance_group();
        // MAX_INSTANCE_BUFFER_SIZE bounds every byte offset below u32::MAX.
        Ok(std::array::from_fn(|i| InstanceBinding {
            bind_group: group.clone(),
            first_instance: (offsets[i] / arrays[i].stride) as u32,
        }))
    }

    fn instance_group(&mut self) -> &wgpu::BindGroup {
        let resources = &mut self.resources;
        resources.instance_bind_group.get_or_insert_with(|| {
            count(Count::BindGroup, 1);
            resources
                .device
                .create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("scene_instances"),
                    layout: &resources.bind_group_layouts.instances,
                    entries: &[wgpu::BindGroupEntry {
                        binding: 0,
                        resource: match &resources.instance_data {
                            InstanceData::Storage(buffer) => buffer.as_entire_binding(),
                            InstanceData::Texture { view, .. } => {
                                wgpu::BindingResource::TextureView(view)
                            }
                        },
                    }],
                })
        })
    }

    fn write_instance_texture(resources: &WgpuResources, offset: u64, data: &[u8]) {
        let InstanceData::Texture {
            texture,
            width,
            height,
            ..
        } = &resources.instance_data
        else {
            return;
        };
        let mut byte_offset = 0usize;
        let mut texel_offset = offset / INSTANCE_TEXTURE_TEXEL_SIZE;
        while byte_offset < data.len() {
            let x = (texel_offset % u64::from(*width)) as u32;
            let y = (texel_offset / u64::from(*width)) as u32;
            if y >= *height {
                // The capacity check in upload_instances should make this
                // unreachable. Truncating silently would leave stale bytes in the
                // texture and draw garbage for the remaining instances.
                debug_assert!(
                    false,
                    "instance texture write out of bounds: row {y} >= height {}",
                    *height
                );
                log::error!(
                    "instance texture write out of bounds; dropping {} bytes of instance data",
                    data.len() - byte_offset
                );
                return;
            }
            let available_texels = u64::from(*width - x);
            let remaining_bytes = data.len() - byte_offset;
            let complete_texels = remaining_bytes as u64 / INSTANCE_TEXTURE_TEXEL_SIZE;
            let texels = complete_texels.min(available_texels);
            if texels > 0 {
                // Upload a partial first row, all contiguous full rows, then
                // the remaining tail. A long path can span dozens of rows.
                let rows = if x == 0 {
                    (complete_texels / u64::from(*width)).max(1)
                } else {
                    1
                };
                let row_bytes = texels * INSTANCE_TEXTURE_TEXEL_SIZE;
                let byte_count = (row_bytes * rows) as usize;
                resources.queue.write_texture(
                    wgpu::TexelCopyTextureInfo {
                        texture,
                        mip_level: 0,
                        origin: wgpu::Origin3d { x, y, z: 0 },
                        aspect: wgpu::TextureAspect::All,
                    },
                    &data[byte_offset..byte_offset + byte_count],
                    wgpu::TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(row_bytes as u32),
                        rows_per_image: None,
                    },
                    wgpu::Extent3d {
                        width: texels as u32,
                        height: rows as u32,
                        depth_or_array_layers: 1,
                    },
                );
                byte_offset += byte_count;
                texel_offset += texels * rows;
                continue;
            }

            let mut final_texel = [0; INSTANCE_TEXTURE_TEXEL_SIZE as usize];
            final_texel[..remaining_bytes].copy_from_slice(&data[byte_offset..]);
            resources.queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture,
                    mip_level: 0,
                    origin: wgpu::Origin3d { x, y, z: 0 },
                    aspect: wgpu::TextureAspect::All,
                },
                &final_texel,
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(INSTANCE_TEXTURE_TEXEL_SIZE as u32),
                    rows_per_image: None,
                },
                wgpu::Extent3d {
                    width: 1,
                    height: 1,
                    depth_or_array_layers: 1,
                },
            );
            break;
        }
    }

    fn grow_instance_data(&mut self, required: u64) -> Result<()> {
        let capacity = (self.instance_data_capacity * 2)
            .max(required.next_power_of_two())
            .min(self.max_instance_data_size);
        anyhow::ensure!(
            capacity >= required,
            "instance data needs {required} bytes, above the maximum of {}",
            self.max_instance_data_size
        );
        anyhow::ensure!(
            capacity > self.instance_data_capacity,
            "frame instance data exceeds the {}-byte maximum",
            self.max_instance_data_size
        );
        log::debug!(
            "instance data grown from {} to {capacity}",
            self.instance_data_capacity
        );
        // Bind groups created earlier in the frame keep the previous buffer or
        // texture alive, so allocations written before the grow remain valid;
        // only subsequent writes land in the new allocation.
        let uses_texture_instances = self.uses_texture_instances;
        let resources = self.resources_mut();
        resources.instance_bind_group = None;
        if uses_texture_instances {
            let max_texture_dimension = resources.device.limits().max_texture_dimension_2d;
            let (instance_data, actual_capacity) =
                Self::create_instance_texture(&resources.device, capacity, max_texture_dimension);
            count(Count::Texture, 1);
            resources.instance_data = instance_data;
            self.instance_data_capacity = actual_capacity;
        } else {
            resources.instance_data =
                InstanceData::Storage(resources.device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("instance_buffer"),
                    size: capacity,
                    usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                }));
            self.instance_data_capacity = capacity;
        }
        Ok(())
    }
}
