//! First world rendering pass: every mirrored node drawn as its asset's mesh,
//! lit and depth-tested, into a texture the caller owns.
//!
//! - The caller owns the device, the queue and the submission. `draw` only
//!   records into the caller's encoder; uploads go through small staging
//!   buffers copied inside that encoder.
//! - GLES 3.0 safe: one uniform buffer (80 bytes), five vertex attributes,
//!   no storage buffers, `Depth24Plus`, no base-instance draws (each asset's
//!   instances are bound at a buffer offset instead).
//! - Mesh vertex and index buffers are cached per asset and reused until the
//!   asset's data changes (detected by allocation and length) or
//!   [`Renderer::invalidate_mesh`] is called.
//! - The camera looks down -Z with +Y up. Without [`Renderer::camera`] it
//!   frames every drawn node.

use std::collections::BTreeMap;

use bevy_math::{Mat4, Quat, Vec3};
use graffitty_world_core::CameraPose;
use wgpu::util::DeviceExt;

use crate::WorldScene;
use crate::mesh::Mesh;

/// Depth format every backend renders to, GLES included.
pub const DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth24Plus;

/// Vertical field of view of the automatic camera.
pub const AUTO_FOV_Y: f32 = std::f32::consts::FRAC_PI_4;

/// Floats per vertex (position, normal, linear RGB color) and per instance
/// (offset, linear RGB tint + ambient floor).
const VERTEX_FLOATS: usize = 9;
const INSTANCE_FLOATS: usize = 7;
const VERTEX_STRIDE: u64 = (VERTEX_FLOATS * 4) as u64;
const INSTANCE_STRIDE: u64 = (INSTANCE_FLOATS * 4) as u64;
/// `view_proj` (16 floats) then the light direction + sRGB encode flag (4 floats).
const UNIFORM_FLOATS: usize = 20;
const UNIFORM_SIZE: u64 = (UNIFORM_FLOATS * 4) as u64;

const SHADER: &str = r#"
struct Camera {
    view_proj: mat4x4<f32>,
    // xyz: unit direction towards the light, in world space.
    // w: 1.0 when rendering into a non-sRGB target that needs sRGB encoding.
    light: vec4<f32>,
}

@group(0) @binding(0) var<uniform> camera: Camera;

struct VertexOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) normal: vec3<f32>,
    // rgb: linear base color (vertex color * instance tint), a: ambient floor.
    @location(1) color: vec4<f32>,
}

fn linear_to_srgb_channel(c: f32) -> f32 {
    let x = clamp(c, 0.0, 1.0);
    if (x <= 0.0031308) {
        return x * 12.92;
    }
    return 1.055 * pow(x, 1.0 / 2.4) - 0.055;
}

fn linear_to_srgb(rgb: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(
        linear_to_srgb_channel(rgb.r),
        linear_to_srgb_channel(rgb.g),
        linear_to_srgb_channel(rgb.b),
    );
}

@vertex
fn vs_main(
    @location(0) position: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) color: vec3<f32>,
    @location(3) offset: vec3<f32>,
    @location(4) tint: vec4<f32>,
) -> VertexOut {
    var out: VertexOut;
    out.clip = camera.view_proj * vec4<f32>(position + offset, 1.0);
    out.normal = normal;
    out.color = vec4<f32>(color * tint.rgb, tint.a);
    return out;
}

@fragment
fn fs_main(input: VertexOut) -> @location(0) vec4<f32> {
    let len = length(input.normal);
    let normal = select(vec3<f32>(0.0, 0.0, 1.0), input.normal / len, len > 1e-6);
    // Two-sided: imported meshes may wind either way.
    let lambert = abs(dot(normal, camera.light.xyz));
    let shade = input.color.a + (1.0 - input.color.a) * lambert;
    let linear = input.color.rgb * shade;
    let rgb = select(linear, linear_to_srgb(linear), camera.light.w > 0.5);
    return vec4<f32>(rgb, 1.0);
}
"#;

/// A fixed camera at `eye`, looking down -Z with +Y up.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Camera {
    pub eye: [f32; 3],
    /// Vertical field of view in radians.
    pub fov_y: f32,
    pub near: f32,
    pub far: f32,
}

impl Camera {
    /// Column-major view-projection matrix for a target of `aspect` (width / height).
    pub fn view_proj(&self, aspect: f32) -> [f32; 16] {
        let projection =
            bevy_math::proj::perspective(self.fov_y, aspect.max(1e-6), self.near, self.far);
        let view = Mat4::from_translation(-Vec3::from_array(self.eye));
        (projection * view).to_cols_array()
    }

    /// Column-major view-projection matrix for a script-authored custom flight
    /// `CameraPose`, looking from `pose.eye` toward `pose.target` with `pose.roll`
    /// bank around the forward view axis.
    pub fn view_proj_pose(pose: CameraPose, aspect: f32, near: f32, far: f32) -> [f32; 16] {
        let eye = Vec3::from_array(pose.eye);
        let target = Vec3::from_array(pose.target);
        let forward = (target - eye).normalize_or(Vec3::NEG_Z);
        let base_up = if forward.dot(Vec3::Y).abs() > 0.999 {
            Vec3::NEG_Z
        } else {
            Vec3::Y
        };
        let up = Quat::from_axis_angle(forward, pose.roll) * base_up;
        let fov_y = pose.fov_y.unwrap_or(AUTO_FOV_Y);
        let projection = bevy_math::proj::perspective(fov_y, aspect.max(1e-6), near, far);
        let view = bevy_transform::components::Transform::from_translation(eye)
            .looking_at(target, up)
            .to_matrix()
            .inverse();
        (projection * view).to_cols_array()
    }

    /// A camera on +Z that shows the whole box `[min, max]` in a target of `aspect`.
    pub fn framing(min: [f32; 3], max: [f32; 3], aspect: f32) -> Self {
        let (min, max) = (Vec3::from_array(min), Vec3::from_array(max));
        let center = (min + max) * 0.5;
        let radius = ((max - min).length() * 0.5).max(1e-3);
        let fov_x = 2.0 * ((AUTO_FOV_Y * 0.5).tan() * aspect.max(1e-6)).atan();
        let distance = radius / (AUTO_FOV_Y.min(fov_x) * 0.5).sin();
        Self {
            eye: [center.x, center.y, center.z + distance],
            fov_y: AUTO_FOV_Y,
            near: ((distance - radius) * 0.5).max(1e-3),
            far: distance + radius * 2.0,
        }
    }
}

/// Mesh data cached on the GPU, keyed by asset.
struct MeshBuffers {
    /// Allocation and length of the positions, colors, and indices it was built from.
    source: [usize; 6],
    vertices: wgpu::Buffer,
    indices: wgpu::Buffer,
    index_count: u32,
    colored: bool,
    min: [f32; 3],
    max: [f32; 3],
}

/// Draws a [`WorldScene`] with per-asset meshes into a caller's texture.
pub struct Renderer {
    format: wgpu::TextureFormat,
    pipeline: wgpu::RenderPipeline,
    uniforms: wgpu::Buffer,
    bind_group: wgpu::BindGroup,
    meshes: BTreeMap<String, MeshBuffers>,
    instances: Option<wgpu::Buffer>,
    instance_capacity: u64,
    depth: Option<(wgpu::Texture, wgpu::TextureView)>,
    last_uniforms: Option<[f32; UNIFORM_FLOATS]>,
    last_instances: Vec<f32>,
    /// Fixed camera; `None` frames every drawn node.
    pub camera: Option<Camera>,
    /// Script-authored flight camera pose; takes precedence over `camera` when set.
    pub pose: Option<CameraPose>,
    /// Background the pass clears to.
    pub clear: wgpu::Color,
    /// Unit direction towards the light, in world space.
    pub light: [f32; 3],
}

impl Renderer {
    /// Builds the pipeline for render targets of `format`.
    pub fn new(device: &wgpu::Device, format: wgpu::TextureFormat) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("world shader"),
            source: wgpu::ShaderSource::Wgsl(SHADER.into()),
        });
        let bind_group_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("world camera layout"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: wgpu::BufferSize::new(UNIFORM_SIZE),
                },
                count: None,
            }],
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("world pipeline layout"),
            bind_group_layouts: &[Some(&bind_group_layout)],
            immediate_size: 0,
        });
        let vertex_attributes = [
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x3,
                offset: 0,
                shader_location: 0,
            },
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x3,
                offset: 12,
                shader_location: 1,
            },
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x3,
                offset: 24,
                shader_location: 2,
            },
        ];
        let instance_attributes = [
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x3,
                offset: 0,
                shader_location: 3,
            },
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x4,
                offset: 12,
                shader_location: 4,
            },
        ];
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("world pipeline"),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &[
                    Some(wgpu::VertexBufferLayout {
                        array_stride: VERTEX_STRIDE,
                        step_mode: wgpu::VertexStepMode::Vertex,
                        attributes: &vertex_attributes,
                    }),
                    Some(wgpu::VertexBufferLayout {
                        array_stride: INSTANCE_STRIDE,
                        step_mode: wgpu::VertexStepMode::Instance,
                        attributes: &instance_attributes,
                    }),
                ],
            },
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                cull_mode: None,
                ..Default::default()
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: DEPTH_FORMAT,
                depth_write_enabled: Some(true),
                depth_compare: Some(wgpu::CompareFunction::Less),
                stencil: Default::default(),
                bias: Default::default(),
            }),
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });
        let uniforms = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("world camera"),
            size: UNIFORM_SIZE,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("world camera"),
            layout: &bind_group_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: uniforms.as_entire_binding(),
            }],
        });
        Self {
            format,
            pipeline,
            uniforms,
            bind_group,
            meshes: BTreeMap::new(),
            instances: None,
            instance_capacity: 0,
            depth: None,
            last_uniforms: None,
            last_instances: Vec::new(),
            camera: None,
            pose: None,
            clear: wgpu::Color {
                r: 0.02,
                g: 0.02,
                b: 0.03,
                a: 1.0,
            },
            light: [0.38, 0.62, 0.69],
        }
    }

    /// Drops the cached buffers of `asset`; the next draw uploads it again.
    /// Needed only when a mesh is edited in place without reallocating.
    pub fn invalidate_mesh(&mut self, asset: &str) {
        self.meshes.remove(asset);
    }

    /// Records one pass that clears `target` and draws every node of `scene`
    /// whose asset has a mesh in `meshes`. Nodes without a mesh are skipped.
    pub fn draw(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::Texture,
        scene: &WorldScene,
        meshes: &BTreeMap<String, Mesh>,
    ) {
        debug_assert_eq!(
            target.format(),
            self.format,
            "target format differs from the pipeline's"
        );
        let (width, height) = (target.width().max(1), target.height().max(1));
        self.sync_meshes(device, meshes);

        // Instances grouped per asset: (asset, first instance, count).
        let mut groups: BTreeMap<&str, Vec<[f32; 3]>> = BTreeMap::new();
        let snapshot = scene.snapshot();
        for node in &snapshot {
            if self.meshes.contains_key(&node.asset) {
                groups
                    .entry(node.asset.as_str())
                    .or_default()
                    .push(node.position);
            }
        }
        let mut instances = Vec::with_capacity(snapshot.len() * INSTANCE_FLOATS);
        let mut ranges = Vec::with_capacity(groups.len());
        let (mut min, mut max) = ([f32::INFINITY; 3], [f32::NEG_INFINITY; 3]);
        for (asset, positions) in &groups {
            let mesh = &self.meshes[*asset];
            let tint = if mesh.colored {
                [1.0, 1.0, 1.0, 0.8]
            } else {
                let [r, g, b] = tint(asset).map(srgb_to_linear);
                [r, g, b, 0.3]
            };
            ranges.push((
                *asset,
                (instances.len() / INSTANCE_FLOATS) as u64,
                positions.len() as u64,
            ));
            for position in positions {
                instances.extend_from_slice(position);
                instances.extend_from_slice(&tint);
                for axis in 0..3 {
                    min[axis] = min[axis].min(position[axis] + mesh.min[axis]);
                    max[axis] = max[axis].max(position[axis] + mesh.max[axis]);
                }
            }
        }

        let aspect = width as f32 / height as f32;
        let view_proj = if let Some(pose) = self.pose {
            let (near, far) = self.camera.map_or((0.1, 100.0), |cam| (cam.near, cam.far));
            Camera::view_proj_pose(pose, aspect, near, far)
        } else {
            let camera = self.camera.unwrap_or_else(|| {
                if ranges.is_empty() {
                    Camera::framing([-1.0; 3], [1.0; 3], aspect)
                } else {
                    Camera::framing(min, max, aspect)
                }
            });
            camera.view_proj(aspect)
        };
        let mut uniforms = [0.0; UNIFORM_FLOATS];
        uniforms[..16].copy_from_slice(&view_proj);
        let light = Vec3::from_array(self.light).normalize_or(Vec3::Z);
        uniforms[16..19].copy_from_slice(&light.to_array());
        uniforms[19] = if self.format.is_srgb() { 0.0 } else { 1.0 };
        if self.last_uniforms != Some(uniforms) {
            stage(device, encoder, &self.uniforms, &uniforms);
            self.last_uniforms = Some(uniforms);
        }
        if !instances.is_empty() && instances != self.last_instances {
            let instance_buffer =
                self.instance_buffer(device, instances.len() as u64 / INSTANCE_FLOATS as u64);
            stage(device, encoder, &instance_buffer, &instances);
            self.last_instances = instances;
        }

        let depth = self.depth_view(device, width, height);
        let view = target.create_view(&wgpu::TextureViewDescriptor::default());
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("world pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(self.clear),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &depth,
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Clear(1.0),
                    store: wgpu::StoreOp::Discard,
                }),
                stencil_ops: None,
            }),
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        let Some(instance_buffer) = self.instances.as_ref().filter(|_| !ranges.is_empty()) else {
            return;
        };
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &self.bind_group, &[]);
        for (asset, first, count) in ranges {
            let mesh = &self.meshes[asset];
            pass.set_vertex_buffer(0, mesh.vertices.slice(..));
            // Offset binding instead of a base instance, which GLES 3.0 lacks.
            pass.set_vertex_buffer(
                1,
                instance_buffer.slice(first * INSTANCE_STRIDE..(first + count) * INSTANCE_STRIDE),
            );
            pass.set_index_buffer(mesh.indices.slice(..), wgpu::IndexFormat::Uint32);
            pass.draw_indexed(0..mesh.index_count, 0, 0..count as u32);
        }
    }

    /// Uploads new or changed meshes and forgets the ones no longer offered.
    fn sync_meshes(&mut self, device: &wgpu::Device, meshes: &BTreeMap<String, Mesh>) {
        self.meshes.retain(|asset, _| meshes.contains_key(asset));
        for (asset, mesh) in meshes {
            let source = [
                mesh.positions.as_ptr() as usize,
                mesh.positions.len(),
                mesh.colors.as_ptr() as usize,
                mesh.colors.len(),
                mesh.indices.as_ptr() as usize,
                mesh.indices.len(),
            ];
            if self
                .meshes
                .get(asset)
                .is_some_and(|cached| cached.source == source)
            {
                continue;
            }
            let Some(geometry) = Geometry::build(&mesh.positions, &mesh.colors, &mesh.indices)
            else {
                self.meshes.remove(asset);
                continue;
            };
            let vertices = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("world mesh vertices"),
                contents: bytemuck::cast_slice(&geometry.vertices),
                usage: wgpu::BufferUsages::VERTEX,
            });
            let indices = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("world mesh indices"),
                contents: bytemuck::cast_slice(&geometry.indices),
                usage: wgpu::BufferUsages::INDEX,
            });
            self.meshes.insert(
                asset.clone(),
                MeshBuffers {
                    source,
                    vertices,
                    indices,
                    index_count: geometry.indices.len() as u32,
                    colored: geometry.colored,
                    min: geometry.min,
                    max: geometry.max,
                },
            );
        }
    }

    /// The instance buffer, grown (doubling) to hold `count` instances.
    fn instance_buffer(&mut self, device: &wgpu::Device, count: u64) -> wgpu::Buffer {
        if self.instances.is_none() || self.instance_capacity < count {
            let capacity = count.next_power_of_two().max(16);
            self.instances = Some(device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("world instances"),
                size: capacity * INSTANCE_STRIDE,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }));
            self.instance_capacity = capacity;
            self.last_instances.clear();
        }
        self.instances.clone().expect("created above")
    }

    /// The depth view for a `width` x `height` target, reallocated on resize.
    fn depth_view(&mut self, device: &wgpu::Device, width: u32, height: u32) -> wgpu::TextureView {
        if let Some((texture, view)) = &self.depth
            && texture.width() == width
            && texture.height() == height
        {
            return view.clone();
        }
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("world depth"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: DEPTH_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        self.depth = Some((texture, view.clone()));
        view
    }
}

/// Copies `data` into `destination` through a staging buffer recorded in
/// `encoder`, so no queue is needed.
fn stage(
    device: &wgpu::Device,
    encoder: &mut wgpu::CommandEncoder,
    destination: &wgpu::Buffer,
    data: &[f32],
) {
    let staging = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("world staging"),
        contents: bytemuck::cast_slice(data),
        usage: wgpu::BufferUsages::COPY_SRC,
    });
    encoder.copy_buffer_to_buffer(&staging, 0, destination, 0, (data.len() * 4) as u64);
}

/// Exact IEC 61966-2-1 sRGB-to-linear decode for vertex colors and asset tints.
fn srgb_to_linear(c: f32) -> f32 {
    let x = c.clamp(0.0, 1.0);
    if x <= 0.04045 {
        x / 12.92
    } else {
        ((x + 0.055) / 1.055).powf(2.4)
    }
}

/// A stable pastel colour per asset, so different assets read apart.
fn tint(asset: &str) -> [f32; 3] {
    // FNV-1a.
    let hash = asset.bytes().fold(0x811c_9dc5_u32, |hash, byte| {
        (hash ^ u32::from(byte)).wrapping_mul(0x0100_0193)
    });
    [0, 8, 16].map(|shift| 0.45 + 0.5 * f32::from((hash >> shift) as u8) / 255.0)
}

/// Interleaved vertices (position, smooth normal, linear RGB color) and validated indices.
struct Geometry {
    vertices: Vec<f32>,
    indices: Vec<u32>,
    colored: bool,
    min: [f32; 3],
    max: [f32; 3],
}

impl Geometry {
    /// Area-weighted vertex normals: welded vertices shade smooth, split ones
    /// flat. Triangles with an out-of-range index and a trailing partial
    /// triangle are dropped. `None` when no triangle remains.
    fn build(positions: &[[f32; 3]], colors: &[[u8; 4]], indices: &[u32]) -> Option<Self> {
        let count = positions.len();
        let triangles: Vec<[u32; 3]> = indices
            .chunks_exact(3)
            .map(|t| [t[0], t[1], t[2]])
            .filter(|t| t.iter().all(|&i| (i as usize) < count))
            .collect();
        if triangles.is_empty() {
            return None;
        }
        let mut normals = vec![Vec3::ZERO; count];
        for triangle in &triangles {
            let [a, b, c] = triangle.map(|i| Vec3::from_array(positions[i as usize]));
            let face = (b - a).cross(c - a);
            for &i in triangle {
                normals[i as usize] += face;
            }
        }
        let colored = !colors.is_empty() && colors.len() == count;
        let mut vertices = Vec::with_capacity(count * VERTEX_FLOATS);
        let (mut min, mut max) = ([f32::INFINITY; 3], [f32::NEG_INFINITY; 3]);
        for (i, (position, normal)) in positions.iter().zip(&normals).enumerate() {
            vertices.extend_from_slice(position);
            vertices.extend_from_slice(&normal.normalize_or_zero().to_array());
            let linear = if colored {
                let [r, g, b, _] = colors[i];
                [
                    srgb_to_linear(f32::from(r) / 255.0),
                    srgb_to_linear(f32::from(g) / 255.0),
                    srgb_to_linear(f32::from(b) / 255.0),
                ]
            } else {
                [1.0, 1.0, 1.0]
            };
            vertices.extend_from_slice(&linear);
        }
        for &i in triangles.iter().flatten() {
            let position = positions[i as usize];
            for axis in 0..3 {
                min[axis] = min[axis].min(position[axis]);
                max[axis] = max[axis].max(position[axis]);
            }
        }
        Some(Self {
            vertices,
            indices: triangles.concat(),
            colored,
            min,
            max,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use graffitty_world_core::Node;

    fn quad(half: f32) -> Mesh {
        Mesh {
            positions: vec![
                [-half, -half, 0.0],
                [half, -half, 0.0],
                [half, half, 0.0],
                [-half, half, 0.0],
            ],
            colors: Vec::new(),
            indices: vec![0, 1, 2, 0, 2, 3],
        }
    }

    fn scene(nodes: &[(&str, &str, [f32; 3])]) -> WorldScene {
        let mut scene = WorldScene::default();
        scene.sync(
            &nodes
                .iter()
                .map(|(id, asset, position)| {
                    (
                        (*id).to_owned(),
                        Node {
                            asset: (*asset).to_owned(),
                            position: *position,
                        },
                    )
                })
                .collect(),
        );
        scene
    }

    #[test]
    fn geometry_has_unit_normals_bounds_and_drops_bad_triangles() {
        let mut mesh = quad(1.0);
        mesh.indices.extend_from_slice(&[0, 1, 9, 2]);
        let geometry = Geometry::build(&mesh.positions, &mesh.colors, &mesh.indices).unwrap();
        assert!(!geometry.colored);
        assert_eq!(geometry.indices, vec![0, 1, 2, 0, 2, 3]);
        assert_eq!(
            (geometry.min, geometry.max),
            ([-1.0, -1.0, 0.0], [1.0, 1.0, 0.0])
        );
        for vertex in geometry.vertices.chunks_exact(VERTEX_FLOATS) {
            assert_eq!(&vertex[3..6], &[0.0, 0.0, 1.0]);
            assert_eq!(&vertex[6..9], &[1.0, 1.0, 1.0]);
        }
        let colored = Geometry::build(&mesh.positions, &[[180, 90, 45, 255]; 4], &mesh.indices)
            .unwrap();
        assert!(colored.colored);
        for vertex in colored.vertices.chunks_exact(VERTEX_FLOATS) {
            assert!((vertex[6] - srgb_to_linear(180.0 / 255.0)).abs() < 1e-6);
            assert!((vertex[7] - srgb_to_linear(90.0 / 255.0)).abs() < 1e-6);
            assert!((vertex[8] - srgb_to_linear(45.0 / 255.0)).abs() < 1e-6);
        }
        assert!(Geometry::build(&mesh.positions, &[], &[0, 1]).is_none());
        assert!(Geometry::build(&[], &[], &[0, 1, 2]).is_none());
    }

    #[test]
    fn framing_camera_looks_down_negative_z_and_sees_the_box() {
        let camera = Camera::framing([-1.0, -1.0, -1.0], [1.0, 1.0, 1.0], 2.0);
        assert_eq!(&camera.eye[..2], &[0.0, 0.0]);
        assert!(
            camera.eye[2] > 1.0
                && camera.near < camera.eye[2] - 1.0
                && camera.far > camera.eye[2] + 1.0
        );
        let view_proj = Mat4::from_cols_array(&camera.view_proj(2.0));
        for corner in [
            [-1.0, -1.0, -1.0],
            [1.0, 1.0, 1.0],
            [1.0, -1.0, 1.0],
            [-1.0, 1.0, -1.0],
        ] {
            let clip = view_proj * Vec3::from_array(corner).extend(1.0);
            let ndc = clip.truncate() / clip.w;
            assert!(
                ndc.x.abs() <= 1.0 && ndc.y.abs() <= 1.0 && (0.0..=1.0).contains(&ndc.z),
                "{corner:?} -> {ndc:?}"
            );
        }
        // Nearer to the camera means smaller depth.
        let depth = |z: f32| {
            let clip = view_proj * Vec3::new(0.0, 0.0, z).extend(1.0);
            clip.z / clip.w
        };
        assert!(depth(1.0) < depth(-1.0));
    }

    #[test]
    fn camera_pose_projects_target_to_center_and_applies_roll() {
        let base = CameraPose {
            eye: [3.0, 2.0, 4.0],
            target: [-1.0, 0.5, -6.0],
            roll: 0.0,
            fov_y: Some(0.9),
        };
        let vp = Mat4::from_cols_array(&Camera::view_proj_pose(base, 1.5, 0.1, 100.0));
        let clip = vp * Vec3::from_array(base.target).extend(1.0);
        let ndc = clip.truncate() / clip.w;
        assert!(
            ndc.x.abs() < 1e-5 && ndc.y.abs() < 1e-5,
            "target should map to center: {ndc:?}"
        );
        assert!((0.0..=1.0).contains(&ndc.z));

        // Rolling 90 degrees rotates a point directly above the target horizontally.
        let rolled = CameraPose {
            roll: std::f32::consts::FRAC_PI_2,
            ..base
        };
        let vp_rolled = Mat4::from_cols_array(&Camera::view_proj_pose(rolled, 1.0, 0.1, 100.0));
        let above = Vec3::from_array(base.target) + Vec3::Y;
        let p0 = {
            let c = vp * above.extend(1.0);
            c.truncate() / c.w
        };
        let p1 = {
            let c = vp_rolled * above.extend(1.0);
            c.truncate() / c.w
        };
        assert!(p0.y > 0.01 && p0.x.abs() < 1e-4);
        assert!(
            p1.x.abs() > 0.01 && p1.y.abs() < 0.05,
            "rolled point should rotate sideways: {p1:?}"
        );
    }

    #[test]
    fn assets_get_distinct_stable_tints() {
        assert_eq!(tint("a-near"), tint("a-near"));
        assert_ne!(tint("a-near"), tint("b-far"));
    }

    /// A device with WebGL2 / GLES 3.0 limits, or `None` without a GPU.
    fn gles_limited_device() -> Option<(wgpu::Device, wgpu::Queue)> {
        crate::test_gpu::gles_limited_device(Some("world render test"))
    }

    const SIZE: u32 = 64;

    /// Renders one frame into `format` and reads back RGBA8 pixels.
    fn render_with_format(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        renderer: &mut Renderer,
        format: wgpu::TextureFormat,
        scene: &WorldScene,
        meshes: &BTreeMap<String, Mesh>,
    ) -> Vec<u8> {
        let target = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("world test target"),
            size: wgpu::Extent3d {
                width: SIZE,
                height: SIZE,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let readback = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("world test readback"),
            size: u64::from(SIZE * SIZE * 4),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder =
            device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });
        renderer.draw(device, &mut encoder, &target, scene, meshes);
        encoder.copy_texture_to_buffer(
            target.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &readback,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(SIZE * 4),
                    rows_per_image: Some(SIZE),
                },
            },
            wgpu::Extent3d {
                width: SIZE,
                height: SIZE,
                depth_or_array_layers: 1,
            },
        );
        let submission = queue.submit([encoder.finish()]);
        let (sender, receiver) = std::sync::mpsc::channel();
        readback
            .slice(..)
            .map_async(wgpu::MapMode::Read, move |result| {
                let _ = sender.send(result);
            });
        device
            .poll(wgpu::PollType::Wait {
                submission_index: Some(submission),
                timeout: Some(std::time::Duration::from_secs(30)),
            })
            .expect("GPU wait");
        receiver
            .recv()
            .expect("map callback")
            .expect("map readback");
        let pixels = readback
            .slice(..)
            .get_mapped_range()
            .expect("mapped")
            .to_vec();
        readback.unmap();
        pixels
    }

    /// Renders one frame and reads back RGBA8 pixels.
    fn render(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        renderer: &mut Renderer,
        scene: &WorldScene,
        meshes: &BTreeMap<String, Mesh>,
    ) -> Vec<u8> {
        render_with_format(
            device,
            queue,
            renderer,
            wgpu::TextureFormat::Rgba8Unorm,
            scene,
            meshes,
        )
    }

    fn pixel(pixels: &[u8], x: u32, y: u32) -> [u8; 4] {
        let at = ((y * SIZE + x) * 4) as usize;
        [pixels[at], pixels[at + 1], pixels[at + 2], pixels[at + 3]]
    }

    #[test]
    fn courtyard_scripts_stream_real_geometry_during_flight() {
        use crate::runtime::{COURTYARD, Runtime, courtyard_mesh};
        let Some((device, queue)) = gles_limited_device() else {
            eprintln!("skipped: no GPU adapter");
            return;
        };
        let mut renderer = Renderer::new(&device, wgpu::TextureFormat::Rgba8Unorm);
        renderer.camera = Some(crate::runtime::courtyard_camera(1.));
        renderer.clear = wgpu::Color::BLACK;
        let mut world = Runtime::from_trusted_source(COURTYARD, true).unwrap();
        let frame = |renderer: &mut Renderer, world: &Runtime| {
            render(&device, &queue, renderer, world.scene(), world.meshes())
        };
        let coverage = |image: &[u8]| image.chunks_exact(4).filter(|p| p[0] != 0).count();
        world.tick(0., 0.).unwrap();
        let request = world.request().unwrap();
        world
            .complete(request, courtyard_mesh("tower.glb"))
            .unwrap();
        let far = frame(&mut renderer, &world);
        assert!(coverage(&far) > 0);
        world.tick(0.1, 1.).unwrap();
        let near = frame(&mut renderer, &world);
        assert!(coverage(&near) > coverage(&far));
        let request = world.request().unwrap();
        world.complete(request, courtyard_mesh("roof.glb")).unwrap();
        let detailed = frame(&mut renderer, &world);
        assert!(coverage(&detailed) > coverage(&near));
        world.tick(0.1, 0.).unwrap();
        assert_eq!(frame(&mut renderer, &world), far);
        eprintln!(
            "Courtyard pixels distant {}, close {}, roof {}",
            coverage(&far),
            coverage(&near),
            coverage(&detailed)
        );
    }

    #[test]
    fn ferry_camera_changes_the_rendered_view_without_moving_the_meshes() {
        use crate::runtime::{Runtime, SKY_FERRY, courtyard_mesh};
        let Some((device, queue)) = gles_limited_device() else {
            eprintln!("skipped: no GPU adapter");
            return;
        };
        let mut renderer = Renderer::new(&device, wgpu::TextureFormat::Rgba8Unorm);
        renderer.clear = wgpu::Color::BLACK;
        renderer.camera = Some(crate::runtime::courtyard_camera(1.));
        let mut world = Runtime::from_trusted_source(SKY_FERRY, true).unwrap();
        world.tick(0.1, 0.5).unwrap();
        let request = world.request().unwrap();
        let mesh = courtyard_mesh(&request.asset);
        world.complete(request, mesh).unwrap();
        let draw = |renderer: &mut Renderer| {
            render(&device, &queue, renderer, world.scene(), world.meshes())
        };
        let fixed = draw(&mut renderer);
        renderer.pose = world.camera();
        let authored = draw(&mut renderer);
        assert!(authored.chunks_exact(4).any(|pixel| pixel[0] > 0));
        assert_ne!(authored, fixed);
        renderer.pose = None;
        assert_eq!(draw(&mut renderer), fixed);
    }

    #[test]
    fn headless_gpu_draws_lit_meshes_with_depth() {
        let Some((device, queue)) = gles_limited_device() else {
            eprintln!("skipped: no GPU adapter");
            return;
        };
        let mut renderer = Renderer::new(&device, wgpu::TextureFormat::Rgba8Unorm);
        renderer.clear = wgpu::Color::BLACK;
        let meshes: BTreeMap<String, Mesh> = [
            ("a-near".to_owned(), quad(0.5)),
            ("b-far".to_owned(), quad(2.0)),
        ]
        .into();
        let background = [0, 0, 0, 255];

        // Automatic camera: the lit quad covers the centre, the corners stay clear.
        let alone = render(
            &device,
            &queue,
            &mut renderer,
            &scene(&[("a", "a-near", [0.0; 3])]),
            &meshes,
        );
        let lit = pixel(&alone, SIZE / 2, SIZE / 2);
        assert_ne!(lit, background);
        assert!(lit[..3].iter().any(|&c| c > 60), "shaded too dark: {lit:?}");
        for (x, y) in [(0, 0), (SIZE - 1, 0), (0, SIZE - 1), (SIZE - 1, SIZE - 1)] {
            assert_eq!(pixel(&alone, x, y), background, "corner ({x}, {y})");
        }

        // A fixed camera. "b-far" sorts after "a-near", so it draws later:
        // only the depth test keeps the nearer quad in front.
        renderer.camera = Some(Camera {
            eye: [0.0, 0.0, 6.0],
            fov_y: AUTO_FOV_Y,
            near: 0.1,
            far: 100.0,
        });
        let near_only = render(
            &device,
            &queue,
            &mut renderer,
            &scene(&[("a", "a-near", [0.0, 0.0, 1.0])]),
            &meshes,
        );
        let far_only = render(
            &device,
            &queue,
            &mut renderer,
            &scene(&[("b", "b-far", [0.0; 3])]),
            &meshes,
        );
        let both = render(
            &device,
            &queue,
            &mut renderer,
            &scene(&[("a", "a-near", [0.0, 0.0, 1.0]), ("b", "b-far", [0.0; 3])]),
            &meshes,
        );
        let centre = |pixels: &[u8]| pixel(pixels, SIZE / 2, SIZE / 2);
        assert_ne!(centre(&near_only), centre(&far_only));
        assert_eq!(centre(&both), centre(&near_only));
        // Outside the small quad (x 24..40) the big one (x 7..57) shows.
        assert_eq!(pixel(&both, 14, SIZE / 2), pixel(&far_only, 14, SIZE / 2));
        assert_ne!(pixel(&both, 14, SIZE / 2), background);

        // Moving a node reuses the cached mesh buffers.
        let cached = renderer.meshes["a-near"].vertices.clone();
        render(
            &device,
            &queue,
            &mut renderer,
            &scene(&[("a", "a-near", [0.5, 0.0, 1.0])]),
            &meshes,
        );
        assert!(renderer.meshes["a-near"].vertices == cached);
    }

    #[test]
    fn headless_gpu_draws_vertex_colors_with_mild_shading_in_non_srgb_target() {
        let Some((device, queue)) = gles_limited_device() else {
            eprintln!("skipped: no GPU adapter");
            return;
        };
        let srgb_color = [180u8, 90, 45, 255];
        let mut colored_quad = quad(1.0);
        colored_quad.colors = vec![srgb_color; 4];

        let linear_to_srgb_u8 = |l: f32| -> u8 {
            let x = l.clamp(0.0, 1.0);
            let s = if x <= 0.0031308 {
                x * 12.92
            } else {
                1.055 * x.powf(1.0 / 2.4) - 0.055
            };
            (s * 255.0).round() as u8
        };

        let meshes: BTreeMap<String, Mesh> = [
            ("alpha-asset".to_owned(), colored_quad.clone()),
            ("beta-asset".to_owned(), colored_quad),
        ]
        .into();

        // Non-sRGB target (`Rgba8Unorm`) must output accurate sRGB bytes.
        let mut unorm = Renderer::new(&device, wgpu::TextureFormat::Rgba8Unorm);
        unorm.clear = wgpu::Color::BLACK;
        unorm.light = [0.0, 0.0, 1.0]; // Head-on: lambert = 1.0 -> shade = 1.0.
        let head_on_a = render(
            &device,
            &queue,
            &mut unorm,
            &scene(&[("n", "alpha-asset", [0.0; 3])]),
            &meshes,
        );
        let head_on_b = render(
            &device,
            &queue,
            &mut unorm,
            &scene(&[("n", "beta-asset", [0.0; 3])]),
            &meshes,
        );
        let px_a = pixel(&head_on_a, SIZE / 2, SIZE / 2);
        let px_b = pixel(&head_on_b, SIZE / 2, SIZE / 2);
        assert_eq!(px_a, px_b, "asset hash tint must not override vertex colors");
        for c in 0..3 {
            assert!(
                px_a[c].abs_diff(srgb_color[c]) <= 1,
                "channel {c}: got {px_a:?}, expected {srgb_color:?}"
            );
        }
        assert_eq!(px_a[3], 255);

        // Grazing light: lambert = 0.0 -> mild 0.8 linear shading (not 0.3 GLB shading).
        unorm.light = [1.0, 0.0, 0.0];
        let grazing = render(
            &device,
            &queue,
            &mut unorm,
            &scene(&[("n", "alpha-asset", [0.0; 3])]),
            &meshes,
        );
        let px_grazing = pixel(&grazing, SIZE / 2, SIZE / 2);
        let expected_grazing = [0, 1, 2].map(|c| {
            linear_to_srgb_u8(srgb_to_linear(f32::from(srgb_color[c]) / 255.0) * 0.8)
        });
        for c in 0..3 {
            assert!(
                px_grazing[c].abs_diff(expected_grazing[c]) <= 1,
                "grazing channel {c}: got {px_grazing:?}, expected {expected_grazing:?}"
            );
        }

        // An sRGB target (`Rgba8UnormSrgb`) must produce identical stored sRGB bytes.
        let mut srgb = Renderer::new(&device, wgpu::TextureFormat::Rgba8UnormSrgb);
        srgb.clear = wgpu::Color::BLACK;
        srgb.light = [1.0, 0.0, 0.0];
        let grazing_srgb = render_with_format(
            &device,
            &queue,
            &mut srgb,
            wgpu::TextureFormat::Rgba8UnormSrgb,
            &scene(&[("n", "alpha-asset", [0.0; 3])]),
            &meshes,
        );
        let px_srgb = pixel(&grazing_srgb, SIZE / 2, SIZE / 2);
        for c in 0..3 {
            assert!(
                px_srgb[c].abs_diff(px_grazing[c]) <= 1,
                "sRGB vs Unorm mismatch channel {c}: {px_srgb:?} vs {px_grazing:?}"
            );
        }
    }
}
