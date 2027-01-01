// Modified for gpui-pre (snapshot of zed@d2a4fb6): adapt device queues and sRGB detection to wgpu 30.0.1.
use crate::{CompositorGpuHint, DeviceErrorState, WgpuAtlas, WgpuContext};
use anyhow::{Context as _, Result};
use bytemuck::{Pod, Zeroable};
use collections::FxHashMap;
use gpui::{
    AtlasTextureId, Background, Bounds, DevicePixels, GpuSpecs, Path, Point, PrimitiveBatch,
    QuadComposite, ScaledPixels, Scene, Size, get_gamma_correction_ratios,
};
use log::warn;
#[cfg(not(target_family = "wasm"))]
use raw_window_handle::{HasDisplayHandle, HasWindowHandle};
use smallvec::SmallVec;
use std::cell::RefCell;
use std::num::NonZeroU64;
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;

#[cfg(not(target_family = "wasm"))]
mod frame_retry;
mod corner_mask;
mod instances;
mod direct_upload;
mod linear_bridge;
mod linear_group;
mod offscreen;
mod profile;
pub(crate) use direct_upload::supported as direct_upload_supported;
use instances::{InstanceArray, InstanceBinding, InstanceData};
use profile::{Clock, OnScreen, Profile};
#[cfg(feature = "render-counts")]
pub use profile::{PROFILE_LEN, PROFILE_NAMES, take_profile};
use linear_group::{GroupScratch, Step, frame_steps, linear_grouping, sampled_parts, sampled_sprite_parts};

const MAX_INSTANCE_BUFFER_SIZE: u64 = 256 * 1024 * 1024;

const INSTANCE_TEXTURE_TEXEL_SIZE: u64 = 16;

/// Shader variant for backends with storage buffer support: the shared shader
/// logic plus the storage-buffer instance transport.
const STORAGE_BUFFER_SHADERS: &str = concat!(
    include_str!("shaders.wgsl"),
    include_str!("shaders_storage.wgsl"),
);

/// Shader variant for WebGL2, which has no storage buffers: the shared shader
/// logic plus the texture-based instance transport.
const WEBGL_SHADERS: &str = concat!(
    include_str!("shaders.wgsl"),
    include_str!("shaders_webgl.wgsl"),
);

/// Subpixel text rendering requires dual-source blending, which WebGL2 lacks, so
/// this variant only ever runs with the storage-buffer transport. The `enable`
/// directive must precede all declarations.
const SUBPIXEL_SHADERS: &str = concat!(
    "enable dual_source_blending;\n",
    include_str!("shaders.wgsl"),
    include_str!("shaders_storage.wgsl"),
    include_str!("shaders_subpixel.wgsl"),
);

/// Graffitty bench: renderer work while drawing frames and filtered layers.
#[derive(Clone, Copy)]
pub(crate) enum Count {
    Submit,
    BufferWrite,
    BindGroup,
    Texture,
}

#[cfg(feature = "render-counts")]
thread_local! {
    static RENDER_COUNTS: std::cell::Cell<[u64; 4]> = const { std::cell::Cell::new([0; 4]) };
}

#[inline(always)]
pub(crate) fn count(kind: Count, n: u64) {
    #[cfg(feature = "render-counts")]
    RENDER_COUNTS.with(|counts| {
        let mut all = counts.get();
        all[kind as usize] += n;
        counts.set(all);
    });
    #[cfg(not(feature = "render-counts"))]
    let _ = (kind, n);
}

/// This thread's queue submits, buffer writes (`write_buffer` and
/// `write_buffer_with`), bind groups created and textures created by
/// the renderer since the last call. Direct calls by custom filters through
/// `LayerCommands` are outside these counts. Reading resets the counters.
#[cfg(feature = "render-counts")]
pub fn take_render_counts() -> [u64; 4] {
    RENDER_COUNTS.with(|counts| counts.replace([0; 4]))
}

/// Graffitty bench: how frames used render passes.
#[derive(Clone, Copy)]
#[cfg_attr(not(feature = "render-counts"), allow(dead_code))]
pub(crate) enum PassCount {
    /// Render passes begun: main, continued and path rasterization.
    Pass,
    /// Passes continued on a target's sRGB view.
    LinearPass,
    /// LinearLight quad runs, before grouping.
    LinearRun,
    /// Nanoseconds spent grouping LinearLight runs.
    GroupNanos,
    /// Frames that left grouping at its work or edge budget.
    GroupSkipped,
}

#[cfg(feature = "render-counts")]
thread_local! {
    static PASS_COUNTS: std::cell::Cell<[u64; 5]> = const { std::cell::Cell::new([0; 5]) };
}

#[inline(always)]
pub(crate) fn count_pass(kind: PassCount, n: u64) {
    #[cfg(feature = "render-counts")]
    PASS_COUNTS.with(|counts| {
        let mut all = counts.get();
        all[kind as usize] += n;
        counts.set(all);
    });
    #[cfg(not(feature = "render-counts"))]
    let _ = (kind, n);
}

/// This thread's [`PassCount`]s since the last call, in declaration order:
/// passes, sRGB-view passes, LinearLight runs, grouping nanoseconds,
/// frames over the grouping budget. Reading resets them.
#[cfg(feature = "render-counts")]
pub fn take_pass_counts() -> [u64; 5] {
    PASS_COUNTS.with(|counts| counts.replace([0; 5]))
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct GlobalParams {
    viewport_size: [f32; 2],
    premultiplied_alpha: u32,
    _pad: u32,
    /// Graffitty: where the scene starts, see [`WgpuRenderer::set_content_origin`].
    content_origin: [f32; 2],
    // GLES uniform bindings must occupy whole 16-byte slots.
    _origin_pad: [u32; 2],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct PodBounds {
    origin: [f32; 2],
    size: [f32; 2],
}

impl From<Bounds<ScaledPixels>> for PodBounds {
    fn from(bounds: Bounds<ScaledPixels>) -> Self {
        Self {
            origin: [bounds.origin.x.0, bounds.origin.y.0],
            size: [bounds.size.width.0, bounds.size.height.0],
        }
    }
}

/// Graffitty: one filtered layer's composite (`fs_layer`).
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct LayerParams {
    bounds: PodBounds,
    content_mask: PodBounds,
    clip: PodBounds,
    /// The part of the texture shown over `bounds`, in texels.
    region: [f32; 4],
    texture_size: [f32; 2],
    opacity: f32,
    clip_radius: f32,
    matte: [f32; 4],
}

/// Graffitty: a filtered layer's texture (see [`gpui::LayerTexture`]): a
/// window-sized render of the layer, of which `region` (texels) covers the
/// layer's bounds when composited.
#[derive(Clone)]
pub struct WgpuLayer {
    // Retain the original handle for copy-on-write producers.
    sampling: Option<(gpui::LayerTexture, [f32; 4])>,
    texture: std::rc::Rc<wgpu::Texture>,
    view: wgpu::TextureView,
    region: [f32; 4],
    device: Arc<wgpu::Device>,
    binding: Rc<RefCell<Option<(wgpu::BindGroupLayout, wgpu::BindGroup)>>>,
    errors: Arc<DeviceErrorState>,
}

impl WgpuLayer {
    pub fn extent(&self) -> [u32; 2] { [self.texture.width(), self.texture.height()] }

    /// Composite premultiplied ink in linear light. `region` is in source texels.
    pub fn project_ink(
        source: gpui::LayerTexture,
        region: [f32; 4],
        background: [f32; 3],
    ) -> gpui::LayerTexture {
        let Some(mut layer) = source.get::<Self>().cloned() else { return source };
        let [r, g, b] = background;
        layer.region = region;
        layer.sampling = Some((source, [r, g, b, 1.]));
        gpui::LayerTexture::new(layer)
    }

    pub fn device_lost(&self) -> bool {
        self.errors.device_lost()
    }
}

/// Command buffers for pane-local captures. Queue writes run before every
/// command buffer in a submission, so captures share no instance ranges.
#[derive(Default)]
struct Captures {
    commands: RefCell<Vec<wgpu::CommandBuffer>>,
    end: std::cell::Cell<u64>,
    /// Graffitty: direct instance slots; `end` covers staging only.
    direct: RefCell<direct_upload::DirectRing>,
}

impl Captures {
    fn flush(&self, queue: &wgpu::Queue) {
        if !self.commands.borrow().is_empty() || self.direct.borrow().has_open() {
            self.submit(queue, None);
        }
    }

    fn submit(&self, queue: &wgpu::Queue, last: Option<wgpu::CommandBuffer>) {
        self.end.set(0);
        // Mapped buffers cannot be submitted.
        let unmap = Clock::start();
        let closed = self.direct.borrow_mut().close();
        unmap.stop(Profile::RemapNanos);
        count(Count::Submit, 1);
        let submit = Clock::start();
        queue.submit(self.commands.borrow_mut().drain(..).chain(last));
        submit.stop(Profile::SubmitNanos);
        let remap = Clock::start();
        self.direct.borrow_mut().reopen(closed);
        remap.stop(Profile::RemapNanos);
    }
}

struct LayerCopy {
    // Crops share the source Rc. A previous frame can keep it alive.
    patch: Option<std::rc::Weak<wgpu::Texture>>,
    source: wgpu::Texture,
    target: wgpu::Texture,
    y: u32,
}

/// Graffitty: what a wgpu [`gpui::LayerFilter`] gets as its commands: the
/// renderer's device and queue, for passes of the filter's own.
pub struct LayerCommands {
    // Only a fresh render target has the descriptor required for reuse.
    capture: Option<Rc<wgpu::Texture>>,
    /// Surface format for passes that generate their own content.
    pub target_format: wgpu::TextureFormat,
    /// True when a filter can render to and linearly sample half-float color.
    pub filterable_rgba16float_target: bool,
    /// The adapter can blend filtered half-float layers and sample an R32Float render target.
    pub float_layer_blending: bool,
    /// Graffitty: the sRGB view format LinearLight paths rasterize through
    /// and GPUI's path sample count, when they render through an sRGB view
    /// of `target_format`. `None` (no such view): a pass that must match
    /// GPUI's paths declines (`WgpuRendererCore::linear_path`).
    pub linear_path: Option<(wgpu::TextureFormat, u32)>,
    device: Arc<wgpu::Device>,
    captures: Rc<Captures>,
    copies: Rc<RefCell<Vec<LayerCopy>>>,
    errors: Arc<DeviceErrorState>,
    queue: Arc<wgpu::Queue>,
}

impl LayerCommands {
    pub fn device(&self) -> &wgpu::Device {
        &self.device
    }

    pub fn queue(&self) -> &wgpu::Queue {
        self.captures.flush(&self.queue);
        &self.queue
    }

    /// Copy this source into rows of a retained layer before the next GPUI
    /// render pass. The destination must only be consumed by that pass or
    /// later ones. Standalone GPU filters submit their own work immediately.
    pub fn copy_rows_before_draw(&self, source: &wgpu::Texture, target: &wgpu::Texture, y: u32) {
        self.copies.borrow_mut().push(LayerCopy {
            source: source.clone(), target: target.clone(), y, patch: None,
        });
    }

    /// Queue a temporary damage strip. Only use this when the filter does
    /// not retain any raw texture or view handles to the captured strip.
    pub fn copy_patch_before_draw(
        &self, patch: &gpui::LayerTexture, target: &wgpu::Texture, y: u32,
    ) -> Option<()> {
        let layer = patch.get::<WgpuLayer>()?;
        if !Rc::ptr_eq(self.capture.as_ref()?, &layer.texture) { return None; }
        self.copies.borrow_mut().push(LayerCopy {
            source: (*layer.texture).clone(), target: target.clone(), y,
            patch: Some(Rc::downgrade(&layer.texture)),
        });
        Some(())
    }

    /// A layer's whole texture (premultiplied, the surface's format).
    pub fn texture<'a>(&self, layer: &'a gpui::LayerTexture) -> Option<&'a wgpu::Texture> {
        let layer = layer.get::<WgpuLayer>()?;
        (layer.device == self.device).then_some(&layer.texture)
    }

    /// `texture` (premultiplied, sampleable) shown whole over the layer's bounds.
    pub fn layer(&self, texture: wgpu::Texture) -> gpui::LayerTexture {
        self.shared_layer(std::rc::Rc::new(texture))
    }

    /// Retains the pool's texture until every scene referencing it, including crops, is released.
    pub fn shared_layer(&self, texture: std::rc::Rc<wgpu::Texture>) -> gpui::LayerTexture {
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let region = [0., 0., texture.width() as f32, texture.height() as f32];
        gpui::LayerTexture::new(WgpuLayer {
            sampling: None,
            texture, view, region, device: self.device.clone(), binding: Default::default(), errors: self.errors.clone(),
        })
    }

    /// `texture` with only `region` (x, y, width, height in device pixels of
    /// the window) stretched over the layer's bounds: drawing a smaller
    /// region magnifies it, a larger one shrinks it.
    pub fn crop(&self, texture: &gpui::LayerTexture, region: [f32; 4]) -> Option<gpui::LayerTexture> {
        let layer = texture.get::<WgpuLayer>()?;
        Some(
            gpui::LayerTexture::new(WgpuLayer {
                sampling: layer.sampling.clone(),
                texture: layer.texture.clone(), view: layer.view.clone(), region,
                device: layer.device.clone(), binding: layer.binding.clone(), errors: layer.errors.clone(),
            })
            .with_linear_light(texture.is_linear_light()),
        )
    }
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct SurfaceParams {
    bounds: PodBounds,
    content_mask: PodBounds,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct GammaParams {
    gamma_ratios: [f32; 4],
    grayscale_enhanced_contrast: f32,
    subpixel_enhanced_contrast: f32,
    is_bgr: u32,
    _pad: u32,
}

impl GammaParams {
    /// The text uniform the sprite shaders read. Uploads compare bytes each
    /// frame, so a changed platform contrast reaches the next frame.
    fn new(params: &RenderingParameters, is_bgr: bool) -> Self {
        Self {
            gamma_ratios: params.gamma_ratios,
            grayscale_enhanced_contrast: params.grayscale_enhanced_contrast,
            subpixel_enhanced_contrast: params.subpixel_enhanced_contrast,
            is_bgr: is_bgr as u32,
            _pad: 0,
        }
    }
}

#[derive(Clone, Debug)]
#[repr(C)]
struct PathSprite {
    bounds: Bounds<ScaledPixels>,
}

#[derive(Clone, Debug)]
#[repr(C)]
struct PathRasterizationVertex {
    xy_position: Point<ScaledPixels>,
    st_position: Point<f32>,
    style: u32,
    pad: u32,
}

#[derive(Clone, Debug)]
#[repr(C)]
struct PathStyle {
    color: Background,
    bounds: Bounds<ScaledPixels>,
}

#[derive(Clone)]
pub struct WgpuSurfaceConfig {
    pub size: Size<DevicePixels>,
    pub transparent: bool,
    /// Preferred presentation mode. When `Some`, the renderer will use this
    /// mode if supported by the surface, falling back to `Fifo`.
    /// When `None`, defaults to `Fifo` (VSync).
    ///
    /// Mobile platforms may prefer `Mailbox` (triple-buffering) to avoid
    /// blocking in `get_current_texture()` during lifecycle transitions.
    pub preferred_present_mode: Option<wgpu::PresentMode>,
}

struct WgpuPipelines {
    quads: wgpu::RenderPipeline,
    shadows: wgpu::RenderPipeline,
    path_rasterization: wgpu::RenderPipeline,
    paths: wgpu::RenderPipeline,
    underlines: wgpu::RenderPipeline,
    mono_sprites: wgpu::RenderPipeline,
    subpixel_sprites: Option<wgpu::RenderPipeline>,
    poly_sprites: wgpu::RenderPipeline,
    #[allow(dead_code)]
    surfaces: wgpu::RenderPipeline,
    layers: wgpu::RenderPipeline,
    /// Graffitty: `QuadComposite::BlurredBackdrop` quads (`fs_backdrop`).
    backdrop: wgpu::RenderPipeline,
    /// Graffitty: `QuadComposite::OpaqueAlpha` quads (`fs_opaque_alpha`).
    opaque_alpha: wgpu::RenderPipeline,
    /// Graffitty: `QuadComposite::LinearLight` quads (`fs_linear_quad`),
    /// drawn through the target's sRGB view. `None` without one.
    linear_quads: Option<wgpu::RenderPipeline>,
    /// Graffitty: LinearLight quads on a target without an sRGB view, over
    /// a copy of the pixels they write (`fs_linear_quad_sampled`). Built on
    /// the first such run (`linear_quads_sampled`), from `module`, so
    /// adapters with an sRGB view never compile it.
    linear_quads_sampled: Option<wgpu::RenderPipeline>,
    module: wgpu::ShaderModule,
    /// Graffitty: LinearLight paths rasterize into the intermediate's sRGB
    /// view (`fs_path_rasterization_linear`) and composite through the
    /// target's (`fs_path_linear`). `None` without them.
    linear_path_rasterization: Option<wgpu::RenderPipeline>,
    linear_paths: Option<wgpu::RenderPipeline>,
    /// Graffitty: without the target's sRGB view, the composite over a copy
    /// of the pixels it writes (`fs_path_linear_sampled`).
    linear_paths_sampled: Option<wgpu::RenderPipeline>,
    /// Graffitty: filtered layers that captured `QuadComposite::LinearLight`
    /// content (`fs_linear_layer` through the target's sRGB view, or
    /// `fs_linear_layer_sampled` over a destination copy without one).
    linear_layers: Option<wgpu::RenderPipeline>,
    linear_layers_sampled: Option<wgpu::RenderPipeline>,
}

struct WgpuBindGroupLayouts {
    globals: wgpu::BindGroupLayout,
    instances: wgpu::BindGroupLayout,
    texture: wgpu::BindGroupLayout,
    surfaces: wgpu::BindGroupLayout,
}

/// Shared GPU context reference, used to coordinate device recovery across multiple windows.
pub type GpuContext = Rc<RefCell<Option<WgpuContext>>>;

// A terminal strip, a full pane and the window can alternate every frame.
const VIEWPORT_SLOTS: usize = 3;

/// The renderer binds a separate aligned range for each recent viewport.
/// Gamma and path data are shared across passes.
#[derive(Default)]
struct FrameUniforms {
    scene: [Option<GlobalParams>; VIEWPORT_SLOTS],
    next: usize,
    current: usize,
    paths: Option<GlobalParams>,
    gamma: Option<GammaParams>,
}

fn upload_uniform<T: Pod>(
    captures: &Captures,
    queue: &wgpu::Queue,
    buffer: &wgpu::Buffer,
    offset: u64,
    last: &mut Option<T>,
    value: T,
) {
    let bytes = bytemuck::bytes_of(&value);
    if last.as_ref().is_some_and(|old| bytemuck::bytes_of(old) == bytes) {
        return;
    }
    captures.flush(queue);
    queue.write_buffer(buffer, offset, bytes);
    count(Count::BufferWrite, 1);
    *last = Some(value);
}

/// GPU resources that must be dropped together during device recovery.
struct WgpuResources {
    device: Arc<wgpu::Device>,
    queue: Arc<wgpu::Queue>,
    pipelines: WgpuPipelines,
    bind_group_layouts: WgpuBindGroupLayouts,
    atlas_sampler: wgpu::Sampler,
    atlas_texture_bind_groups: FxHashMap<AtlasTextureId, CachedTextureBindGroup>,
    captures: Rc<Captures>,
    layer_copies: Rc<RefCell<Vec<LayerCopy>>>,
    patches: PatchTextures,
    globals_buffer: wgpu::Buffer,
    uniforms: FrameUniforms,
    globals_bind_groups: [wgpu::BindGroup; VIEWPORT_SLOTS],
    path_globals_bind_group: wgpu::BindGroup,
    instance_data: InstanceData,
    instance_bind_group: Option<wgpu::BindGroup>,
    /// Graffitty: the size the path targets below are made for. Each kind
    /// is made on the first path group that needs it.
    path_size: Option<(u32, u32)>,
    path_intermediate_texture: Option<wgpu::Texture>,
    path_intermediate_view: Option<(wgpu::TextureView, wgpu::BindGroup)>,
    path_msaa_texture: Option<wgpu::Texture>,
    path_msaa_view: Option<wgpu::TextureView>,
    /// Graffitty: the intermediate's sRGB view and binding, and an sRGB
    /// multisample target, made on the first LinearLight path group.
    /// Without view formats the view is of `path_intermediate_srgb`.
    path_intermediate_linear: Option<(wgpu::TextureView, wgpu::BindGroup)>,
    path_msaa_linear: Option<(wgpu::Texture, wgpu::TextureView)>,
    path_intermediate_srgb: Option<wgpu::Texture>,
    /// Graffitty: the frame copy backdrop quads sample, made on first use.
    backdrop: Option<crate::wgpu_backdrop::Backdrop>,
    /// Graffitty: the target copy `fs_linear_quad_sampled` reads, target
    /// sized; each part of a LinearLight run copies only what it writes.
    linear_copy: Option<(wgpu::Texture, wgpu::BindGroup)>,
    /// Graffitty: batched sRGB shader bridge for overlapping LinearLight quad
    /// runs on sampleable targets without an sRGB view (GLES, WebGL).
    linear_bridge: Option<linear_bridge::LinearBridge>,
    /// Graffitty: the offscreen frame for LinearLight scenes a surface
    /// cannot blend in place, and its present pipeline; made on first use.
    offscreen: Option<offscreen::OffscreenFrame>,
    present: Option<offscreen::Present>,
}

/// A strip can still be the source of a pending copy when the next
/// capture starts. Alternate two strips within one shared pixel budget.
#[derive(Default)]
struct PatchTextures(Vec<wgpu::Texture>);

impl PatchTextures {
    const PIXELS: u64 = 128 * 1024;

    fn take(&mut self, width: u32, height: u32, format: wgpu::TextureFormat) -> Option<wgpu::Texture> {
        let i = self.0.iter().position(|t| {
            t.width() == width && t.height() == height && t.format() == format
        })?;
        Some(self.0.remove(i))
    }

    fn recycle(&mut self, texture: wgpu::Texture) {
        let pixels = |t: &wgpu::Texture| u64::from(t.width()) * u64::from(t.height());
        let size = pixels(&texture);
        if size > Self::PIXELS { return; }
        if self.0.len() == 2 { self.0.remove(0); }
        if self.0.first().is_some_and(|t| pixels(t) + size > Self::PIXELS) {
            self.0.clear();
        }
        self.0.push(texture);
    }
}

struct CachedTextureBindGroup {
    texture_generation: u64,
    bind_group: wgpu::BindGroup,
}

impl WgpuResources {
    fn scene_binding(&self) -> &wgpu::BindGroup {
        &self.globals_bind_groups[self.uniforms.current]
    }

    fn invalidate_intermediate_textures(&mut self) {
        self.captures.flush(&self.queue);
        self.patches.0.clear();
        self.drop_path_targets();
        self.backdrop = None;
        self.linear_copy = None;
        if let Some(bridge) = self.linear_bridge.as_mut() {
            bridge.clear_scratch();
        }
        self.offscreen = None;
    }

    /// Graffitty: every path target, normal and LinearLight, and their size.
    fn drop_path_targets(&mut self) {
        self.path_size = None;
        self.path_intermediate_texture = None;
        self.path_intermediate_view = None;
        self.path_msaa_texture = None;
        self.path_msaa_view = None;
        self.path_intermediate_linear = None;
        self.path_msaa_linear = None;
        self.path_intermediate_srgb = None;
    }

    /// Also releases the direct instance slots. Resizes keep them: instance
    /// data does not depend on the target size.
    fn trim(&mut self) {
        self.invalidate_intermediate_textures();
        self.captures.direct.borrow_mut().clear();
    }
}

fn poll_ready<T>(fut: impl std::future::Future<Output = T>) -> Option<T> {
    let mut fut = std::pin::pin!(fut);
    let waker = std::task::Waker::noop();
    let mut cx = std::task::Context::from_waker(waker);
    match fut.as_mut().poll(&mut cx) {
        std::task::Poll::Ready(v) => Some(v),
        std::task::Poll::Pending => None,
    }
}

fn configure_surface_checked(
    surface: &wgpu::Surface<'_>,
    device: &wgpu::Device,
    config: &wgpu::SurfaceConfiguration,
) -> anyhow::Result<()> {
    let val_scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let oom_scope = device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
    let int_scope = device.push_error_scope(wgpu::ErrorFilter::Internal);
    surface.configure(device, config);
    let int_err = poll_ready(int_scope.pop()).flatten();
    let oom_err = poll_ready(oom_scope.pop()).flatten();
    let val_err = poll_ready(val_scope.pop()).flatten();
    if let Some(err) = int_err.or(oom_err).or(val_err) {
        anyhow::bail!("surface.configure failed: {err}");
    }
    Ok(())
}

struct WgpuRendererCore {
    resources: WgpuResources,
    atlas: Arc<WgpuAtlas>,
    globals_stride: u64,
    gamma_offset: u64,
    instance_data_capacity: u64,
    max_instance_data_size: u64,
    instance_data_alignment: u64,
    uses_texture_instances: bool,
    rendering_params: RenderingParameters,
    is_bgr: bool,
    content_origin: [u32; 2],
    dual_source_blending: bool,
    adapter_info: wgpu::AdapterInfo,
    target_format: wgpu::TextureFormat,
    max_texture_size: u32,
    /// Graffitty: the sRGB view format of `target_format` that LinearLight
    /// quads render through. Every render target this core creates allows
    /// that view (`target_view_formats`); `None` without view formats (GLES).
    linear_format: Option<wgpu::TextureFormat>,
    /// Graffitty: the sRGB format LinearLight paths rasterize in
    /// (`linear_path_format`); `None`: they draw as normal paths.
    linear_path_format: Option<wgpu::TextureFormat>,
    /// Graffitty: native sRGB scratch format for the batched LinearLight quad
    /// bridge when the target lacks an sRGB view (`linear_bridge::scratch_format`).
    linear_bridge_format: Option<wgpu::TextureFormat>,
    /// Whether to blend linear quads and paths over a copy of the destination.
    linear_sampled: bool,
    /// Graffitty: `sampled_parts` buffers, reused across frames.
    linear_parts: (Vec<(Range<usize>, [f32; 4])>, Vec<[f32; 4]>),
    /// Graffitty: group LinearLight runs into shared passes
    /// (`GPUI_WGPU_LINEAR_SCHEDULE=0` turns it off under `render-counts`).
    linear_grouping: bool,
    /// Graffitty: the main pass's batches and steps, and grouping buffers,
    /// kept across frames so a steady frame allocates nothing for them.
    frame_batches: Vec<PrimitiveBatch>,
    frame_steps: Vec<Step>,
    group: GroupScratch,
    /// The adapter can configure a surface with sRGB views
    /// (`DownlevelFlags::SURFACE_VIEW_FORMATS`: not GLES, not Vulkan without
    /// `VK_KHR_swapchain_mutable_format`, common on Android).
    surface_view_formats: bool,
    /// Built with the first rounded frame.
    corner_mask: Option<corner_mask::CornerMask>,
}

/// GPU resources of a windowed renderer. A surface is only ever configured against the
/// device that owns `core`, so it cannot outlive it: there is no surface-only state.
enum RendererState {
    /// Frames can be drawn.
    Ready {
        surface: wgpu::Surface<'static>,
        core: WgpuRendererCore,
    },
    /// The native surface is gone (Android `TerminateWindow`, browser context loss) but
    /// the device, pipelines, and atlas remain so `replace_surface` can resume without
    /// re-uploading cached textures.
    Unconfigured { core: WgpuRendererCore },
    /// Released by `destroy`, or dropped for a device recovery that has not succeeded yet.
    Released,
}

impl RendererState {
    /// What frames and layers can be drawn with now.
    fn drawable(&mut self) -> Option<&mut WgpuRendererCore> {
        match self {
            Self::Ready { core, .. } => Some(core),
            #[cfg(all(windows, feature = "e2e"))]
            Self::Unconfigured { core } => Some(core),
            _ => None,
        }
    }
}

pub struct WgpuRenderer {
    /// Shared GPU context for device recovery coordination (unused on WASM).
    #[allow(dead_code)]
    context: Option<GpuContext>,
    /// Compositor GPU hint for adapter selection (unused on WASM).
    #[allow(dead_code)]
    compositor_gpu: Option<CompositorGpuHint>,
    state: RendererState,
    surface_config: wgpu::SurfaceConfiguration,
    atlas: Arc<WgpuAtlas>,
    transparent_alpha_mode: wgpu::CompositeAlphaMode,
    opaque_alpha_mode: wgpu::CompositeAlphaMode,
    transparent: bool,
    max_texture_size: u32,
    is_bgr: bool,
    content_origin: [u32; 2],
    failed_frame_count: u32,
    #[cfg(not(target_family = "wasm"))]
    recovery_retry_after: Option<std::time::Instant>,
    device_errors: Arc<DeviceErrorState>,
    observed_error_generation: u64,
    last_surface_error: Option<String>,
    needs_redraw: bool,
    /// Graffitty: the last `draw` skipped its frame for a transient reason.
    /// Read by `draw_with_recovery`, which wasm lacks.
    #[cfg_attr(target_family = "wasm", allow(dead_code))]
    transient_skip: bool,
    #[cfg(target_os = "android")]
    pending_gpu: Option<Arc<std::sync::atomic::AtomicBool>>,
    #[cfg(not(target_family = "wasm"))]
    skipped_frames: frame_retry::SkippedFrameRetry,
    /// Graffitty: a configure failed, or an acquire reported an invalid
    /// surface. wgpu then leaves the surface unconfigured, and every acquire
    /// fails until `draw` configures it again.
    needs_configure: bool,
    #[cfg(not(target_family = "wasm"))]
    configure_retry: frame_retry::ConfigureRetry,
    /// Graffitty: whether the surface takes `COPY_SRC` for backdrop quads,
    /// asked at the first frame that has one.
    surface_copies: Option<bool>,
    /// Graffitty: whether the surface allows the sRGB view LinearLight
    /// quads and paths draw through, asked on the first scene with one (as copies).
    surface_linear: Option<bool>,
    /// Graffitty: the platform's text gamma and contrast, reapplied after
    /// device recovery rebuilds `RenderingParameters`.
    text_contrast: Option<TextContrast>,
    /// Graffitty: the window's corner radius in device pixels, 0 for square.
    corner_radius: f32,
}

impl WgpuRenderer {
    fn core(&self) -> Option<&WgpuRendererCore> {
        match &self.state {
            RendererState::Ready { core, .. } | RendererState::Unconfigured { core } => Some(core),
            RendererState::Released => None,
        }
    }

    fn core_mut(&mut self) -> Option<&mut WgpuRendererCore> {
        match &mut self.state {
            RendererState::Ready { core, .. } | RendererState::Unconfigured { core } => Some(core),
            RendererState::Released => None,
        }
    }

    /// Creates a new WgpuRenderer from raw window handles.
    ///
    /// The `gpu_context` is a shared reference that coordinates GPU context across
    /// multiple windows. The first window to create a renderer will initialize the
    /// context; subsequent windows will share it.
    ///
    /// # Safety
    /// The caller must ensure that the window handle remains valid for the lifetime
    /// of the returned renderer.
    #[cfg(not(target_family = "wasm"))]
    pub fn new<W>(
        gpu_context: GpuContext,
        window: &W,
        config: WgpuSurfaceConfig,
        compositor_gpu: Option<CompositorGpuHint>,
    ) -> anyhow::Result<Self>
    where
        W: HasWindowHandle + HasDisplayHandle + std::fmt::Debug + Send + Sync + Clone + 'static,
    {
        let window_handle = window
            .window_handle()
            .map_err(|e| anyhow::anyhow!("Failed to get window handle: {e}"))?;

        let target = wgpu::SurfaceTargetUnsafe::RawHandle {
            // Fall back to the display handle already provided via InstanceDescriptor::display.
            raw_display_handle: None,
            raw_window_handle: window_handle.as_raw(),
        };

        // Use the existing context's instance if available and healthy; discard a
        // lost context first so we create a fresh instance before attaching a surface.
        // The surface must be created with the same instance that will be used for
        // adapter selection, otherwise wgpu will panic.
        let instance = reusable_context_instance(&gpu_context)
            .unwrap_or_else(|| WgpuContext::instance(Some(Box::new(window.clone()))));

        // Safety: The caller guarantees that the window handle is valid for the
        // lifetime of this renderer. In practice, the RawWindow struct is created
        // from the native window handles and the surface is dropped before the window.
        let surface = unsafe {
            instance
                .create_surface_unsafe(target)
                .inspect_err(|_| crate::wgpu_context::mark_renderer_failed())
                .map_err(|e| anyhow::anyhow!("Failed to create surface: {e}"))?
        };

        Self::from_window_surface(gpu_context, instance, surface, config, compositor_gpu)
    }

    /// Use the layer supplied by AppKit's makeBackingLayer callback.
    ///
    /// # Safety
    /// The caller must keep the CAMetalLayer alive until the renderer is dropped.
    #[cfg(target_os = "macos")]
    pub unsafe fn from_metal_layer(
        gpu_context: GpuContext,
        layer: *mut std::ffi::c_void,
        config: WgpuSurfaceConfig,
    ) -> anyhow::Result<Self> {
        let instance = reusable_context_instance(&gpu_context)
            .unwrap_or_else(|| WgpuContext::instance(None));
        let surface = unsafe {
            instance.create_surface_unsafe(wgpu::SurfaceTargetUnsafe::CoreAnimationLayer(layer))?
        };
        Self::from_window_surface(gpu_context, instance, surface, config, None)
    }

    #[cfg(not(target_family = "wasm"))]
    fn from_window_surface(
        gpu_context: GpuContext,
        instance: wgpu::Instance,
        surface: wgpu::Surface<'static>,
        config: WgpuSurfaceConfig,
        compositor_gpu: Option<CompositorGpuHint>,
    ) -> anyhow::Result<Self> {
        let mut ctx_ref = gpu_context.borrow_mut();
        let surface_configured = ctx_ref.is_none();
        let context = match ctx_ref.as_mut() {
            Some(context) => {
                context.check_compatible_with_surface(&surface)?;
                context
            }
            None => ctx_ref.insert(WgpuContext::new(
                instance,
                &surface,
                &config,
                compositor_gpu,
            )?),
        };

        let atlas = Arc::new(WgpuAtlas::from_context(context));

        Self::new_internal(
            Some(Rc::clone(&gpu_context)),
            context,
            surface,
            config,
            surface_configured,
            compositor_gpu,
            atlas,
        )
        .inspect_err(|_| crate::wgpu_context::mark_renderer_failed())
    }

    #[cfg(target_family = "wasm")]
    pub fn new_from_canvas(
        context: &WgpuContext,
        canvas: &web_sys::HtmlCanvasElement,
        config: WgpuSurfaceConfig,
    ) -> anyhow::Result<Self> {
        let surface = context
            .instance
            .create_surface(wgpu::SurfaceTarget::Canvas(canvas.clone()))
            .map_err(|e| anyhow::anyhow!("Failed to create surface: {e}"))?;
        Self::new_from_surface(context, surface, config)
    }

    #[cfg(target_family = "wasm")]
    #[allow(clippy::arc_with_non_send_sync)]
    pub fn new_from_surface(
        context: &WgpuContext,
        surface: wgpu::Surface<'static>,
        config: WgpuSurfaceConfig,
    ) -> anyhow::Result<Self> {
        let atlas = Arc::new(WgpuAtlas::from_context(context));
        Self::new_internal(None, context, surface, config, false, None, atlas)
    }

    /// Returns the surface configuration for `config`, along with the transparent and
    /// opaque alpha modes that the surface supports.
    pub(crate) fn surface_configuration(
        surface: &wgpu::Surface<'_>,
        adapter: &wgpu::Adapter,
        device: &wgpu::Device,
        config: &WgpuSurfaceConfig,
    ) -> anyhow::Result<(
        wgpu::SurfaceConfiguration,
        wgpu::CompositeAlphaMode,
        wgpu::CompositeAlphaMode,
    )> {
        let surface_caps = surface.get_capabilities(adapter);
        let preferred_formats = [
            wgpu::TextureFormat::Bgra8Unorm,
            wgpu::TextureFormat::Rgba8Unorm,
        ];
        let surface_format = preferred_formats
            .iter()
            .find(|f| surface_caps.formats.contains(f))
            .copied()
            .or_else(|| {
                surface_caps
                    .formats
                    .iter()
                    .find(|format| !format.is_srgb())
                    .copied()
            })
            .or_else(|| surface_caps.formats.first().copied())
            .ok_or_else(|| {
                anyhow::anyhow!(
                    "Surface reports no supported texture formats for adapter {:?}",
                    adapter.get_info().name
                )
            })?;

        let pick_alpha_mode =
            |preferences: &[wgpu::CompositeAlphaMode]| -> anyhow::Result<wgpu::CompositeAlphaMode> {
                preferences
                    .iter()
                    .find(|p| surface_caps.alpha_modes.contains(p))
                    .copied()
                    .or_else(|| surface_caps.alpha_modes.first().copied())
                    .ok_or_else(|| {
                        anyhow::anyhow!(
                            "Surface reports no supported alpha modes for adapter {:?}",
                            adapter.get_info().name
                        )
                    })
            };

        let transparent_alpha_mode = pick_alpha_mode(&[
            wgpu::CompositeAlphaMode::PreMultiplied,
            // Metal exposes non-opaque CAMetalLayer composition under this
            // mode. Falling back to Opaque hides AppKit's backdrop blur.
            #[cfg(target_os = "macos")]
            wgpu::CompositeAlphaMode::PostMultiplied,
            wgpu::CompositeAlphaMode::Inherit,
        ])?;

        let opaque_alpha_mode = pick_alpha_mode(&[
            // Graffitty: DX12 keeps the alpha mode a swapchain was created with,
            // so an opaque one never shows the desktop later. `window_clear`
            // keeps opaque windows opaque.
            #[cfg(windows)]
            wgpu::CompositeAlphaMode::PreMultiplied,
            wgpu::CompositeAlphaMode::Opaque,
            wgpu::CompositeAlphaMode::Inherit,
        ])?;

        let alpha_mode = if config.transparent {
            transparent_alpha_mode
        } else {
            opaque_alpha_mode
        };

        let max_texture_size = device.limits().max_texture_dimension_2d;

        let requested_width = config.size.width.0 as u32;
        let requested_height = config.size.height.0 as u32;
        let clamped_width = requested_width.min(max_texture_size);
        let clamped_height = requested_height.min(max_texture_size);

        if clamped_width != requested_width || clamped_height != requested_height {
            warn!(
                "Requested surface size ({}, {}) exceeds maximum texture dimension {}. \
                 Clamping to ({}, {}). Window content may not fill the entire window.",
                requested_width, requested_height, max_texture_size, clamped_width, clamped_height
            );
        }

        let surface_config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format: surface_format,
            color_space: wgpu::SurfaceColorSpace::Auto,
            width: clamped_width.max(1),
            height: clamped_height.max(1),
            present_mode: config
                .preferred_present_mode
                .filter(|mode| surface_caps.present_modes.contains(mode))
                .unwrap_or(wgpu::PresentMode::Fifo),
            desired_maximum_frame_latency: 2,
            alpha_mode,
            view_formats: vec![],
        };

        Ok((surface_config, transparent_alpha_mode, opaque_alpha_mode))
    }

    fn new_internal(
        gpu_context: Option<GpuContext>,
        context: &WgpuContext,
        surface: wgpu::Surface<'static>,
        config: WgpuSurfaceConfig,
        surface_configured: bool,
        compositor_gpu: Option<CompositorGpuHint>,
        atlas: Arc<WgpuAtlas>,
    ) -> anyhow::Result<Self> {
        let (surface_config, transparent_alpha_mode, opaque_alpha_mode) =
            Self::surface_configuration(&surface, &context.adapter, &context.device, &config)?;
        // Adapter selection configures the surface with this same configuration when it
        // creates the context, so only configure it here when that did not happen.
        if !surface_configured {
            configure_surface_checked(&surface, &context.device, &surface_config)?;
        }

        let surface_format = surface_config.format;
        let alpha_mode = surface_config.alpha_mode;
        let core = WgpuRendererCore::new(context, atlas.clone(), surface_format, alpha_mode);
        let state = RendererState::Ready { surface, core };
        let alpha_modes = (transparent_alpha_mode, opaque_alpha_mode);
        Ok(Self::assemble(gpu_context, context, compositor_gpu, atlas, config, surface_config, alpha_modes, state))
    }

    /// Windows gives no swapchain to a desktop that it never displays. Windowless
    /// tests there draw each frame into a texture instead: the renderer stays
    /// `Unconfigured`, and `drawable` lets it draw.
    #[cfg(all(windows, feature = "e2e"))]
    pub fn offscreen(
        gpu_context: GpuContext,
        config: WgpuSurfaceConfig,
        compositor_gpu: Option<CompositorGpuHint>,
    ) -> anyhow::Result<Self> {
        let (headless, format) = WgpuContext::new_headless()?;
        let mut shared = gpu_context.borrow_mut();
        let context = shared.get_or_insert(headless);
        let alpha_modes = (wgpu::CompositeAlphaMode::PreMultiplied, wgpu::CompositeAlphaMode::Opaque);
        let surface_config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format,
            color_space: wgpu::SurfaceColorSpace::Auto,
            width: config.size.width.0.max(1) as u32,
            height: config.size.height.0.max(1) as u32,
            present_mode: wgpu::PresentMode::Fifo,
            desired_maximum_frame_latency: 2,
            alpha_mode: if config.transparent { alpha_modes.0 } else { alpha_modes.1 },
            view_formats: vec![],
        };
        let atlas = Arc::new(WgpuAtlas::from_context(context));
        let core = WgpuRendererCore::new(context, atlas.clone(), format, surface_config.alpha_mode);
        let state = RendererState::Unconfigured { core };
        Ok(Self::assemble(Some(Rc::clone(&gpu_context)), context, compositor_gpu, atlas, config, surface_config, alpha_modes, state))
    }

    #[allow(clippy::too_many_arguments)]
    fn assemble(
        gpu_context: Option<GpuContext>,
        context: &WgpuContext,
        compositor_gpu: Option<CompositorGpuHint>,
        atlas: Arc<WgpuAtlas>,
        config: WgpuSurfaceConfig,
        surface_config: wgpu::SurfaceConfiguration,
        (transparent_alpha_mode, opaque_alpha_mode): (wgpu::CompositeAlphaMode, wgpu::CompositeAlphaMode),
        state: RendererState,
    ) -> Self {
        let max_texture_size = context.device.limits().max_texture_dimension_2d;
        Self {
            context: gpu_context,
            compositor_gpu,
            state,
            surface_config,
            atlas,
            transparent_alpha_mode,
            opaque_alpha_mode,
            transparent: config.transparent,
            max_texture_size,
            is_bgr: false,
            content_origin: [0, 0],
            failed_frame_count: 0,
            #[cfg(not(target_family = "wasm"))]
            recovery_retry_after: None,
            device_errors: Arc::clone(context.errors()),
            observed_error_generation: 0,
            last_surface_error: None,
            needs_redraw: false,
            transient_skip: false,
            #[cfg(target_os = "android")]
            pending_gpu: None,
            #[cfg(not(target_family = "wasm"))]
            skipped_frames: Default::default(),
            needs_configure: false,
            #[cfg(not(target_family = "wasm"))]
            configure_retry: Default::default(),
            surface_copies: None,
            surface_linear: None,
            text_contrast: None,
            corner_radius: 0.,
        }
    }
}

impl WgpuRendererCore {
    /// Graffitty: [`LayerCommands::linear_path`]. Only when LinearLight
    /// paths render through an sRGB view of the target, not a separate
    /// sRGB texture and copies.
    fn linear_path(&self) -> Option<(wgpu::TextureFormat, u32)> {
        self.linear_format
            .filter(|format| self.linear_path_format == Some(*format))
            .map(|format| (format, self.rendering_params.path_sample_count))
    }

    fn create_bind_group_layouts(
        device: &wgpu::Device,
        uses_texture_instances: bool,
    ) -> WgpuBindGroupLayouts {
        let globals =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("globals_layout"),
                entries: &[
                    wgpu::BindGroupLayoutEntry {
                        binding: 0,
                        visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                        ty: wgpu::BindingType::Buffer {
                            ty: wgpu::BufferBindingType::Uniform,
                            has_dynamic_offset: false,
                            min_binding_size: NonZeroU64::new(
                                std::mem::size_of::<GlobalParams>() as u64
                            ),
                        },
                        count: None,
                    },
                    wgpu::BindGroupLayoutEntry {
                        binding: 1,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Buffer {
                            ty: wgpu::BufferBindingType::Uniform,
                            has_dynamic_offset: false,
                            min_binding_size: NonZeroU64::new(
                                std::mem::size_of::<GammaParams>() as u64
                            ),
                        },
                        count: None,
                    },
                ],
            });

        let instance_data_entry = wgpu::BindGroupLayoutEntry {
            binding: 0,
            visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
            ty: if uses_texture_instances {
                wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Uint,
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                }
            } else {
                wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Storage { read_only: true },
                    has_dynamic_offset: false,
                    min_binding_size: None,
                }
            },
            count: None,
        };

        let instances = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("instances_layout"),
            entries: &[instance_data_entry],
        });

        let texture = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("texture_layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });

        let surfaces = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("surfaces_layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: NonZeroU64::new(
                            std::mem::size_of::<SurfaceParams>() as u64
                        ),
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });

        WgpuBindGroupLayouts {
            globals,
            instances,
            texture,
            surfaces,
        }
    }

    fn create_pipelines(
        device: &wgpu::Device,
        layouts: &WgpuBindGroupLayouts,
        surface_format: wgpu::TextureFormat,
        alpha_mode: wgpu::CompositeAlphaMode,
        path_sample_count: u32,
        dual_source_blending: bool,
        uses_texture_instances: bool,
        linear_format: Option<wgpu::TextureFormat>,
        linear_path_format: Option<wgpu::TextureFormat>,
    ) -> WgpuPipelines {
        // Diagnostic guard: verify the device actually has
        // DUAL_SOURCE_BLENDING. We have a crash report (ZED-5G1) where a
        // feature mismatch caused a wgpu-hal abort, but we haven't
        // identified the code path that produces the mismatch. This
        // guard prevents the crash and logs more evidence.
        // Remove this check once:
        // a) We find and fix the root cause, or
        // b) There are no reports of this warning appearing for some time.
        let device_has_feature = device
            .features()
            .contains(wgpu::Features::DUAL_SOURCE_BLENDING);
        if dual_source_blending && !device_has_feature {
            log::error!(
                "BUG: dual_source_blending flag is true but device does not \
                 have DUAL_SOURCE_BLENDING enabled (device features: {:?}). \
                 Falling back to mono text rendering. Please report this at \
                 https://github.com/zed-industries/zed/issues",
                device.features(),
            );
        }
        let dual_source_blending =
            dual_source_blending && device_has_feature && !uses_texture_instances;

        let shader_source = if uses_texture_instances {
            WEBGL_SHADERS
        } else {
            STORAGE_BUFFER_SHADERS
        };
        let shader_module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("gpui_shaders"),
            source: wgpu::ShaderSource::Wgsl(shader_source.into()),
        });

        let subpixel_shader_module = if dual_source_blending {
            Some(device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("gpui_subpixel_shaders"),
                source: wgpu::ShaderSource::Wgsl(SUBPIXEL_SHADERS.into()),
            }))
        } else {
            None
        };

        let blend_mode = match alpha_mode {
            wgpu::CompositeAlphaMode::PreMultiplied => {
                wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING
            }
            _ => wgpu::BlendState::ALPHA_BLENDING,
        };

        let color_target = wgpu::ColorTargetState {
            format: surface_format,
            blend: Some(blend_mode),
            write_mask: wgpu::ColorWrites::ALL,
        };

        let create_pipeline = |name: &str,
                               vs_entry: &str,
                               fs_entry: &str,
                               globals_layout: &wgpu::BindGroupLayout,
                               data_layout: &wgpu::BindGroupLayout,
                               texture_layout: Option<&wgpu::BindGroupLayout>,
                               topology: wgpu::PrimitiveTopology,
                               color_targets: &[Option<wgpu::ColorTargetState>],
                               sample_count: u32,
                               module: &wgpu::ShaderModule| {
            let mut bind_group_layouts = vec![Some(globals_layout), Some(data_layout)];
            bind_group_layouts.extend(texture_layout.map(Some));
            create_render_pipeline(
                device,
                name,
                [vs_entry, fs_entry],
                &bind_group_layouts,
                topology,
                color_targets,
                sample_count,
                module,
            )
        };

        let quads = create_pipeline(
            "quads",
            "vs_quad",
            "fs_quad",
            &layouts.globals,
            &layouts.instances,
            None,
            wgpu::PrimitiveTopology::TriangleStrip,
            &[Some(color_target.clone())],
            1,
            &shader_module,
        );

        let shadows = create_pipeline(
            "shadows",
            "vs_shadow",
            "fs_shadow",
            &layouts.globals,
            &layouts.instances,
            None,
            wgpu::PrimitiveTopology::TriangleStrip,
            &[Some(color_target.clone())],
            1,
            &shader_module,
        );

        let path_rasterization = create_pipeline(
            "path_rasterization",
            "vs_path_rasterization",
            "fs_path_rasterization",
            &layouts.globals,
            &layouts.instances,
            (!uses_texture_instances).then_some(&layouts.instances),
            wgpu::PrimitiveTopology::TriangleList,
            &[Some(wgpu::ColorTargetState {
                format: surface_format,
                blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                write_mask: wgpu::ColorWrites::ALL,
            })],
            path_sample_count,
            &shader_module,
        );

        let paths = create_pipeline(
            "paths",
            "vs_path",
            "fs_path",
            &layouts.globals,
            &layouts.instances,
            Some(&layouts.texture),
            wgpu::PrimitiveTopology::TriangleStrip,
            &[Some(wgpu::ColorTargetState {
                format: surface_format,
                blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                write_mask: wgpu::ColorWrites::ALL,
            })],
            1,
            &shader_module,
        );

        let underlines = create_pipeline(
            "underlines",
            "vs_underline",
            "fs_underline",
            &layouts.globals,
            &layouts.instances,
            None,
            wgpu::PrimitiveTopology::TriangleStrip,
            &[Some(color_target.clone())],
            1,
            &shader_module,
        );

        let mono_sprites = create_pipeline(
            "mono_sprites",
            "vs_mono_sprite",
            "fs_mono_sprite",
            &layouts.globals,
            &layouts.instances,
            Some(&layouts.texture),
            wgpu::PrimitiveTopology::TriangleStrip,
            &[Some(color_target.clone())],
            1,
            &shader_module,
        );

        let subpixel_sprites = if let Some(subpixel_module) = &subpixel_shader_module {
            let subpixel_blend = wgpu::BlendState {
                color: wgpu::BlendComponent {
                    src_factor: wgpu::BlendFactor::Src1,
                    dst_factor: wgpu::BlendFactor::OneMinusSrc1,
                    operation: wgpu::BlendOperation::Add,
                },
                alpha: wgpu::BlendComponent {
                    src_factor: wgpu::BlendFactor::One,
                    dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
                    operation: wgpu::BlendOperation::Add,
                },
            };

            Some(create_pipeline(
                "subpixel_sprites",
                "vs_subpixel_sprite",
                "fs_subpixel_sprite",
                &layouts.globals,
                &layouts.instances,
                Some(&layouts.texture),
                wgpu::PrimitiveTopology::TriangleStrip,
                &[Some(wgpu::ColorTargetState {
                    format: surface_format,
                    blend: Some(subpixel_blend),
                    write_mask: wgpu::ColorWrites::COLOR,
                })],
                1,
                subpixel_module,
            ))
        } else {
            None
        };

        let poly_sprites = create_pipeline(
            "poly_sprites",
            "vs_poly_sprite",
            "fs_poly_sprite",
            &layouts.globals,
            &layouts.instances,
            Some(&layouts.texture),
            wgpu::PrimitiveTopology::TriangleStrip,
            &[Some(color_target.clone())],
            1,
            &shader_module,
        );

        let surfaces = create_pipeline(
            "surfaces",
            "vs_surface",
            "fs_surface",
            &layouts.globals,
            &layouts.surfaces,
            None,
            wgpu::PrimitiveTopology::TriangleStrip,
            &[Some(color_target.clone())],
            1,
            &shader_module,
        );

        // Layer textures hold premultiplied color whatever the surface's
        // alpha mode (see `WgpuRenderer::filter_layer`).
        let layers = create_pipeline(
            "layers",
            "vs_layer",
            "fs_layer",
            &layouts.globals,
            &layouts.instances,
            Some(&layouts.texture),
            wgpu::PrimitiveTopology::TriangleStrip,
            &[Some(wgpu::ColorTargetState {
                blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                ..color_target.clone()
            })],
            1,
            &shader_module,
        );

        // Graffitty: backdrop quads replace the pixel, mixed by their coverage.
        let backdrop = create_pipeline(
            "backdrop",
            "vs_quad",
            "fs_backdrop",
            &layouts.globals,
            &layouts.instances,
            Some(&layouts.texture),
            wgpu::PrimitiveTopology::TriangleStrip,
            &[Some(wgpu::ColorTargetState { blend: None, ..color_target.clone() })],
            1,
            &shader_module,
        );
        let opaque_alpha = create_pipeline(
            "opaque_alpha",
            "vs_quad",
            "fs_opaque_alpha",
            &layouts.globals,
            &layouts.instances,
            None,
            wgpu::PrimitiveTopology::TriangleStrip,
            &[Some(wgpu::ColorTargetState { blend: None, write_mask: wgpu::ColorWrites::ALPHA, ..color_target.clone() })],
            1,
            &shader_module,
        );
        // Graffitty: premultiplied linear color over the decoded destination,
        // whatever the surface's alpha mode: Metal's linear_solid_fragment
        // mixes the stored values the same way either way.
        let linear_quads = linear_format.map(|format| {
            create_pipeline(
                "linear_quads",
                "vs_quad",
                "fs_linear_quad",
                &layouts.globals,
                &layouts.instances,
                None,
                wgpu::PrimitiveTopology::TriangleStrip,
                &[Some(wgpu::ColorTargetState {
                    format,
                    blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                1,
                &shader_module,
            )
        });
        let linear_path_target = |format| {
            [Some(wgpu::ColorTargetState {
                format,
                blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                write_mask: wgpu::ColorWrites::ALL,
            })]
        };
        let linear_path_rasterization = linear_path_format.map(|format| {
            create_pipeline(
                "linear_path_rasterization",
                "vs_path_rasterization",
                "fs_path_rasterization_linear",
                &layouts.globals,
                &layouts.instances,
                (!uses_texture_instances).then_some(&layouts.instances),
                wgpu::PrimitiveTopology::TriangleList,
                &linear_path_target(format),
                path_sample_count,
                &shader_module,
            )
        });
        let linear_paths = linear_format.filter(|_| linear_path_format.is_some()).map(|format| {
            create_pipeline(
                "linear_paths",
                "vs_path",
                "fs_path_linear",
                &layouts.globals,
                &layouts.instances,
                Some(&layouts.texture),
                wgpu::PrimitiveTopology::TriangleStrip,
                &linear_path_target(format),
                1,
                &shader_module,
            )
        });
        let linear_layers = linear_format.map(|format| {
            create_pipeline(
                "linear_layers",
                "vs_layer",
                "fs_linear_layer",
                &layouts.globals,
                &layouts.instances,
                Some(&layouts.texture),
                wgpu::PrimitiveTopology::TriangleStrip,
                &linear_path_target(format),
                1,
                &shader_module,
            )
        });

        WgpuPipelines {
            quads,
            shadows,
            path_rasterization,
            paths,
            underlines,
            mono_sprites,
            subpixel_sprites,
            poly_sprites,
            surfaces,
            layers,
            backdrop,
            opaque_alpha,
            linear_quads,
            linear_quads_sampled: None,
            module: shader_module,
            linear_path_rasterization,
            linear_paths,
            linear_paths_sampled: None,
            linear_layers,
            linear_layers_sampled: None,
        }
    }

    #[cfg(test)]
    fn create_path_intermediate(
        device: &wgpu::Device,
        format: wgpu::TextureFormat,
        width: u32,
        height: u32,
    ) -> (wgpu::Texture, wgpu::TextureView) {
        Self::create_path_intermediate_viewable(device, format, &[], width, height)
    }

    /// The intermediate, allowing `view_formats` (its sRGB view for
    /// LinearLight path groups).
    fn create_path_intermediate_viewable(
        device: &wgpu::Device,
        format: wgpu::TextureFormat,
        view_formats: &[wgpu::TextureFormat],
        width: u32,
        height: u32,
    ) -> (wgpu::Texture, wgpu::TextureView) {
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("path_intermediate"),
            size: wgpu::Extent3d {
                width: width.max(1),
                height: height.max(1),
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats,
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        (texture, view)
    }

    fn create_msaa_if_needed(
        device: &wgpu::Device,
        format: wgpu::TextureFormat,
        width: u32,
        height: u32,
        sample_count: u32,
    ) -> Option<(wgpu::Texture, wgpu::TextureView)> {
        if sample_count <= 1 {
            return None;
        }
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("path_msaa"),
            size: wgpu::Extent3d {
                width: width.max(1),
                height: height.max(1),
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TRANSIENT_ATTACHMENT,
            view_formats: &[],
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        Some((texture, view))
    }
}

impl WgpuRenderer {
    /// Wait across vsyncs for the work already submitted. Later uploads on
    /// the shared queue must not keep postponing this window's next frame.
    #[cfg(target_os = "android")]
    pub fn defer_for_gpu(&mut self) -> bool {
        use std::sync::atomic::{AtomicBool, Ordering};
        let RendererState::Ready { core, .. } = &self.state else {
            self.pending_gpu = None;
            return false;
        };
        if self.device_lost() || !core.resources.device.poll(wgpu::PollType::Poll)
            .is_ok_and(|status| !status.is_queue_empty())
        {
            self.pending_gpu = None;
            return false;
        }
        if let Some(done) = &self.pending_gpu {
            if done.load(Ordering::Acquire) {
                self.pending_gpu = None;
                return false;
            }
        } else {
            let done = Arc::new(AtomicBool::new(false));
            self.pending_gpu = Some(done.clone());
            core.resources.queue.on_submitted_work_done(move || done.store(true, Ordering::Release));
        }
        true
    }

    /// Records the new drawable size and reconfigures the surface when one is present.
    /// The size is kept even without GPU resources so that recovery restores it.
    pub fn update_drawable_size(&mut self, size: Size<DevicePixels>) {
        let width = size.width.0 as u32;
        let height = size.height.0 as u32;

        if width == self.surface_config.width && height == self.surface_config.height {
            return;
        }

        let clamped_width = width.min(self.max_texture_size);
        let clamped_height = height.min(self.max_texture_size);
        if clamped_width != width || clamped_height != height {
            warn!(
                "Requested surface size ({}, {}) exceeds maximum texture dimension {}. \
                 Clamping to ({}, {}). Window content may not fill the entire window.",
                width, height, self.max_texture_size, clamped_width, clamped_height
            );
        }
        self.surface_config.width = clamped_width.max(1);
        self.surface_config.height = clamped_height.max(1);

        let Some(core) = self.core_mut() else {
            return;
        };
        let resources = &mut core.resources;

        resources.captures.flush(&resources.queue);
        // Wait for any in-flight GPU work to complete before destroying textures
        if let Err(e) = resources.device.poll(wgpu::PollType::Wait {
            submission_index: None,
            timeout: None,
        }) {
            warn!("Failed to poll device during resize: {e:?}");
        }

        // Destroy old textures before allocating new ones to avoid GPU memory spikes
        if let Some(ref texture) = resources.path_intermediate_texture {
            texture.destroy();
        }
        if let Some(ref texture) = resources.path_msaa_texture {
            texture.destroy();
        }
        if let Some((ref texture, _)) = resources.path_msaa_linear {
            texture.destroy();
        }
        if let Some(ref texture) = resources.path_intermediate_srgb {
            texture.destroy();
        }

        // Invalidate intermediate textures - they will be lazily recreated
        // in draw() after we confirm the surface is healthy. This avoids
        // panics when the device/surface is in an invalid state during resize.
        resources.invalidate_intermediate_textures();

        self.configure_ready_surface("resize");
    }

    /// Graffitty: configures the drawn surface with `surface_config`. A
    /// failure leaves it unconfigured, and the next `draw` retries.
    fn configure_ready_surface(&mut self, cause: &str) {
        let RendererState::Ready { surface, core } = &self.state else {
            return;
        };
        match configure_surface_checked(surface, &core.resources.device, &self.surface_config) {
            Ok(()) => self.needs_configure = false,
            Err(err) => {
                log::error!("{cause} surface configure failed: {err:#}");
                self.needs_configure = true;
            }
        }
    }

    /// Android and desktop keep the live surface and retry configuration
    /// with backoff. Android detaches separately on TerminateWindow.
    /// iOS and web replace an unconfigured surface through their hosts.
    fn reconfigure_failed(&mut self) {
        if cfg!(any(target_os = "ios", target_family = "wasm")) {
            self.unconfigure_surface();
            return;
        }
        self.needs_configure = true;
        #[cfg(not(target_family = "wasm"))]
        self.configure_retry.failed(std::time::Instant::now());
        self.transient_skip = true;
    }

    /// Graffitty: starts the scene at `origin` (device pixels, x then y) on
    /// the surface, for system bars drawn over its edges. The surface keeps
    /// its full size.
    pub fn set_content_origin(&mut self, origin: [u32; 2]) {
        self.content_origin = origin;
        if let Some(core) = self.core_mut() {
            core.content_origin = origin;
        }
    }

    /// Graffitty: renders `scene` (window coordinates) into a texture the
    /// size of the surface and hands it to `filter`, whose result becomes a
    /// [`WgpuLayer`] surface (see `gpui::Window::paint_filtered_layer`).
    /// An explicit extent captures a pane-local scene at its own pixel density.
    pub fn filter_layer(
        &mut self,
        scene: &Scene,
        extent: Option<[u64; 2]>,
        filter: &mut gpui::LayerFilter<'_>,
    ) -> Option<gpui::LayerTexture> {
        // A lost device cannot render. The caller replays the layer
        // unfiltered until a draw recovers the device and repaints.
        if self.device_lost() {
            return None;
        }
        let (width, height) = match extent {
            Some([width, height]) => (u32::try_from(width).ok()?, u32::try_from(height).ok()?),
            None => (self.surface_config.width, self.surface_config.height),
        };
        // Same premultiplication as the window's frame: either way the
        // texture ends up premultiplied (see the `layers` pipeline).
        let premultiplied_alpha = self.surface_config.alpha_mode == wgpu::CompositeAlphaMode::PreMultiplied;
        let Some(core) = self.state.drawable() else {
            return None;
        };
        if width == 0 || height == 0 || width > core.max_texture_size || height > core.max_texture_size {
            return None;
        }
        let texture = core.resources.patches.take(width, height, core.target_format).unwrap_or_else(|| {
            count(Count::Texture, 1);
            core.resources.device.create_texture(&wgpu::TextureDescriptor {
                label: Some("filtered_layer"),
                size: wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: core.target_format,
                // Backdrops sample the source. Terminal damage patches write to retained ink.
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING
                    | wgpu::TextureUsages::COPY_SRC | wgpu::TextureUsages::COPY_DST,
                view_formats: core.target_view_formats(),
            })
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        // The layer is in scene coordinates; the window's frame places it.
        let origin = std::mem::replace(&mut core.content_origin, [0, 0]);
        let size = Size { width: DevicePixels(width as i32), height: DevicePixels(height as i32) };
        let rendered = core.render_pass(scene, &view, Some(&texture), size, premultiplied_alpha, wgpu::Color::TRANSPARENT, extent.is_some());
        core.content_origin = origin;
        if let Err(error) = rendered {
            log::error!("filtered layer: {error:#}");
            return None;
        }
        let capture = Rc::new(texture);
        let linear_capture = (core.linear_format.is_some() || core.linear_sampled) && scene.has_linear_light();
        let layer = gpui::LayerTexture::new(WgpuLayer {
            sampling: None,
            texture: capture.clone(), view, region: [0., 0., width as f32, height as f32],
            device: core.resources.device.clone(), binding: Default::default(), errors: self.device_errors.clone(),
        })
        .with_linear_light(linear_capture);
        let mut commands = LayerCommands {
            capture: Some(capture),
            captures: core.resources.captures.clone(),
            copies: core.resources.layer_copies.clone(),
            errors: self.device_errors.clone(),
            target_format: core.target_format,
            filterable_rgba16float_target: core.rendering_params.filterable_rgba16float_target,
            float_layer_blending: core.rendering_params.float_layer_blending,
            linear_path: core.linear_path(),
            device: core.resources.device.clone(),
            queue: core.resources.queue.clone(),
        };
        let result = filter(&layer, &mut commands);
        // Only damage-strip copies opt in to batching. A general filter
        // can publish its texture to another renderer immediately.
        if !commands.copies.borrow().iter().any(|copy| copy.patch.is_some()) {
            commands.captures.flush(&commands.queue);
        }
        result
    }

    /// Capture the live atlas and scene on this window's device without presenting.
    #[cfg(all(not(target_family = "wasm"), any(feature = "test-support", feature = "e2e")))]
    pub fn render_to_image(&mut self, scene: &Scene) -> anyhow::Result<image::RgbaImage> {
        let layer = self.filter_layer(scene, None, &mut |layer, _| Some(layer.clone()))
            .ok_or_else(|| anyhow::anyhow!("Failed to render window scene"))?;
        let Some(core) = self.state.drawable() else {
            anyhow::bail!("Window renderer unavailable");
        };
        let texture = layer.get::<WgpuLayer>().context("Expected a wgpu window layer")?;
        let image = core.resources.read_rgba(&texture.texture)?;
        anyhow::ensure!(!self.device_lost(), "Device lost during window capture");
        if let Some(error) = self.device_errors.observe_error(&mut self.observed_error_generation) {
            anyhow::bail!("Window capture failed: {error}");
        }
        Ok(image)
    }

    /// Graffitty: runs `filter` over an already-captured `WgpuLayer` without
    /// allocating a target or rendering a `Scene`.
    pub fn filter_cached_layer(
        &mut self,
        source: &gpui::LayerTexture,
        filter: &mut gpui::LayerFilter<'_>,
    ) -> Option<gpui::LayerTexture> {
        if self.device_lost() {
            return None;
        }
        let Some(core) = self.state.drawable() else {
            return None;
        };
        let mut commands = LayerCommands {
            capture: None,
            captures: core.resources.captures.clone(),
            copies: core.resources.layer_copies.clone(),
            errors: self.device_errors.clone(),
            target_format: core.target_format,
            filterable_rgba16float_target: core.rendering_params.filterable_rgba16float_target,
            float_layer_blending: core.rendering_params.float_layer_blending,
            linear_path: core.linear_path(),
            device: core.resources.device.clone(),
            queue: core.resources.queue.clone(),
        };
        filter(source, &mut commands)
    }

    pub fn set_subpixel_layout(&mut self, is_bgr: bool) {
        self.is_bgr = is_bgr;
        if let Some(core) = self.core_mut() {
            core.is_bgr = is_bgr;
        }
    }

    /// Graffitty: use the platform's text gamma and contrast (DirectWrite's
    /// rendering parameters on Windows, as the DirectX 11 renderer does)
    /// instead of the `ZED_FONTS_*` defaults. Non-finite values are ignored.
    pub fn set_text_contrast(
        &mut self,
        gamma_ratios: [f32; 4],
        grayscale_enhanced_contrast: f32,
        subpixel_enhanced_contrast: f32,
    ) {
        let Some(contrast) = TextContrast::new(
            gamma_ratios,
            grayscale_enhanced_contrast,
            subpixel_enhanced_contrast,
        ) else {
            log::warn!(
                "Ignoring non-finite text contrast {gamma_ratios:?}, {grayscale_enhanced_contrast}, {subpixel_enhanced_contrast}"
            );
            return;
        };
        self.apply_text_contrast(Some(contrast));
    }

    fn apply_text_contrast(&mut self, contrast: Option<TextContrast>) {
        self.text_contrast = contrast;
        if let (Some(contrast), Some(core)) = (contrast, self.core_mut()) {
            contrast.apply(&mut core.rendering_params);
        }
    }

    /// Graffitty: rounds the window's corners, in device pixels.
    pub fn set_corner_radius(&mut self, radius: f32) {
        self.corner_radius = radius;
    }

    pub fn update_transparency(&mut self, transparent: bool) {
        self.transparent = transparent;
        let new_alpha_mode = if transparent {
            self.transparent_alpha_mode
        } else {
            self.opaque_alpha_mode
        };
        if new_alpha_mode == self.surface_config.alpha_mode {
            return;
        }
        self.surface_config.alpha_mode = new_alpha_mode;
        let format = self.surface_config.format;

        let Some(core) = self.core_mut() else {
            return;
        };
        let resources = &mut core.resources;
        resources.pipelines = WgpuRendererCore::create_pipelines(
            &resources.device,
            &resources.bind_group_layouts,
            format,
            new_alpha_mode,
            core.rendering_params.path_sample_count,
            core.dual_source_blending,
            core.uses_texture_instances,
            core.linear_format,
            core.linear_path_format,
        );

        self.configure_ready_surface("transparency");
    }

    #[allow(dead_code)]
    pub fn viewport_size(&self) -> Size<DevicePixels> {
        Size {
            width: DevicePixels(self.surface_config.width as i32),
            height: DevicePixels(self.surface_config.height as i32),
        }
    }

    pub fn sprite_atlas(&self) -> &Arc<WgpuAtlas> {
        &self.atlas
    }

    pub fn supports_dual_source_blending(&self) -> bool {
        self.core().is_some_and(|core| core.dual_source_blending)
    }

    /// Returns `None` once GPU resources have been released by `destroy` or a pending
    /// device recovery.
    pub fn gpu_specs(&self) -> Option<GpuSpecs> {
        let adapter_info = &self.core()?.adapter_info;
        Some(GpuSpecs {
            is_software_emulated: adapter_info.device_type == wgpu::DeviceType::Cpu,
            device_name: adapter_info.name.clone(),
            driver_name: adapter_info.driver.clone(),
            driver_info: adapter_info.driver_info.clone(),
        })
    }

    pub fn max_texture_size(&self) -> u32 {
        self.max_texture_size
    }

    pub fn draw(&mut self, scene: &Scene) -> bool {
        self.transient_skip = false;
        if self.device_lost() {
            if matches!(self.state, RendererState::Ready { .. }) {
                log::error!("GPU device lost; unconfiguring surface until recovery.");
                self.unconfigure_surface();
            }
            return false;
        }

        #[cfg(all(windows, feature = "e2e"))]
        if matches!(self.state, RendererState::Unconfigured { .. }) {
            let _on_screen = OnScreen::begin();
            let drawn = self.filter_layer(scene, None, &mut |layer, _| Some(layer.clone())).is_some();
            // A swapchain would hold the next frame back until the GPU is ready.
            if let Some(core) = self.state.drawable() {
                core.resources.captures.flush(&core.resources.queue);
                let _ = core.resources.device.poll(wgpu::PollType::Wait { submission_index: None, timeout: None });
            }
            self.transient_skip = !drawn;
            return drawn;
        }

        // Bail out early if the surface has been unconfigured (e.g. during
        // Android background/rotation transitions).  Attempting to acquire
        // a texture from an unconfigured surface can block indefinitely on
        // some drivers (Adreno).
        let RendererState::Ready { surface, core } = &mut self.state else {
            return false;
        };

        // Surface acquisition can skip the frame. Commit captured layers first.
        core.resources.captures.flush(&core.resources.queue);
        let _on_screen = OnScreen::begin();
        let prior_error = self.last_surface_error.take().or_else(|| {
            self.device_errors
                .observe_error(&mut self.observed_error_generation)
        });
        if let Some(error) = &prior_error {
            self.failed_frame_count = self.failed_frame_count.saturating_add(1);
            log::error!(
                "GPU error during frame (consecutive failure {}): {error}",
                self.failed_frame_count
            );

            if self.failed_frame_count == 6 {
                core.resources.trim();
                core.resources.atlas_texture_bind_groups.clear();
                self.atlas.clear();
                self.needs_redraw = true;
                return false;
            }
        }

        // Graffitty: configure the surface again after a failure. An app
        // that animates draws every vsync, so a configure that keeps failing
        // backs off to one try a second.
        if self.needs_configure {
            #[cfg(not(target_family = "wasm"))]
            if !self.configure_retry.due(std::time::Instant::now) {
                self.transient_skip = true;
                return false;
            }
            if let Err(err) = configure_surface_checked(surface, &core.resources.device, &self.surface_config) {
                log::error!("surface configure retry failed: {err:#}");
                self.reconfigure_failed();
                return false;
            }
            self.needs_configure = false;
        }

        // Graffitty: the surface's lazy opt-ins, asked once on the first scene
        // that needs each: COPY_SRC for backdrop quads (gpui-apple turns off
        // framebufferOnly) and an sRGB view for LinearLight content (only the
        // srgb-ness may change, with SURFACE_VIEW_FORMATS). One reconfigure
        // covers both; a refused one falls back without the rest.
        let ask_copies = self.surface_copies.is_none()
            && scene.quads.iter().any(|quad| quad.background.composite == QuadComposite::BlurredBackdrop);
        let linear_scene = scene.has_linear_light();
        // Graffitty: without an sRGB format (GLES) there is nothing to opt in to.
        let ask_linear = self.surface_linear.is_none() && linear_scene && core.linear_format.is_some();
        if ask_copies || ask_linear {
            // Metal forbids views of framebufferOnly drawables: there the sRGB
            // view comes with COPY_SRC or not at all.
            let srgb_needs_copies = srgb_view_needs_copies(core.adapter_info.backend);
            let copy_src = (ask_copies || (ask_linear && srgb_needs_copies))
                && self.context.as_ref().is_some_and(|context| {
                    context.borrow().as_ref().is_some_and(|context| {
                        surface.get_capabilities(&context.adapter).usages.contains(wgpu::TextureUsages::COPY_SRC)
                    })
                });
            let wanted = SurfaceOptIns {
                copies: ask_copies && copy_src,
                srgb: core.linear_format.filter(|_| {
                    ask_linear && core.surface_view_formats && (copy_src || !srgb_needs_copies)
                }),
            };
            if let Err(err) = apply_surface_opt_ins(
                &mut self.surface_copies,
                &mut self.surface_linear,
                ask_copies,
                ask_linear,
                &mut self.surface_config,
                wanted,
                srgb_needs_copies,
                |config| configure_surface_checked(surface, &core.resources.device, config),
            ) {
                log::error!("surface revert reconfigure failed: {err:#}");
                // `surface_config` is the configuration before the opt-ins,
                // which the retry configures again.
                self.reconfigure_failed();
                return false;
            }
        }

        let acquire = Clock::start();
        let acquired = surface.get_current_texture();
        acquire.stop(Profile::AcquireNanos);
        let frame = match acquired {
            wgpu::CurrentSurfaceTexture::Success(frame) => frame,
            wgpu::CurrentSurfaceTexture::Suboptimal(frame) => {
                // Textures must be destroyed before the surface can be reconfigured.
                drop(frame);
                if let Err(err) = configure_surface_checked(surface, &core.resources.device, &self.surface_config) {
                    log::error!("suboptimal surface reconfigure failed: {err:#}");
                    self.reconfigure_failed();
                } else {
                    self.transient_skip = true;
                }
                return false;
            }
            wgpu::CurrentSurfaceTexture::Lost | wgpu::CurrentSurfaceTexture::Outdated => {
                if let Err(err) = configure_surface_checked(surface, &core.resources.device, &self.surface_config) {
                    log::error!("lost/outdated surface reconfigure failed: {err:#}");
                    self.reconfigure_failed();
                } else {
                    self.transient_skip = true;
                }
                return false;
            }
            wgpu::CurrentSurfaceTexture::Timeout => {
                self.transient_skip = true;
                return false;
            }
            wgpu::CurrentSurfaceTexture::Occluded => {
                return false;
            }
            wgpu::CurrentSurfaceTexture::Validation => {
                // Also what an unconfigured surface returns. It counts as a
                // failed configure, so a configure that succeeds but leaves
                // acquire failing backs off too.
                self.last_surface_error = Some("Surface texture validation error".to_string());
                self.needs_configure = true;
                #[cfg(not(target_family = "wasm"))]
                self.configure_retry.failed(std::time::Instant::now());
                self.transient_skip = true;
                return false;
            }
        };

        // The acquired texture is the authority on frame dimensions; the surface
        // configuration is only a request.
        let size = Size {
            width: DevicePixels(frame.texture.width() as i32),
            height: DevicePixels(frame.texture.height() as i32),
        };
        let frame_view = frame
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());
        let premultiplied_alpha =
            self.surface_config.alpha_mode == wgpu::CompositeAlphaMode::PreMultiplied;
        // Every Windows swapchain keeps its alpha, see `opaque_alpha_mode`.
        let window_clear = if cfg!(windows) && !self.transparent {
            wgpu::Color::BLACK
        } else {
            wgpu::Color::TRANSPARENT
        };
        let linear_view = (linear_scene && self.surface_linear == Some(true))
            .then(|| core.linear_format)
            .flatten()
            .map(|format| {
                frame.texture.create_view(&wgpu::TextureViewDescriptor { format: Some(format), ..Default::default() })
            });
        let copies = self.surface_copies == Some(true);
        // Graffitty: LinearLight the surface cannot blend in place (GLES and
        // WebGL surfaces have no sRGB view or COPY_SRC) renders offscreen.
        let offscreen = frame.texture.format() == core.target_format
            && offscreen::needs_offscreen(offscreen::SurfaceFrame {
                linear_scene,
                srgb_view: linear_view.is_some(),
                copies,
                view_formats: core.linear_format.is_some(),
                sampled: core.linear_sampled,
            });
        let rendered = if offscreen {
            core.render_offscreen(scene, &frame_view, copies, size, premultiplied_alpha, window_clear)
        } else {
            core.render_pass_with(
                scene,
                &frame_view,
                linear_view.as_ref(),
                copies.then_some(&frame.texture),
                true,
                size,
                premultiplied_alpha,
                window_clear,
                false,
            )
        };
        if let Err(error) = rendered {
            log::error!("{error:#}");
            self.transient_skip = true;
            return false;
        }

        if self.corner_radius > 0. {
            core.mask_corners(&frame.texture, self.corner_radius);
        }
        let present = Clock::start();
        core.resources.queue.present(frame);
        present.stop(Profile::PresentNanos);
        // An atlas reset skips acquisition. Only a clean, presented frame
        // breaks the failure streak.
        if prior_error.is_none() {
            self.failed_frame_count = 0;
        }
        #[cfg(not(target_family = "wasm"))]
        self.configure_retry.presented();
        true
    }
}

impl WgpuRendererCore {
    fn new(
        context: &WgpuContext,
        atlas: Arc<WgpuAtlas>,
        target_format: wgpu::TextureFormat,
        alpha_mode: wgpu::CompositeAlphaMode,
    ) -> Self {
        Self::with_instance_mode(context, atlas, target_format, alpha_mode, context.uses_texture_instances())
    }

    fn with_instance_mode(
        context: &WgpuContext,
        atlas: Arc<WgpuAtlas>,
        target_format: wgpu::TextureFormat,
        alpha_mode: wgpu::CompositeAlphaMode,
        uses_texture_instances: bool,
    ) -> Self {
        let device = Arc::clone(&context.device);
        let queue = Arc::clone(&context.queue);
        let rendering_params = RenderingParameters::new(&context.adapter, target_format);
        let dual_source_blending =
            context.supports_dual_source_blending() && !uses_texture_instances;
        let bind_group_layouts = Self::create_bind_group_layouts(&device, uses_texture_instances);
        let linear_format = linear_light_format(&context.adapter, target_format);
        let linear_path_format =
            linear_path_format(&context.adapter, target_format, rendering_params.path_sample_count);
        let linear_bridge_format = linear_bridge::scratch_format(&context.adapter, target_format);
        let surface_view_formats = context
            .adapter
            .get_downlevel_capabilities()
            .flags
            .contains(wgpu::DownlevelFlags::SURFACE_VIEW_FORMATS);
        let pipelines = Self::create_pipelines(
            &device,
            &bind_group_layouts,
            target_format,
            alpha_mode,
            rendering_params.path_sample_count,
            dual_source_blending,
            uses_texture_instances,
            linear_format,
            linear_path_format,
        );
        let atlas_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("atlas_sampler"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let uniform_alignment = device.limits().min_uniform_buffer_offset_alignment as u64;
        let globals_size = std::mem::size_of::<GlobalParams>() as u64;
        let gamma_size = std::mem::size_of::<GammaParams>() as u64;
        let globals_stride = globals_size.next_multiple_of(uniform_alignment);
        let gamma_offset = (VIEWPORT_SLOTS as u64 + 1) * globals_stride;
        let globals_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("globals_buffer"),
            size: gamma_offset + gamma_size,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let (
            instance_data,
            instance_data_capacity,
            max_instance_data_size,
            instance_data_alignment,
        ) = if uses_texture_instances {
            let max_texture_dimension = device.limits().max_texture_dimension_2d;
            let max_instance_data_size = (u64::from(max_texture_dimension).pow(2)
                * INSTANCE_TEXTURE_TEXEL_SIZE)
                .min(MAX_INSTANCE_BUFFER_SIZE);
            let initial_capacity = (2 * 1024 * 1024).min(max_instance_data_size);
            let (instance_data, capacity) =
                Self::create_instance_texture(&device, initial_capacity, max_texture_dimension);
            (
                instance_data,
                capacity,
                max_instance_data_size,
                INSTANCE_TEXTURE_TEXEL_SIZE,
            )
        } else {
            let max_buffer_size = device
                .limits()
                .max_buffer_size
                .min(device.limits().max_storage_buffer_binding_size)
                .min(MAX_INSTANCE_BUFFER_SIZE);
            let max_buffer_size = max_buffer_size - max_buffer_size % wgpu::COPY_BUFFER_ALIGNMENT;
            let initial_capacity = (2 * 1024 * 1024).min(max_buffer_size);
            let buffer = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("instance_buffer"),
                size: initial_capacity,
                usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            (
                InstanceData::Storage(buffer),
                initial_capacity,
                max_buffer_size,
                wgpu::COPY_BUFFER_ALIGNMENT,
            )
        };
        let bind_globals = |offset| device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("globals_bind_group"),
            layout: &bind_group_layouts.globals,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                        buffer: &globals_buffer,
                        offset,
                        size: NonZeroU64::new(globals_size),
                    }),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                        buffer: &globals_buffer,
                        offset: gamma_offset,
                        size: NonZeroU64::new(gamma_size),
                    }),
                },
            ],
        });
        let globals_bind_groups = std::array::from_fn(|i| bind_globals(i as u64 * globals_stride));
        let path_globals_bind_group = bind_globals(VIEWPORT_SLOTS as u64 * globals_stride);
        let max_texture_size = device.limits().max_texture_dimension_2d;

        let direct = direct_upload::available(&context.adapter, &device, uses_texture_instances);
        Self {
            resources: WgpuResources {
                device,
                queue,
                pipelines,
                bind_group_layouts,
                atlas_sampler,
                atlas_texture_bind_groups: FxHashMap::default(),
                captures: Rc::new(Captures {
                    direct: RefCell::new(direct_upload::DirectRing::new(direct)),
                    ..Default::default()
                }),
                layer_copies: Default::default(),
                patches: PatchTextures::default(),
                globals_buffer,
                uniforms: FrameUniforms::default(),
                globals_bind_groups,
                path_globals_bind_group,
                instance_data,
                instance_bind_group: None,
                path_size: None,
                path_intermediate_texture: None,
                path_intermediate_view: None,
                path_msaa_texture: None,
                path_msaa_view: None,
                path_intermediate_linear: None,
                path_msaa_linear: None,
                path_intermediate_srgb: None,
                backdrop: None,
                linear_copy: None,
                linear_bridge: None,
                offscreen: None,
                present: None,
            },
            atlas,
            globals_stride,
            gamma_offset,
            instance_data_capacity,
            max_instance_data_size,
            instance_data_alignment,
            uses_texture_instances,
            rendering_params,
            is_bgr: false,
            content_origin: [0, 0],
            dual_source_blending,
            adapter_info: context.adapter.get_info(),
            target_format,
            max_texture_size,
            linear_format,
            linear_path_format,
            linear_bridge_format,
            // The sampled shaders decode the stored bytes themselves. An
            // sRGB attachment already does this in the blend unit.
            linear_sampled: matches!(target_format, wgpu::TextureFormat::Rgba8Unorm | wgpu::TextureFormat::Bgra8Unorm),
            linear_parts: Default::default(),
            linear_grouping: linear_grouping(),
            frame_batches: Vec::new(),
            frame_steps: Vec::new(),
            group: GroupScratch::default(),
            surface_view_formats,
            corner_mask: None,
        }
    }

    /// View formats for a render target of `target_format`: its sRGB view
    /// when LinearLight quads can use one (see `linear_view`).
    fn target_view_formats(&self) -> &[wgpu::TextureFormat] {
        self.linear_format.as_slice()
    }

    /// Graffitty: the sRGB view of `texture` LinearLight quads draw through,
    /// made only for a scene with LinearLight quads or paths. Relies on `texture` coming from
    /// `target_view_formats`; the surface opts in on its own (`draw`).
    fn linear_view(&self, scene: &Scene, texture: &wgpu::Texture) -> Option<wgpu::TextureView> {
        let format = self.linear_format?;
        (texture.format() == self.target_format
            && texture.usage().contains(wgpu::TextureUsages::RENDER_ATTACHMENT)
            && scene.has_linear_light())
        .then(|| texture.create_view(&wgpu::TextureViewDescriptor { format: Some(format), ..Default::default() }))
    }

    fn resources(&self) -> &WgpuResources {
        &self.resources
    }

    fn resources_mut(&mut self) -> &mut WgpuResources {
        &mut self.resources
    }

    /// A large workspace can leave its batch and ordering buffers at their
    /// peak capacity long after the user switches to a smaller scene.
    fn trim_caches(&mut self) {
        self.resources.trim();
        self.frame_batches = Vec::new();
        self.frame_steps = Vec::new();
        self.group = GroupScratch::default();
        self.linear_parts = Default::default();
    }

    /// Path rendering goes through an intermediate texture that must match the frame
    /// target's dimensions, so the textures are keyed by size and rebuilt on mismatch.
    /// Graffitty: this only keys them. Each kind is made on its first group
    /// (`ensure_normal_path_targets`, `ensure_linear_path_targets`), so a
    /// frame whose paths all blend over copies (GLES) makes no normal ones.
    fn ensure_intermediate_textures(&mut self, size: Size<DevicePixels>) {
        let size = (size.width.0 as u32, size.height.0 as u32);
        if self.resources.path_size != Some(size) {
            self.resources.drop_path_targets();
            self.resources.path_size = Some(size);
        }
    }

    /// LinearLight paths can share the resolved texture through an sRGB view.
    /// They never use the normal multisample attachment.
    fn ensure_path_intermediate(&mut self, width: u32, height: u32) {
        if self.resources.path_intermediate_texture.is_some() {
            return;
        }
        let format = self.target_format;
        let (texture, view) =
            Self::create_path_intermediate_viewable(
                &self.resources.device,
                format,
                self.linear_format.filter(|_| self.linear_path_format.is_some()).as_slice(),
                width,
                height,
            );
        let binding = self.create_texture_bind_group("path_intermediate_texture_bind_group", &view);
        let resources = &mut self.resources;
        count(Count::Texture, 1);
        resources.path_intermediate_texture = Some(texture);
        resources.path_intermediate_view = Some((view, binding));
    }

    fn ensure_normal_path_targets(&mut self) {
        let Some((width, height)) = self.resources.path_size else {
            return;
        };
        self.ensure_path_intermediate(width, height);
        if self.resources.path_msaa_texture.is_some() || self.rendering_params.path_sample_count <= 1 {
            return;
        }
        let resources = &mut self.resources;
        let (path_msaa_texture, path_msaa_view) = Self::create_msaa_if_needed(
            &resources.device,
            self.target_format,
            width,
            height,
            self.rendering_params.path_sample_count,
        )
        .map(|(texture, view)| (Some(texture), Some(view)))
        .unwrap_or((None, None));
        count(Count::Texture, u64::from(path_msaa_texture.is_some()));
        resources.path_msaa_texture = path_msaa_texture;
        resources.path_msaa_view = path_msaa_view;
    }

    /// Graffitty: the intermediate's sRGB view and an sRGB multisample
    /// target for LinearLight paths, kept for the size `path_size` keys.
    /// A memoryless multisample texture cannot be viewed, hence its own.
    /// Without view formats (GLES) the sRGB intermediate is a texture of its
    /// own too: GL cannot reinterpret or copy between the two formats.
    fn ensure_linear_path_targets(&mut self) -> bool {
        let Some(format) = self.linear_path_format else {
            return false;
        };
        // The sRGB view needs the normal intermediate; copies do not.
        let srgb_view = self.linear_format == Some(format);
        let Some((width, height)) = self.resources.path_size else {
            return false;
        };
        if srgb_view {
            self.ensure_path_intermediate(width, height);
        }
        if self.resources.path_intermediate_linear.is_none() {
            let view = if let Some(texture) = self.resources.path_intermediate_texture.as_ref().filter(|_| srgb_view) {
                texture.create_view(&wgpu::TextureViewDescriptor { format: Some(format), ..Default::default() })
            } else {
                count(Count::Texture, 1);
                let (texture, view) =
                    Self::create_path_intermediate_viewable(&self.resources.device, format, &[], width, height);
                self.resources.path_intermediate_srgb = Some(texture);
                view
            };
            let binding = self.create_texture_bind_group("path_intermediate_linear_bind_group", &view);
            self.resources.path_intermediate_linear = Some((view, binding));
        }
        if self.resources.path_msaa_linear.is_none() {
            let msaa = Self::create_msaa_if_needed(
                &self.resources.device,
                format,
                width,
                height,
                self.rendering_params.path_sample_count,
            );
            count(Count::Texture, u64::from(msaa.is_some()));
            self.resources.path_msaa_linear = msaa;
        }
        true
    }

    #[cfg(all(
        not(target_family = "wasm"),
        any(test, feature = "bench-support", feature = "test-support")
    ))]
    fn render_frame(
        &mut self,
        scene: &Scene,
        target_view: &wgpu::TextureView,
        target: Option<&wgpu::Texture>,
        size: Size<DevicePixels>,
        premultiplied_alpha: bool,
        clear_color: wgpu::Color,
    ) -> Result<()> {
        self.render_pass(scene, target_view, target, size, premultiplied_alpha, clear_color, false)
    }

    #[allow(clippy::too_many_arguments)]
    fn render_pass(
        &mut self,
        scene: &Scene,
        target_view: &wgpu::TextureView,
        target: Option<&wgpu::Texture>,
        size: Size<DevicePixels>,
        premultiplied_alpha: bool,
        clear_color: wgpu::Color,
        defer: bool,
    ) -> Result<()> {
        let linear_view = target.and_then(|texture| self.linear_view(scene, texture));
        self.render_pass_with(scene, target_view, linear_view.as_ref(), target, true, size, premultiplied_alpha, clear_color, defer)
    }

    /// `render_pass` with `linear_view`, the target's sRGB view for
    /// LinearLight draws. Without one the shader blends over a copy. A
    /// readable `target` serves BlurredBackdrop quads only with `backdrops`.
    #[allow(clippy::too_many_arguments)]
    fn render_pass_with(
        &mut self,
        scene: &Scene,
        target_view: &wgpu::TextureView,
        linear_view: Option<&wgpu::TextureView>,
        target: Option<&wgpu::Texture>,
        backdrops: bool,
        size: Size<DevicePixels>,
        premultiplied_alpha: bool,
        clear_color: wgpu::Color,
        defer: bool,
    ) -> Result<()> {
        anyhow::ensure!(
            size.width.0 > 0 && size.height.0 > 0,
            "invalid render target size: {size:?}"
        );
        anyhow::ensure!(
            size.width.0 as u32 <= self.max_texture_size
                && size.height.0 as u32 <= self.max_texture_size,
            "render target size {size:?} exceeds maximum texture dimension {}",
            self.max_texture_size
        );

        let resources = &self.resources;
        self.atlas.before_upload(|| resources.captures.flush(&resources.queue));
        if !scene.paths.is_empty() {
            // Paths upload more instances mid-pass. Start at zero so a full
            // path scene has the same capacity as an isolated draw.
            resources.captures.flush(&resources.queue);
            self.ensure_intermediate_textures(size);
        }

        let gamma_params = GammaParams::new(&self.rendering_params, self.is_bgr);
        let globals = GlobalParams {
            viewport_size: [size.width.0 as f32, size.height.0 as f32],
            premultiplied_alpha: premultiplied_alpha as u32,
            _pad: 0,
            content_origin: self.content_origin.map(|v| v as f32),
            _origin_pad: [0; 2],
        };
        // Paths rasterize into an intermediate texture in scene coordinates.
        let path_globals = GlobalParams {
            premultiplied_alpha: 0,
            content_origin: [0., 0.],
            ..globals
        };
        let WgpuResources { captures, queue, globals_buffer, uniforms, .. } = &mut self.resources;
        let slot = uniforms.scene.iter().position(|entry| {
            entry.as_ref().is_some_and(|p| bytemuck::bytes_of(p) == bytemuck::bytes_of(&globals))
        });
        uniforms.current = slot.unwrap_or_else(|| {
            let slot = uniforms.next;
            uniforms.next = (slot + 1) % VIEWPORT_SLOTS;
            upload_uniform(captures, queue, globals_buffer, slot as u64 * self.globals_stride,
                &mut uniforms.scene[slot], globals);
            slot
        });
        if !scene.paths.is_empty() {
            upload_uniform(captures, queue, globals_buffer, VIEWPORT_SLOTS as u64 * self.globals_stride, &mut uniforms.paths, path_globals);
        }
        upload_uniform(captures, queue, globals_buffer, self.gamma_offset, &mut uniforms.gamma, gamma_params);

        self.record_frame(scene, target_view, linear_view, target, backdrops, clear_color, defer)
            .inspect_err(|_| {
                // Queue writes are staged before encoding; flush them even if the frame fails.
                self.resources.captures.submit(&self.resources.queue, None);
            })
    }

    fn record_frame(
        &mut self,
        scene: &Scene,
        frame_view: &wgpu::TextureView,
        linear_view: Option<&wgpu::TextureView>,
        target: Option<&wgpu::Texture>,
        backdrops: bool,
        clear_color: wgpu::Color,
        defer: bool,
    ) -> Result<()> {
        let record = Clock::start();
        let mut instance_offset = self.resources.captures.end.get();
        let instance_bindings = self
            .write_instances(scene, &mut instance_offset)
            .with_context(|| {
                format!(
                    "scene too large: {} paths, {} shadows, {} quads, {} underlines, {} monochrome sprites, {} subpixel sprites, {} polychrome sprites, {} surfaces",
                    scene.paths.len(),
                    scene.shadows.len(),
                    scene.quads.len(),
                    scene.underlines.len(),
                    scene.monochrome_sprites.len(),
                    scene.subpixel_sprites.len(),
                    scene.polychrome_sprites.len(),
                    scene.surfaces.len(),
                )
            })?;
        let prepare = Clock::start();
        self.prepare_texture_bind_groups(scene);
        prepare.stop(Profile::PrepareNanos);
        let encode = Clock::start();

        let mut encoder =
            self.resources()
                .device
                .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                    label: Some("main_encoder"),
                });

        // Retain pending copies until submission succeeds. If recording
        // fails, the next scene still needs the same terminal updates.
        for copy in self.resources.layer_copies.borrow().iter() {
            let mut target = copy.target.as_image_copy();
            target.origin.y = copy.y;
            encoder.copy_texture_to_texture(copy.source.as_image_copy(), target, copy.source.size());
        }

        {
            count_pass(PassCount::Pass, 1);
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("main_pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: frame_view,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(clear_color),
                        store: wgpu::StoreOp::Store,
                    },
                    depth_slice: None,
                })],
                depth_stencil_attachment: None,
                ..Default::default()
            });

            // Graffitty: backdrop quads sample a copy of the target, taken
            // again only once something else has drawn since.
            let readable = target.filter(|texture| texture.usage().contains(wgpu::TextureUsages::COPY_SRC));
            // Graffitty: an offscreen frame is readable only for LinearLight;
            // backdrops follow the surface's own readability (`backdrops`).
            let backdrop_source = readable.filter(|_| backdrops);
            let mut backdrop: Option<wgpu::BindGroup> = None;
            // Graffitty: mips the frame's backdrop reads touch, found on its first capture.
            let mut backdrop_levels: Option<u32> = None;
            // Graffitty: LinearLight quads switch the pass to the target's
            // sRGB view (same pixels, no copy) until something else draws.
            // `frame_steps` groups their runs so few passes switch.
            let linear_pipeline = self.resources().pipelines.linear_quads.clone();
            let linear_layer_pipeline = self.resources().pipelines.linear_layers.clone();
            let linear = linear_view.zip(linear_pipeline.as_ref());
            // Graffitty: without an sRGB view, LinearLight runs blend over
            // copies of the pixels they write, or through a batched sRGB
            // scratch bridge for overlapping runs on sampleable targets.
            let sampled = readable.filter(|_| linear.is_none() && self.linear_sampled);
            let can_bridge = target.filter(|texture| {
                linear.is_none()
                    && self.linear_sampled
                    && self.linear_bridge_format.is_some()
                    && texture.usage().contains(wgpu::TextureUsages::TEXTURE_BINDING)
            });
            let mut batches = std::mem::take(&mut self.frame_batches);
            batches.clear();
            batches.extend(scene.batches());
            let mut steps = std::mem::take(&mut self.frame_steps);
            frame_steps(
                scene,
                &batches,
                linear.is_some() || sampled.is_some() || can_bridge.is_some(),
                self.linear_grouping,
                &mut self.group,
                &mut steps,
            );
            let mut on_linear_view = false;
            for step in steps.drain(..) {
                let batch = match step {
                    Step::Quads { range, composite } => {
                        let resources = self.resources();
                        if composite == QuadComposite::LinearLight
                            && let Some((view, pipeline)) = linear
                        {
                            if !on_linear_view {
                                drop(pass);
                                pass = continue_pass(&mut encoder, view);
                                count_pass(PassCount::LinearPass, 1);
                                on_linear_view = true;
                            }
                            backdrop = None;
                            self.draw_instances(&instance_bindings.quads, pipeline, instance_range(range), &mut pass);
                            continue;
                        }
                        if composite == QuadComposite::LinearLight
                            && (sampled.is_some() || can_bridge.is_some())
                        {
                            let (mut parts, mut areas) = std::mem::take(&mut self.linear_parts);
                            sampled_parts(scene, range.clone(), &mut parts, &mut areas);
                            if let Some(source) = can_bridge
                                .filter(|_| linear_bridge::should_bridge(parts.len(), sampled.is_some()))
                            {
                                let area = linear_bridge::parts_area(&parts);
                                self.linear_parts = (parts, areas);
                                if let Some(region) = copy_region(area, self.content_origin, source) {
                                    drop(pass);
                                    self.begin_linear_quad_bridge(
                                        &mut encoder,
                                        source,
                                        region,
                                        &instance_bindings.quads,
                                        instance_range(range),
                                    );
                                    pass = continue_pass(&mut encoder, frame_view);
                                    self.end_linear_quad_bridge(&mut pass, source, region);
                                }
                            } else if let Some(source) = sampled {
                                let pipeline = self.linear_quads_sampled();
                                let copy = self.ensure_linear_copy(source);
                                for (range, area) in parts.drain(..) {
                                    let Some(region) = copy_region(area, self.content_origin, source) else {
                                        continue; // Nothing on the target.
                                    };
                                    drop(pass);
                                    copy_texture_region(&mut encoder, source, &copy.0, region);
                                    pass = continue_pass(&mut encoder, frame_view);
                                    let quads = &instance_bindings.quads;
                                    let range = instance_range(range);
                                    pass.set_pipeline(&pipeline);
                                    pass.set_bind_group(0, self.resources().scene_binding(), &[]);
                                    pass.set_bind_group(1, &quads.bind_group, &[]);
                                    pass.set_bind_group(2, &copy.1, &[]);
                                    pass.draw(0..4, quads.first_instance + range.start..quads.first_instance + range.end);
                                }
                                self.linear_parts = (parts, areas);
                            } else {
                                self.linear_parts = (parts, areas);
                            }
                            backdrop = None;
                            continue;
                        }
                        if on_linear_view {
                            drop(pass);
                            pass = continue_pass(&mut encoder, frame_view);
                            on_linear_view = false;
                        }
                        match (composite, backdrop_source) {
                            (QuadComposite::BlurredBackdrop, Some(source)) => {
                                let copy = match backdrop.clone() {
                                    Some(copy) => copy,
                                    None => {
                                        drop(pass);
                                        let levels = *backdrop_levels.get_or_insert_with(|| {
                                            let radius = scene.quads.iter()
                                                .filter_map(|quad| quad.background.backdrop_blur_radius())
                                                .fold(1.0_f32, f32::max);
                                            crate::wgpu_backdrop::levels_for_radius(radius)
                                        });
                                        let copy = self.capture_backdrop(&mut encoder, source, levels);
                                        pass = continue_pass(&mut encoder, frame_view);
                                        backdrop = Some(copy.clone());
                                        copy
                                    }
                                };
                                let range = instance_range(range);
                                let quads = &instance_bindings.quads;
                                pass.set_pipeline(&self.resources().pipelines.backdrop);
                                pass.set_bind_group(0, self.resources().scene_binding(), &[]);
                                pass.set_bind_group(1, &quads.bind_group, &[]);
                                pass.set_bind_group(2, &copy, &[]);
                                pass.draw(0..4, quads.first_instance + range.start..quads.first_instance + range.end);
                            }
                            (QuadComposite::OpaqueAlpha, _) => {
                                // Alpha-only dock fringes belong to the same group.
                                // Keep sampling the original scene, as Metal does.
                                self.draw_instances(
                                    &instance_bindings.quads,
                                    &resources.pipelines.opaque_alpha,
                                    instance_range(range),
                                    &mut pass,
                                );
                            }
                            _ => {
                                backdrop = None;
                                self.draw_instances(
                                    &instance_bindings.quads,
                                    &resources.pipelines.quads,
                                    instance_range(range),
                                    &mut pass,
                                )
                            }
                        }
                        continue;
                    }
                    Step::Batch(index) => &batches[index],
                };
                backdrop = None;
                // Paths and linear-light surfaces manage their own linear view.
                if on_linear_view && !matches!(batch, PrimitiveBatch::Paths(_) | PrimitiveBatch::Surfaces(_)) {
                    drop(pass);
                    pass = continue_pass(&mut encoder, frame_view);
                    on_linear_view = false;
                }
                match batch {
                    // `frame_steps` turns quad batches into `Step::Quads` runs.
                    PrimitiveBatch::Quads(_) => {}
                    PrimitiveBatch::Shadows(range) => self.draw_instances(
                        &instance_bindings.shadows,
                        &self.resources().pipelines.shadows,
                        instance_range(range.clone()),
                        &mut pass,
                    ),
                    PrimitiveBatch::Paths(range) => {
                        let paths = &scene.paths[range.clone()];
                        if paths.is_empty() {
                            continue;
                        }

                        // Graffitty: LinearLight runs rasterize and composite on
                        // their own, in order with the normal paths around them.
                        let linear_paths = (linear_view.is_some() || sampled.is_some())
                            && paths.iter().any(|path| path.color.composite == QuadComposite::LinearLight)
                            && self.ensure_linear_path_targets();
                        let is_linear = |path: &Path<ScaledPixels>| {
                            linear_paths && path.color.composite == QuadComposite::LinearLight
                        };
                        for group in paths.chunk_by(|a, b| is_linear(a) == is_linear(b)) {
                            let linear = is_linear(&group[0]);
                            drop(pass);
                            // Graffitty: without an sRGB view, a LinearLight run
                            // composites over copies of the target, one per part
                            // of its sprites. Rasterizing leaves the target
                            // alone, so the first copy goes before it.
                            let source = sampled.filter(|_| linear && linear_view.is_none());
                            let sprites = path_sprites(group);
                            let (mut parts, mut areas) = std::mem::take(&mut self.linear_parts);
                            parts.clear();
                            let copy = source.map(|source| {
                                self.ensure_sampled_path_pipeline();
                                sampled_sprite_parts(sprites.iter().map(|sprite| &sprite.bounds), &mut parts, &mut areas);
                                let origin = self.content_origin;
                                parts.retain(|(_, area)| copy_region(*area, origin, source).is_some());
                                let copy = self.ensure_linear_copy(source);
                                if let Some(&(_, area)) = parts.first() {
                                    let region = copy_region(area, origin, source).expect("kept on the target");
                                    copy_texture_region(&mut encoder, source, &copy.0, region);
                                }
                                copy
                            });
                            if !linear {
                                self.ensure_normal_path_targets();
                            }
                            let rasterized = self.draw_paths_to_intermediate(
                                &mut encoder,
                                group,
                                &sprites,
                                linear,
                                &mut instance_offset,
                            )?;

                            let srgb_view = linear_view.filter(|_| linear);
                            pass = continue_pass(&mut encoder, srgb_view.unwrap_or(frame_view));
                            count_pass(PassCount::LinearPass, u64::from(srgb_view.is_some()));
                            on_linear_view = srgb_view.is_some();

                            match (rasterized, copy, source) {
                                (Some((sprites, _)), Some((copy, binding)), Some(source)) => {
                                    for (index, (range, area)) in parts.drain(..).enumerate() {
                                        if index > 0 {
                                            drop(pass);
                                            let region = copy_region(area, self.content_origin, source)
                                                .expect("kept on the target");
                                            copy_texture_region(&mut encoder, source, &copy, region);
                                            pass = continue_pass(&mut encoder, frame_view);
                                        }
                                        self.draw_sampled_paths(&sprites, range, &binding, &mut pass);
                                    }
                                }
                                (Some((sprites, count)), None, _) => {
                                    self.draw_paths_from_intermediate(&sprites, count, linear, &mut pass);
                                }
                                _ => {}
                            }
                            self.linear_parts = (parts, areas);
                        }
                    }
                    PrimitiveBatch::Underlines(range) => self.draw_instances(
                        &instance_bindings.underlines,
                        &self.resources().pipelines.underlines,
                        instance_range(range.clone()),
                        &mut pass,
                    ),
                    PrimitiveBatch::MonochromeSprites { texture_id, range } => {
                        self.draw_sprites(
                            &instance_bindings.monochrome_sprites,
                            *texture_id,
                            &self.resources().pipelines.mono_sprites,
                            instance_range(range.clone()),
                            &mut pass,
                        )?;
                    }
                    PrimitiveBatch::SubpixelSprites { texture_id, range } => {
                        let resources = self.resources();
                        self.draw_sprites(
                            &instance_bindings.subpixel_sprites,
                            *texture_id,
                            resources
                                .pipelines
                                .subpixel_sprites
                                .as_ref()
                                .unwrap_or(&resources.pipelines.mono_sprites),
                            instance_range(range.clone()),
                            &mut pass,
                        )?;
                    }
                    PrimitiveBatch::PolychromeSprites { texture_id, range } => {
                        self.draw_sprites(
                            &instance_bindings.polychrome_sprites,
                            *texture_id,
                            &self.resources().pipelines.poly_sprites,
                            instance_range(range.clone()),
                            &mut pass,
                        )?;
                    }
                    PrimitiveBatch::Surfaces(range) => {
                        let layers = &instance_bindings.layers;
                        let device = self.resources().device.clone();
                        let layout = self.resources().bind_group_layouts.texture.clone();
                        let mut cursor = range.start;
                        while let Some((layer, linear_layer, instances)) = next_surface_run(
                            &scene.surfaces,
                            &mut cursor,
                            range.end,
                            layers.first_instance,
                            &device,
                        ) {
                            let texture_binding = {
                                let mut binding = layer.binding.borrow_mut();
                                if binding.as_ref().is_none_or(|(owner, _)| owner != &layout) {
                                    *binding = Some((
                                        layout.clone(),
                                        self.create_texture_bind_group("layer_texture", &layer.view),
                                    ));
                                }
                                binding.as_ref().unwrap().1.clone()
                            };
                            if linear_layer
                                && let Some((view, pipeline)) = linear_view.zip(linear_layer_pipeline.as_ref())
                            {
                                if !on_linear_view {
                                    drop(pass);
                                    pass = continue_pass(&mut encoder, view);
                                    count_pass(PassCount::LinearPass, 1);
                                    on_linear_view = true;
                                }
                                pass.set_pipeline(pipeline);
                                pass.set_bind_group(0, self.resources().scene_binding(), &[]);
                                pass.set_bind_group(1, &layers.bind_group, &[]);
                                pass.set_bind_group(2, &texture_binding, &[]);
                                pass.draw(0..4, instances);
                                continue;
                            }
                            if on_linear_view {
                                drop(pass);
                                pass = continue_pass(&mut encoder, frame_view);
                                on_linear_view = false;
                            }
                            if linear_layer && let Some(source) = sampled {
                                let pipeline = self.linear_layers_sampled();
                                let copy = self.ensure_linear_copy(source);
                                for instance in instances {
                                    let surf = &scene.surfaces[(instance - layers.first_instance) as usize];
                                    let clipped = surf
                                        .bounds
                                        .intersect(&surf.content_mask.bounds)
                                        .intersect(&surf.clip);
                                    let area = [
                                        clipped.origin.x.0.floor(),
                                        clipped.origin.y.0.floor(),
                                        (clipped.origin.x + clipped.size.width).0.ceil(),
                                        (clipped.origin.y + clipped.size.height).0.ceil(),
                                    ];
                                    let Some(region) = copy_region(area, self.content_origin, source) else {
                                        continue;
                                    };
                                    drop(pass);
                                    copy_texture_region(&mut encoder, source, &copy.0, region);
                                    pass = continue_pass(&mut encoder, frame_view);
                                    pass.set_pipeline(&pipeline);
                                    pass.set_bind_group(0, self.resources().scene_binding(), &[]);
                                    pass.set_bind_group(1, &layers.bind_group, &[]);
                                    pass.set_bind_group(2, &texture_binding, &[]);
                                    pass.set_bind_group(3, &copy.1, &[]);
                                    pass.draw(0..4, instance..instance + 1);
                                }
                                continue;
                            }
                            let resources = self.resources();
                            pass.set_pipeline(&resources.pipelines.layers);
                            pass.set_bind_group(0, resources.scene_binding(), &[]);
                            pass.set_bind_group(1, &layers.bind_group, &[]);
                            pass.set_bind_group(2, &texture_binding, &[]);
                            pass.draw(0..4, instances);
                        }
                    }
                }
            }
            // An early error drops these; the next frame allocates again.
            self.frame_batches = batches;
            self.frame_steps = steps;
        }

        encode.stop(Profile::EncodeNanos);
        let finish = Clock::start();
        let commands = encoder.finish();
        finish.stop(Profile::FinishNanos);
        let captures = &self.resources.captures;
        if defer && captures.commands.borrow().len() < 15 {
            captures.end.set(instance_offset);
            captures.commands.borrow_mut().push(commands);
        } else {
            captures.submit(&self.resources.queue, Some(commands));
        }
        // A subsequent capture can reuse the strip because the copy is
        // already encoded before that capture, even in a shared submission.
        for copy in self.resources.layer_copies.borrow_mut().drain(..) {
            if copy.patch.is_some_and(|weak| weak.strong_count() == 0) {
                self.resources.patches.recycle(copy.source);
            }
        }
        record.stop(Profile::RecordNanos);
        Ok(())
    }

    /// Graffitty: renders `scene` into the offscreen frame, through its sRGB
    /// view when render targets allow one, else over copies; then draws the
    /// frame onto `target_view` in one unblended pass. `backdrops`: the
    /// surface itself is readable, so BlurredBackdrop quads may read the
    /// frame; otherwise they draw as they would on the surface.
    #[allow(clippy::too_many_arguments)]
    fn render_offscreen(
        &mut self,
        scene: &Scene,
        target_view: &wgpu::TextureView,
        backdrops: bool,
        size: Size<DevicePixels>,
        premultiplied_alpha: bool,
        clear_color: wgpu::Color,
    ) -> Result<()> {
        let frame = self.ensure_offscreen(size);
        let linear_view = self.linear_view(scene, &frame.texture);
        self.render_pass_with(
            scene,
            &frame.view,
            linear_view.as_ref(),
            Some(&frame.texture),
            backdrops,
            size,
            premultiplied_alpha,
            clear_color,
            true, // Submit the frame and its presentation together below.
        )?;
        let format = self.target_format;
        let resources = &mut self.resources;
        if resources.present.as_ref().is_none_or(|present| present.format != format) {
            resources.present =
                Some(offscreen::Present::new(&resources.device, format, &resources.bind_group_layouts.texture));
        }
        let mut encoder = resources
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("present_offscreen") });
        count_pass(PassCount::Pass, 1);
        resources.present.as_ref().expect("made above").draw(&mut encoder, &frame.binding, target_view);
        resources.captures.submit(&resources.queue, Some(encoder.finish()));
        Ok(())
    }

    /// Graffitty: Pass 1 of the batched sRGB bridge — decodes `region` of
    /// sampleable UNORM `source` into the grow-only sRGB scratch and blends
    /// all quads in `range` with `fs_linear_quad`.
    fn begin_linear_quad_bridge(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        source: &wgpu::Texture,
        region: ([u32; 2], [u32; 2]),
        quads: &InstanceBinding,
        range: Range<u32>,
    ) {
        let Some(srgb_format) = self.linear_bridge_format else {
            return;
        };
        let target_format = self.target_format;
        let WgpuResources {
            device,
            pipelines,
            bind_group_layouts,
            atlas_sampler,
            globals_bind_groups,
            uniforms,
            offscreen,
            linear_bridge,
            ..
        } = &mut self.resources;
        let bridge = linear_bridge.get_or_insert_with(|| {
            linear_bridge::LinearBridge::new(
                device,
                target_format,
                srgb_format,
                &bind_group_layouts.globals,
                &bind_group_layouts.instances,
                &bind_group_layouts.texture,
                &pipelines.module,
            )
        });
        let source_size = [source.width(), source.height()];
        bridge.ensure_scratch(device, &bind_group_layouts.texture, atlas_sampler, source_size[0], source_size[1]);
        let owned;
        let source_binding = match offscreen.as_ref().filter(|frame| &frame.texture == source) {
            Some(frame) => &frame.binding,
            None => {
                let view = source.create_view(&wgpu::TextureViewDescriptor::default());
                owned = texture_bind_group(device, &bind_group_layouts.texture, atlas_sampler, "linear_bridge_source", &view);
                &owned
            }
        };
        let instances = quads.first_instance + range.start..quads.first_instance + range.end;
        bridge.draw_srgb_pass(
            encoder,
            source_binding,
            &globals_bind_groups[uniforms.current],
            &quads.bind_group,
            instances,
            source_size,
            region,
        );
    }

    /// Graffitty: Pass 2 of the batched sRGB bridge — encodes `region` back to
    /// the resumed UNORM target pass and restores the full scissor rect.
    fn end_linear_quad_bridge(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        source: &wgpu::Texture,
        region: ([u32; 2], [u32; 2]),
    ) {
        if let Some(bridge) = self.resources.linear_bridge.as_ref() {
            bridge.draw_encode_back(pass, [source.width(), source.height()], region);
        }
    }

    /// Graffitty: the sampled LinearLight pipeline, built on first use.
    /// Unblended: the shader blends over the copy and writes the result.
    fn linear_quads_sampled(&mut self) -> wgpu::RenderPipeline {
        let format = self.target_format;
        let resources = &mut self.resources;
        let (layouts, pipelines) = (&resources.bind_group_layouts, &mut resources.pipelines);
        let module = &pipelines.module;
        pipelines
            .linear_quads_sampled
            .get_or_insert_with(|| {
                create_render_pipeline(
                    &resources.device,
                    "linear_quads_sampled",
                    ["vs_quad", "fs_linear_quad_sampled"],
                    &[Some(&layouts.globals), Some(&layouts.instances), Some(&layouts.texture)],
                    wgpu::PrimitiveTopology::TriangleStrip,
                    &[Some(wgpu::ColorTargetState { format, blend: None, write_mask: wgpu::ColorWrites::ALL })],
                    1,
                    module,
                )
            })
            .clone()
    }

    /// The path composite reads both the rasterized path and its destination.
    fn ensure_sampled_path_pipeline(&mut self) {
        let format = self.target_format;
        let resources = &mut self.resources;
        let layouts = &resources.bind_group_layouts;
        let module = &resources.pipelines.module;
        resources.pipelines.linear_paths_sampled.get_or_insert_with(|| {
            let texture = Some(&layouts.texture);
            create_render_pipeline(
                &resources.device,
                "linear_paths_sampled",
                ["vs_path", "fs_path_linear_sampled"],
                &[Some(&layouts.globals), Some(&layouts.instances), texture, texture],
                wgpu::PrimitiveTopology::TriangleStrip,
                &[Some(wgpu::ColorTargetState { format, blend: None, write_mask: wgpu::ColorWrites::ALL })],
                1,
                module,
            )
        });
    }

    /// Graffitty: the sampled LinearLight layer pipeline, built on first use.
    /// Unblended: the shader blends the linear layer over the destination copy.
    fn linear_layers_sampled(&mut self) -> wgpu::RenderPipeline {
        let format = self.target_format;
        let resources = &mut self.resources;
        let (layouts, pipelines) = (&resources.bind_group_layouts, &mut resources.pipelines);
        let module = &pipelines.module;
        let texture = Some(&layouts.texture);
        pipelines
            .linear_layers_sampled
            .get_or_insert_with(|| {
                create_render_pipeline(
                    &resources.device,
                    "linear_layers_sampled",
                    ["vs_layer", "fs_linear_layer_sampled"],
                    &[Some(&layouts.globals), Some(&layouts.instances), texture, texture],
                    wgpu::PrimitiveTopology::TriangleStrip,
                    &[Some(wgpu::ColorTargetState { format, blend: None, write_mask: wgpu::ColorWrites::ALL })],
                    1,
                    module,
                )
            })
            .clone()
    }

    /// Graffitty: the offscreen frame, target sized and formatted; remade
    /// on resize. Its sRGB view format matches every other render target's.
    fn ensure_offscreen(&mut self, size: Size<DevicePixels>) -> offscreen::OffscreenFrame {
        let (width, height) = (size.width.0 as u32, size.height.0 as u32);
        let format = self.target_format;
        if let Some(frame) = self.resources.offscreen.as_ref().filter(|frame| {
            (frame.texture.width(), frame.texture.height(), frame.texture.format()) == (width, height, format)
        }) {
            return frame.clone();
        }
        self.resources.offscreen = None;
        count(Count::Texture, 1);
        let texture = self.resources.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("offscreen_frame"),
            size: wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            // Drawn into, read by copies and backdrops, sampled by the present pass.
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_SRC,
            view_formats: self.target_view_formats(),
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let binding = self.create_texture_bind_group("offscreen_frame_bind_group", &view);
        let frame = offscreen::OffscreenFrame { texture, view, binding };
        self.resources.offscreen = Some(frame.clone());
        frame
    }

    /// Copies and textureLoad use identical pixel coordinates. A smaller
    /// layer can share the frame's scratch texture without rescaling.
    fn ensure_linear_copy(&mut self, source: &wgpu::Texture) -> (wgpu::Texture, wgpu::BindGroup) {
        let matches = |texture: &wgpu::Texture| {
            texture.format() == source.format()
                && texture.width() >= source.width()
                && texture.height() >= source.height()
        };
        if let Some(copy) = self.resources.linear_copy.as_ref().filter(|(texture, _)| matches(texture)) {
            return copy.clone();
        }
        count(Count::Texture, 1);
        let texture = self.resources.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("linear_copy"),
            size: wgpu::Extent3d { width: source.width(), height: source.height(), depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: source.format(),
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let binding = self.create_texture_bind_group("linear_copy_bind_group", &view);
        self.resources.linear_copy = Some((texture, binding));
        self.resources.linear_copy.clone().expect("made above")
    }

    /// Graffitty: copies `source` for the backdrop quads that follow.
    fn capture_backdrop(&mut self, encoder: &mut wgpu::CommandEncoder, source: &wgpu::Texture, levels: u32) -> wgpu::BindGroup {
        let resources = &mut self.resources;
        if resources.backdrop.as_ref().is_some_and(|b| b.format != source.format()) {
            resources.backdrop = None;
        }
        let backdrop = resources.backdrop.get_or_insert_with(|| {
            crate::wgpu_backdrop::Backdrop::new(&resources.device, source.format(), &resources.bind_group_layouts.texture)
        });
        backdrop.capture_levels(&resources.device, encoder, source, levels).clone()
    }

    fn create_texture_bind_group(
        &self,
        label: &str,
        texture_view: &wgpu::TextureView,
    ) -> wgpu::BindGroup {
        let resources = self.resources();
        texture_bind_group(
            &resources.device,
            &resources.bind_group_layouts.texture,
            &resources.atlas_sampler,
            label,
            texture_view,
        )
    }

    fn prepare_texture_bind_groups(&mut self, scene: &Scene) {
        let mut texture_ids = SmallVec::<[AtlasTextureId; 8]>::new();
        // Atlas lookup is independent of draw order. Skip consecutive glyphs
        // on the same page without merging all the scene's primitive lists.
        let mut add = |id| {
            if !texture_ids.contains(&id) {
                texture_ids.push(id);
            }
        };
        for run in scene.monochrome_sprites.chunk_by(|a, b| a.tile.texture_id == b.tile.texture_id) {
            add(run[0].tile.texture_id);
        }
        for run in scene.subpixel_sprites.chunk_by(|a, b| a.tile.texture_id == b.tile.texture_id) {
            add(run[0].tile.texture_id);
        }
        for run in scene.polychrome_sprites.chunk_by(|a, b| a.tile.texture_id == b.tile.texture_id) {
            add(run[0].tile.texture_id);
        }

        // A layer and its parent may use different atlas pages. Keep bindings
        // across both passes while their original textures are still live.
        self.resources.atlas_texture_bind_groups.retain(|id, cached| {
            texture_ids.contains(id) || self.atlas.get_texture_info(*id)
                .is_some_and(|info| info.generation == cached.texture_generation)
        });

        for texture_id in texture_ids {
            let Some(texture_info) = self.atlas.get_texture_info(texture_id) else {
                self.resources_mut()
                    .atlas_texture_bind_groups
                    .remove(&texture_id);
                continue;
            };
            let is_current = self
                .resources()
                .atlas_texture_bind_groups
                .get(&texture_id)
                .is_some_and(|cached| cached.texture_generation == texture_info.generation);
            if is_current {
                continue;
            }

            let bind_group =
                self.create_texture_bind_group("atlas_texture_bind_group", &texture_info.view);
            self.resources_mut().atlas_texture_bind_groups.insert(
                texture_id,
                CachedTextureBindGroup {
                    texture_generation: texture_info.generation,
                    bind_group,
                },
            );
        }
    }

    fn draw_instances(
        &self,
        instances: &InstanceBinding,
        pipeline: &wgpu::RenderPipeline,
        range: Range<u32>,
        pass: &mut wgpu::RenderPass<'_>,
    ) {
        if range.is_empty() {
            return;
        }
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, self.resources().scene_binding(), &[]);
        pass.set_bind_group(1, &instances.bind_group, &[]);
        pass.draw(
            0..4,
            instances.first_instance + range.start..instances.first_instance + range.end,
        );
    }

    fn draw_sprites(
        &self,
        sprite_instances: &InstanceBinding,
        texture_id: AtlasTextureId,
        pipeline: &wgpu::RenderPipeline,
        range: Range<u32>,
        pass: &mut wgpu::RenderPass<'_>,
    ) -> Result<()> {
        if range.is_empty() {
            return Ok(());
        }
        let resources = self.resources();
        // The atlas has released this texture; the batch belongs to a stale
        // paint that will be replaced once its view re-renders.
        let Some(texture) = resources.atlas_texture_bind_groups.get(&texture_id) else {
            return Ok(());
        };
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, resources.scene_binding(), &[]);
        pass.set_bind_group(1, &sprite_instances.bind_group, &[]);
        pass.set_bind_group(2, &texture.bind_group, &[]);
        pass.draw(
            0..4,
            sprite_instances.first_instance + range.start
                ..sprite_instances.first_instance + range.end,
        );
        Ok(())
    }

    /// `linear`: sample the intermediate's sRGB view (premultiplied linear)
    /// onto the target's sRGB view, so the composite blends in linear light.
    fn draw_paths_from_intermediate(
        &self,
        instances: &InstanceBinding,
        count: u32,
        linear: bool,
        pass: &mut wgpu::RenderPass<'_>,
    ) {
        let resources = self.resources();
        let (pipeline, intermediate) = if linear {
            (resources.pipelines.linear_paths.as_ref(), &resources.path_intermediate_linear)
        } else {
            (Some(&resources.pipelines.paths), &resources.path_intermediate_view)
        };
        let (Some(pipeline), Some((_, texture))) = (pipeline, intermediate) else {
            return;
        };
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, resources.scene_binding(), &[]);
        pass.set_bind_group(1, &instances.bind_group, &[]);
        pass.set_bind_group(2, texture, &[]);
        pass.draw(
            0..4,
            instances.first_instance..instances.first_instance + count,
        );
    }

    /// Graffitty: sprites `range` of a LinearLight run without the target's
    /// sRGB view, blended over `copy` (`fs_path_linear_sampled`).
    fn draw_sampled_paths(
        &self,
        sprites: &InstanceBinding,
        range: Range<usize>,
        copy: &wgpu::BindGroup,
        pass: &mut wgpu::RenderPass<'_>,
    ) {
        let resources = self.resources();
        let (Some(pipeline), Some((_, intermediate))) =
            (resources.pipelines.linear_paths_sampled.as_ref(), &resources.path_intermediate_linear)
        else {
            return;
        };
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, resources.scene_binding(), &[]);
        pass.set_bind_group(1, &sprites.bind_group, &[]);
        pass.set_bind_group(2, intermediate, &[]);
        pass.set_bind_group(3, copy, &[]);
        pass.draw(
            0..4,
            sprites.first_instance + range.start as u32..sprites.first_instance + range.end as u32,
        );
    }

    /// `linear` rasterizes premultiplied linear color into the intermediate's
    /// sRGB view (`ensure_linear_path_targets` must have succeeded).
    fn draw_paths_to_intermediate(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        paths: &[Path<ScaledPixels>],
        sprites: &[PathSprite],
        linear: bool,
        instance_offset: &mut u64,
    ) -> Result<Option<(InstanceBinding, u32)>> {
        let count = paths.iter().map(|p| p.vertices.len()).sum::<usize>();
        if count == 0 {
            return Ok(None);
        }
        let mut vertices = Vec::with_capacity(count);
        // A curve can have hundreds of vertices. Upload its background and clip once
        // and index it from every triangle. Keep clipping in the vertex stage
        // to preserve coverage when a clip edge falls between pixels.
        // ANGLE can report a zero-based vertex ID for a nonzero first
        // vertex. Texture-backed draws start at vertex zero and address
        // both arrays in words relative to the batch's first instance.
        let texture_styles = (count * std::mem::size_of::<PathRasterizationVertex>())
            .next_multiple_of(INSTANCE_TEXTURE_TEXEL_SIZE as usize) / 4;
        let mut styles = Vec::with_capacity(paths.len());
        for (index, path) in paths.iter().enumerate() {
            styles.push(PathStyle {
                color: path.color,
                bounds: path.clipped_bounds(),
            });
            vertices.extend(path.vertices.iter().map(|v| PathRasterizationVertex {
                xy_position: v.xy_position,
                st_position: v.st_position,
                style: if self.uses_texture_instances {
                    (texture_styles + index * (std::mem::size_of::<PathStyle>() / 4)) as u32
                } else { index as u32 },
                pad: 0,
            }));
        }

        // SAFETY: path vertices and sprites are packed repr(C) shader records.
        let mut arrays = unsafe {
            [
                InstanceArray::new(&vertices),
                InstanceArray::new(&styles),
                InstanceArray::new(sprites),
            ]
        };
        if self.uses_texture_instances {
            // Consecutive texel-aligned slices, indexed as u32 words.
            arrays[0].stride = 4;
            arrays[1].stride = 4;
        }
        let [vertex_binding, style_binding, sprite_binding] =
            self.upload_instances(instance_offset, arrays)?;
        if self.uses_texture_instances {
            debug_assert_eq!(
                style_binding.first_instance,
                vertex_binding.first_instance + texture_styles as u32,
                "path styles must follow the vertices in the instance texture"
            );
        }
        let resources = self.resources();
        let (intermediate, msaa, pipeline) = if linear {
            (
                &resources.path_intermediate_linear,
                resources.path_msaa_linear.as_ref().map(|(_, view)| view),
                resources.pipelines.linear_path_rasterization.as_ref(),
            )
        } else {
            (
                &resources.path_intermediate_view,
                resources.path_msaa_view.as_ref(),
                Some(&resources.pipelines.path_rasterization),
            )
        };
        let (Some((path_intermediate_view, _)), Some(pipeline)) = (intermediate.as_ref(), pipeline) else {
            return Ok(None);
        };

        let (target_view, resolve_target) = if let Some(msaa_view) = msaa {
            (msaa_view, Some(path_intermediate_view))
        } else {
            (path_intermediate_view, None)
        };

        {
            count_pass(PassCount::Pass, 1);
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("path_rasterization_pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: target_view,
                    resolve_target,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                        // Only the resolved image is sampled by the composite.
                        store: if resolve_target.is_some() {
                            wgpu::StoreOp::Discard
                        } else {
                            wgpu::StoreOp::Store
                        },
                    },
                    depth_slice: None,
                })],
                depth_stencil_attachment: None,
                ..Default::default()
            });

            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, &resources.path_globals_bind_group, &[]);
            pass.set_bind_group(1, &vertex_binding.bind_group, &[]);
            // The vertex shader reads two views of the same storage buffer.
            // WebGL decodes both arrays from the one integer texture.
            if !self.uses_texture_instances {
                pass.set_bind_group(2, &style_binding.bind_group, &[]);
            }
            let (first, base) = if self.uses_texture_instances {
                (0, vertex_binding.first_instance)
            } else {
                // Storage transport keeps `first_vertex != 0`; ANGLE/GLES without
                // non-16-byte storage bindings stays on texture mode (`wgpu_context.rs`).
                (vertex_binding.first_instance, style_binding.first_instance)
            };
            pass.draw(first..first + vertices.len() as u32, base..base + 1);
        }

        Ok(Some((sprite_binding, sprites.len() as u32)))
    }

}

impl WgpuRenderer {
    /// Release GPU scratch and CPU draw lists on a memory warning.
    pub fn clear_caches(&mut self) {
        if let Some(core) = self.core_mut() {
            core.trim_caches();
        }
    }

    /// Mark the surface as unconfigured so rendering is skipped until a new
    /// surface is provided via [`replace_surface`](Self::replace_surface).
    ///
    /// This does **not** drop the renderer — the device, queue, atlas, and
    /// pipelines stay alive.  Use this when the native window is destroyed
    /// (e.g. Android `TerminateWindow`) but you intend to re-create the
    /// surface later without losing cached atlas textures.
    pub fn unconfigure_surface(&mut self) {
        #[cfg(target_os = "android")]
        {
            self.pending_gpu = None;
        }
        self.state = match std::mem::replace(&mut self.state, RendererState::Released) {
            RendererState::Ready { core, surface } => {
                drop(surface);
                RendererState::Unconfigured { core }
            }
            state @ (RendererState::Unconfigured { .. } | RendererState::Released) => state,
        };
        // Drop intermediate textures since they reference the old surface size.
        if let Some(core) = self.core_mut() {
            core.trim_caches();
        }
    }

    /// Replace the wgpu surface with a new one (e.g. after Android destroys
    /// and recreates the native window).  Keeps the device, queue, atlas, and
    /// all pipelines intact so cached `AtlasTextureId`s remain valid.
    ///
    /// The `instance` **must** be the same [`wgpu::Instance`] that was used to
    /// create the adapter and device (i.e. from the [`WgpuContext`]).  Using a
    /// different instance will cause a "Device does not exist" panic because
    /// the wgpu device is bound to its originating instance.
    #[cfg(not(target_family = "wasm"))]
    pub fn replace_surface<W: HasWindowHandle>(
        &mut self,
        window: &W,
        config: WgpuSurfaceConfig,
        instance: &wgpu::Instance,
    ) -> anyhow::Result<()> {
        self.unconfigure_surface();
        if self.device_lost() {
            anyhow::bail!("Cannot replace surface: GPU device is lost");
        }
        anyhow::ensure!(
            config.size.width.0 > 0 && config.size.height.0 > 0,
            "Cannot replace surface with non-positive size: {:?}",
            config.size
        );
        let window_handle = window
            .window_handle()
            .map_err(|e| anyhow::anyhow!("Failed to get window handle: {e}"))?;

        // Drop any old surface BEFORE creating a new one so Vulkan never sees
        // two live surfaces on the same ANativeWindow (`ERROR_NATIVE_WINDOW_IN_USE_KHR`).
        let mut core = match std::mem::replace(&mut self.state, RendererState::Released) {
            RendererState::Ready {
                core,
                surface: old_surface,
            } => {
                drop(old_surface);
                core
            }
            RendererState::Unconfigured { core } => core,
            RendererState::Released => {
                anyhow::bail!("Cannot replace the surface: GPU resources have been released")
            }
        };

        let surface = match create_surface(instance, window_handle.as_raw()) {
            Ok(surface) => surface,
            Err(err) => {
                self.state = RendererState::Unconfigured { core };
                return Err(err);
            }
        };

        let max_dim = self.max_texture_size.max(1);
        let width = (config.size.width.0 as u32).clamp(1, max_dim);
        let height = (config.size.height.0 as u32).clamp(1, max_dim);

        let alpha_mode = if config.transparent {
            self.transparent_alpha_mode
        } else {
            self.opaque_alpha_mode
        };

        self.transparent = config.transparent;
        self.surface_config.width = width;
        self.surface_config.height = height;
        self.surface_config.alpha_mode = alpha_mode;
        // Graffitty: the next backdrop quad asks the new surface for copies.
        self.surface_config.usage = wgpu::TextureUsages::RENDER_ATTACHMENT;
        self.surface_copies = None;
        // Likewise the next LinearLight quad asks it for sRGB views.
        self.surface_config.view_formats.clear();
        self.surface_linear = None;
        if let Some(mode) = config.preferred_present_mode {
            // Graffitty: as at creation, only a mode the new surface supports;
            // configuring an unsupported one panics (Mailbox on FIFO-only GPUs).
            let supported = self.context.as_ref().is_some_and(|context| {
                context.borrow().as_ref().is_some_and(|context| {
                    surface.get_capabilities(&context.adapter).present_modes.contains(&mode)
                })
            });
            self.surface_config.present_mode = if supported { mode } else { wgpu::PresentMode::Fifo };
        }

        if let Err(err) = configure_surface_checked(&surface, &core.resources.device, &self.surface_config) {
            drop(surface);
            core.resources.invalidate_intermediate_textures();
            self.state = RendererState::Unconfigured { core };
            return Err(err);
        }
        core.resources.invalidate_intermediate_textures();
        self.state = RendererState::Ready { surface, core };
        self.needs_configure = false;
        // A new native window must not inherit the old surface's backoff.
        #[cfg(not(target_family = "wasm"))]
        {
            self.configure_retry = Default::default();
            self.skipped_frames = Default::default();
        }

        Ok(())
    }

    pub fn destroy(&mut self) {
        if let Some(core) = self.core_mut() {
            core.resources.captures.flush(&core.resources.queue);
        }
        // Release surface-bound GPU resources eagerly so the underlying native
        // window can be destroyed before the renderer itself is dropped.
        self.state = RendererState::Released;
    }

    /// Returns true if the GPU device was lost and recovery is needed.
    pub fn device_lost(&self) -> bool {
        self.device_errors.device_lost()
    }

    /// Graffitty tests: behave as after a device loss, which a test cannot
    /// cause on a real GPU.
    #[cfg(feature = "test-support")]
    pub fn simulate_device_lost(&self) {
        self.device_errors.simulate_lost();
    }

    /// Graffitty tests: acquires the next surface texture and hands it to
    /// the caller. While it is held, configures and acquires fail as on a
    /// real surface error; dropping it discards the frame.
    #[cfg(feature = "test-support")]
    pub fn hold_surface_texture(&mut self) -> Option<wgpu::SurfaceTexture> {
        let RendererState::Ready { surface, .. } = &self.state else {
            return None;
        };
        match surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(frame)
            | wgpu::CurrentSurfaceTexture::Suboptimal(frame) => Some(frame),
            _ => None,
        }
    }

    /// Graffitty tests: fail a configure inside `draw`, as a lost or
    /// outdated surface whose reconfigure is refused would.
    #[cfg(feature = "test-support")]
    pub fn simulate_reconfigure_failure(&mut self) {
        self.reconfigure_failed();
    }

    /// Graffitty tests: failed surface configures since the last presented
    /// frame, and whether one is pending.
    #[cfg(all(feature = "test-support", not(target_family = "wasm")))]
    pub fn surface_configure_failures(&self) -> (u32, bool) {
        (self.configure_retry.failures(), self.needs_configure)
    }

    /// Whether the renderer has a configured surface to draw into. On
    /// iOS and the web `draw` unconfigures it when a reconfigure
    /// fails; `replace_surface` or `recover_with_config` restores it. A
    /// lost device unconfigures it everywhere until recovery.
    pub fn is_configured(&self) -> bool {
        matches!(self.state, RendererState::Ready { .. })
    }

    /// Wake an idle window once the recovery backoff expires.
    #[cfg(not(target_family = "wasm"))]
    pub fn recovery_due(&self) -> bool {
        recovery_due_at(self.device_lost(), self.recovery_retry_after, std::time::Instant::now)
    }

    /// Consume a skipped draw on a visible desktop refresh tick. Once the
    /// device is lost, only the recovery deadline can wake the window.
    #[cfg(not(target_family = "wasm"))]
    pub fn take_redraw_due(&mut self) -> bool {
        if self.device_lost() {
            return recovery_due_at(true, self.recovery_retry_after, std::time::Instant::now);
        }
        self.skipped_frames.take_due(std::time::Instant::now)
    }

    /// A recovered atlas needs a freshly painted scene on the next frame.
    /// Returns whether the platform should request that full repaint.
    #[cfg(not(target_family = "wasm"))]
    pub fn draw_with_window<W>(&mut self, scene: &Scene, window: &W) -> bool
    where
        W: HasWindowHandle + HasDisplayHandle + std::fmt::Debug + Send + Sync + Clone + 'static,
    {
        self.draw_with_window_result(scene, window).1
    }

    /// Return (presented, repaint required) for hosts tracking compositor callbacks.
    #[cfg(not(target_family = "wasm"))]
    pub fn draw_with_window_result<W>(&mut self, scene: &Scene, window: &W) -> (bool, bool)
    where
        W: HasWindowHandle + HasDisplayHandle + std::fmt::Debug + Send + Sync + Clone + 'static,
    {
        self.draw_with_recovery(scene, |renderer| renderer.recover(window))
    }

    /// Track transient skips when the platform manages device recovery itself.
    #[cfg(not(target_family = "wasm"))]
    pub fn draw_with_retry(&mut self, scene: &Scene) -> bool {
        let presented = self.draw(scene);
        self.skipped_frames.record(presented, self.transient_skip, std::time::Instant::now);
        presented
    }

    /// # Safety
    /// Pass the same live layer as in `from_metal_layer`.
    #[cfg(target_os = "macos")]
    pub unsafe fn draw_with_metal_layer(&mut self, scene: &Scene, layer: *mut std::ffi::c_void) -> bool {
        self.draw_with_recovery(scene, |renderer| {
            renderer.recover_surface(renderer.current_config(), None, |instance| {
                // SAFETY: the AppKit renderer retains this layer for the lifetime of the surface.
                Ok(unsafe { instance.create_surface_unsafe(wgpu::SurfaceTargetUnsafe::CoreAnimationLayer(layer))? })
            })
        }).1
    }

    #[cfg(not(target_family = "wasm"))]
    fn draw_with_recovery(&mut self, scene: &Scene, recover: impl FnOnce(&mut Self) -> anyhow::Result<()>) -> (bool, bool) {
        if !self.device_lost() {
            let presented = self.draw_with_retry(scene);
            if !self.device_lost() {
                return (presented, self.needs_redraw());
            }
        }
        // Recovery repaints on its own; a stale skip must not force more.
        self.skipped_frames = Default::default();
        let now = std::time::Instant::now();
        if self.recovery_retry_after.is_some_and(|deadline| now < deadline) {
            return (false, false);
        }
        match recover(self) {
            Ok(()) => (false, true),
            Err(err) => {
                self.recovery_retry_after = Some(now + std::time::Duration::from_secs(1));
                log::error!("GPU recovery failed: {err:#}");
                (false, false)
            }
        }
    }

    /// Demand-driven loops arm one wake after each draw and replace it
    /// with the next draw's deadline. A successful draw cancels the wake.
    #[cfg(not(target_family = "wasm"))]
    pub fn redraw_deadline(&self) -> Option<std::time::Instant> {
        if self.device_lost() {
            Some(self.recovery_retry_after.unwrap_or_else(std::time::Instant::now))
        } else {
            self.skipped_frames.deadline()
        }
    }

    /// Returns true if a redraw is needed because GPU state was cleared.
    /// Calling this method clears the flag.
    pub fn needs_redraw(&mut self) -> bool {
        std::mem::take(&mut self.needs_redraw)
    }

    /// Recovers from a lost GPU device by recreating the renderer with a new context.
    ///
    /// Call this after detecting `device_lost()` returns true.
    ///
    /// This method coordinates recovery across multiple windows:
    /// - The first window to call this will recreate the shared context
    /// - Subsequent windows will adopt the already-recovered context
    #[cfg(not(target_family = "wasm"))]
    pub fn recover<W>(&mut self, window: &W) -> anyhow::Result<()>
    where
        W: HasWindowHandle + HasDisplayHandle + std::fmt::Debug + Send + Sync + Clone + 'static,
    {
        self.recover_with_config(window, self.current_config())
    }

    #[cfg(not(target_family = "wasm"))]
    fn current_config(&self) -> WgpuSurfaceConfig {
        WgpuSurfaceConfig {
            size: gpui::Size {
                width: gpui::DevicePixels(self.surface_config.width as i32),
                height: gpui::DevicePixels(self.surface_config.height as i32),
            },
            transparent: self.transparent,
            preferred_present_mode: Some(self.surface_config.present_mode),
        }
    }

    #[cfg(not(target_family = "wasm"))]
    pub fn recover_with_config<W>(&mut self, window: &W, config: WgpuSurfaceConfig) -> anyhow::Result<()>
    where
        W: HasWindowHandle + HasDisplayHandle + std::fmt::Debug + Send + Sync + Clone + 'static,
    {
        let window_handle = window
            .window_handle()
            .map_err(|e| anyhow::anyhow!("Failed to get window handle: {e}"))?;

        self.recover_surface(config, Some(Box::new(window.clone())), |instance| {
            create_surface(instance, window_handle.as_raw())
        })
    }

    #[cfg(not(target_family = "wasm"))]
    fn recover_surface(
        &mut self,
        config: WgpuSurfaceConfig,
        display: Option<Box<dyn wgpu::wgt::WgpuHasDisplayHandle>>,
        make_surface: impl Fn(&wgpu::Instance) -> anyhow::Result<wgpu::Surface<'static>>,
    ) -> anyhow::Result<()> {
        let gpu_context = self.context.as_ref().expect("recover requires gpu_context");

        // The shared context as this recovery finds it: possibly already
        // replaced by another window's recovery.
        let current = gpu_context
            .borrow()
            .as_ref()
            .map(|ctx| (ctx.device_lost(), ctx.instance.clone()));

        // Vulkan permits only one surface per native window, including when a
        // sibling already installed a replacement device.
        self.state = RendererState::Released;
        // A working context keeps serving the new surface, so a surface
        // replacement that failed for a transient reason keeps its device,
        // pipelines and atlas. Only an adapter that cannot present to the
        // new surface (no formats) needs a new one, as a lost device does.
        let reused = match &current {
            Some((false, instance)) => Some(make_surface(instance)?),
            _ => None,
        };
        let serves = reused.as_ref().is_some_and(|surface| {
            gpu_context
                .borrow()
                .as_ref()
                .is_some_and(|ctx| ctx.check_compatible_with_surface(surface).is_ok())
        });
        let needs_new_context = recreates_context(current.as_ref().map(|(lost, _)| *lost), serves);
        // Dropped first when the context is replaced: one surface per window.
        let surface = match reused.filter(|_| !needs_new_context) {
            Some(surface) => surface,
            None => {
                if current.as_ref().is_some_and(|(lost, _)| !lost) {
                    log::warn!("GPU context cannot present to the new surface, recreating it...");
                } else {
                    log::warn!("GPU device lost, recreating context...");
                }

                *gpu_context.borrow_mut() = None;

                let instance = WgpuContext::instance(display);
                let surface = make_surface(&instance)?;
                let new_context = WgpuContext::new(
                    instance,
                    &surface,
                    &config,
                    self.compositor_gpu,
                )?;
                *gpu_context.borrow_mut() = Some(new_context);
                surface
            }
        };

        let gpu_context = Rc::clone(gpu_context);
        let ctx_ref = gpu_context.borrow();
        let context = ctx_ref.as_ref().expect("context should exist");

        let is_bgr = self.is_bgr;
        let content_origin = self.content_origin;
        let text_contrast = self.text_contrast;
        let corner_radius = self.corner_radius;
        let recovered = Self::new_internal(
            Some(gpu_context.clone()),
            context,
            surface,
            config,
            needs_new_context,
            self.compositor_gpu,
            self.atlas.clone(),
        )?;
        self.atlas.handle_device_lost(context);
        *self = recovered;
        self.set_subpixel_layout(is_bgr);
        self.set_content_origin(content_origin);
        self.apply_text_contrast(text_contrast);
        self.set_corner_radius(corner_radius);

        log::info!("GPU recovery complete");
        Ok(())
    }
}

#[cfg(all(
    not(target_family = "wasm"),
    any(test, feature = "bench-support", feature = "test-support")
))]
struct HeadlessRenderTarget {
    texture: wgpu::Texture,
    view: wgpu::TextureView,
}

#[cfg(all(
    not(target_family = "wasm"),
    any(test, feature = "bench-support", feature = "test-support")
))]
impl HeadlessRenderTarget {
    fn size(&self) -> Size<DevicePixels> {
        Size {
            width: DevicePixels(self.texture.width() as i32),
            height: DevicePixels(self.texture.height() as i32),
        }
    }
}

#[cfg(all(
    not(target_family = "wasm"),
    any(test, feature = "bench-support", feature = "test-support")
))]
pub struct WgpuHeadlessRenderer {
    context: WgpuContext,
    core: WgpuRendererCore,
    render_target: Option<HeadlessRenderTarget>,
    observed_error_generation: u64,
}

#[cfg(all(
    not(target_family = "wasm"),
    any(test, feature = "bench-support", feature = "test-support")
))]
impl WgpuHeadlessRenderer {
    pub fn new() -> anyhow::Result<Self> {
        let (context, target_format) = WgpuContext::new_headless()?;
        // The device may be shared with earlier renderers; observe only errors raised from
        // here on, including any while this renderer builds its pipelines.
        let observed_error_generation = context.errors().current_generation();
        let atlas = Arc::new(WgpuAtlas::from_context(&context));
        let core = WgpuRendererCore::new(
            &context,
            atlas,
            target_format,
            wgpu::CompositeAlphaMode::Opaque,
        );

        Ok(Self {
            context,
            core,
            render_target: None,
            observed_error_generation,
        })
    }

    fn ensure_render_target(&mut self, size: Size<DevicePixels>) -> anyhow::Result<()> {
        anyhow::ensure!(
            size.width.0 > 0 && size.height.0 > 0,
            "invalid headless render target size: {size:?}"
        );
        anyhow::ensure!(
            size.width.0 as u32 <= self.core.max_texture_size
                && size.height.0 as u32 <= self.core.max_texture_size,
            "headless render target size {size:?} exceeds maximum texture dimension {}",
            self.core.max_texture_size
        );
        if self
            .render_target
            .as_ref()
            .is_some_and(|target| target.size() == size)
        {
            return Ok(());
        }

        let texture = self
            .core
            .resources
            .device
            .create_texture(&wgpu::TextureDescriptor {
                label: Some("headless_render_target"),
                size: wgpu::Extent3d {
                    width: size.width.0 as u32,
                    height: size.height.0 as u32,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: self.core.target_format,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
                view_formats: self.core.target_view_formats(),
            });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        self.render_target = Some(HeadlessRenderTarget { texture, view });
        Ok(())
    }

    fn check_gpu_errors(&mut self) -> anyhow::Result<()> {
        anyhow::ensure!(
            !self.context.device_lost(),
            "GPU device was lost during headless rendering"
        );
        if let Some(error) = self
            .context
            .errors()
            .observe_error(&mut self.observed_error_generation)
        {
            anyhow::bail!("GPU error during headless rendering: {error}");
        }
        Ok(())
    }

    fn render(&mut self, scene: &Scene, size: Size<DevicePixels>) -> anyhow::Result<()> {
        self.check_gpu_errors()?;
        self.ensure_render_target(size)?;
        let target = self
            .render_target
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("Headless render target was not created"))?;
        let (view, texture) = (target.view.clone(), target.texture.clone());
        self.core
            .render_frame(scene, &view, Some(&texture), size, false, wgpu::Color::BLACK)?;
        Ok(())
    }

    /// Copies the current render target back to the CPU. Dimensions come from the
    /// target texture itself, so the copy can never disagree with what was rendered.
    fn read_image(&mut self) -> anyhow::Result<image::RgbaImage> {
        let target = self
            .render_target
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("Headless render target was not created"))?;
        let image = self.core.resources.read_rgba(&target.texture)?;
        self.check_gpu_errors()?;
        Ok(image)
    }
}

#[cfg(all(not(target_family = "wasm"), any(test, feature = "bench-support", feature = "test-support", feature = "e2e")))]
impl WgpuResources {
    fn read_rgba(&self, texture: &wgpu::Texture) -> anyhow::Result<image::RgbaImage> {
        self.captures.flush(&self.queue);
        let width = texture.width();
        let height = texture.height();
        let bytes_per_row = width
            .checked_mul(4)
            .ok_or_else(|| anyhow::anyhow!("Headless render target row size overflowed"))?;
        let padded_bytes_per_row = bytes_per_row
            .checked_next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT)
            .ok_or_else(|| anyhow::anyhow!("Headless padded row size overflowed"))?;
        let buffer_size = u64::from(padded_bytes_per_row)
            .checked_mul(u64::from(height))
            .ok_or_else(|| anyhow::anyhow!("Headless readback buffer size overflowed"))?;
        anyhow::ensure!(
            buffer_size <= self.device.limits().max_buffer_size,
            "Headless readback buffer size {buffer_size} exceeds maximum buffer size {}",
            self.device.limits().max_buffer_size
        );
        let readback_buffer = self
            .device
            .create_buffer(&wgpu::BufferDescriptor {
                label: Some("headless_readback_buffer"),
                size: buffer_size,
                usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                mapped_at_creation: false,
            });
        let mut encoder =
            self
                .device
                .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                    label: Some("headless_readback_encoder"),
                });
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &readback_buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(padded_bytes_per_row),
                    rows_per_image: Some(height),
                },
            },
            wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
        );
        let submission = self
            .queue
            .submit(std::iter::once(encoder.finish()));
        let (sender, receiver) = std::sync::mpsc::channel();
        readback_buffer
            .slice(..)
            .map_async(wgpu::MapMode::Read, move |result| {
                if sender.send(result).is_err() {
                    log::error!("Headless readback receiver was dropped before mapping completed");
                }
            });
        self
            .device
            .poll(wgpu::PollType::Wait {
                submission_index: Some(submission),
                timeout: Some(std::time::Duration::from_secs(30)),
            })
            .map_err(|error| anyhow::anyhow!("Failed to wait for headless rendering: {error}"))?;
        receiver
            .recv_timeout(std::time::Duration::from_secs(30))
            .map_err(|error| anyhow::anyhow!("Failed to receive headless mapping result: {error}"))?
            .map_err(|error| anyhow::anyhow!("Failed to map headless readback buffer: {error}"))?;

        let mapped_data = readback_buffer.slice(..).get_mapped_range()?;
        let pixel_capacity = usize::try_from(u64::from(bytes_per_row) * u64::from(height))
            .map_err(|_| anyhow::anyhow!("Headless image size exceeds addressable memory"))?;
        let mut pixels = Vec::with_capacity(pixel_capacity);
        for row in mapped_data
            .chunks_exact(padded_bytes_per_row as usize)
            .take(height as usize)
        {
            pixels.extend_from_slice(&row[..bytes_per_row as usize]);
        }
        drop(mapped_data);
        readback_buffer.unmap();

        if texture.format() == wgpu::TextureFormat::Bgra8Unorm {
            for pixel in pixels.chunks_exact_mut(4) {
                pixel.swap(0, 2);
            }
        }

        image::RgbaImage::from_raw(width, height, pixels)
            .ok_or_else(|| anyhow::anyhow!("Failed to create image from headless pixel data"))
    }
}

#[cfg(all(
    not(target_family = "wasm"),
    any(test, feature = "bench-support", feature = "test-support")
))]
impl gpui::PlatformHeadlessRenderer for WgpuHeadlessRenderer {
    fn render_scene_to_image(
        &mut self,
        scene: &Scene,
        size: Size<DevicePixels>,
    ) -> anyhow::Result<image::RgbaImage> {
        self.render(scene, size)?;
        self.read_image()
    }

    fn render_scene(&mut self, scene: &Scene, size: Size<DevicePixels>) -> anyhow::Result<()> {
        self.render(scene, size)
    }

    fn sprite_atlas(&self) -> Arc<dyn gpui::PlatformAtlas> {
        self.core.atlas.clone()
    }
}

fn texture_bind_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    sampler: &wgpu::Sampler,
    label: &str,
    texture_view: &wgpu::TextureView,
) -> wgpu::BindGroup {
    count(Count::BindGroup, 1);
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some(label),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(texture_view),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::Sampler(sampler),
            },
        ],
    })
}

/// A render pipeline for the given shader stages and bind groups.
#[allow(clippy::too_many_arguments)]
fn create_render_pipeline(
    device: &wgpu::Device,
    name: &str,
    [vs_entry, fs_entry]: [&str; 2],
    bind_group_layouts: &[Option<&wgpu::BindGroupLayout>],
    topology: wgpu::PrimitiveTopology,
    color_targets: &[Option<wgpu::ColorTargetState>],
    sample_count: u32,
    module: &wgpu::ShaderModule,
) -> wgpu::RenderPipeline {
    let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some(&format!("{name}_layout")),
        bind_group_layouts,
        immediate_size: 0,
    });

    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(name),
        layout: Some(&pipeline_layout),
        vertex: wgpu::VertexState {
            module,
            entry_point: Some(vs_entry),
            buffers: &[],
            compilation_options: wgpu::PipelineCompilationOptions::default(),
        },
        fragment: Some(wgpu::FragmentState {
            module,
            entry_point: Some(fs_entry),
            targets: color_targets,
            compilation_options: wgpu::PipelineCompilationOptions::default(),
        }),
        primitive: wgpu::PrimitiveState {
            topology,
            strip_index_format: None,
            front_face: wgpu::FrontFace::Ccw,
            cull_mode: None,
            polygon_mode: wgpu::PolygonMode::Fill,
            unclipped_depth: false,
            conservative: false,
        },
        depth_stencil: None,
        multisample: wgpu::MultisampleState {
            count: sample_count,
            mask: !0,
            alpha_to_coverage_enabled: false,
        },
        multiview_mask: None,
        cache: None,
    })
}

/// The composite sprites of a path group: one per path when they share an
/// order, else their union.
fn path_sprites(paths: &[Path<ScaledPixels>]) -> Vec<PathSprite> {
    let first_path = &paths[0];
    if paths.last().map(|p| &p.order) == Some(&first_path.order) {
        paths
            .iter()
            .map(|p| PathSprite {
                bounds: p.clipped_bounds(),
            })
            .collect()
    } else {
        let mut bounds = first_path.clipped_bounds();
        for path in paths.iter().skip(1) {
            bounds = bounds.union(&path.clipped_bounds());
        }
        vec![PathSprite { bounds }]
    }
}

/// Graffitty: a `sampled_parts` area (scene pixels) on the target, clamped
/// to it, as origin and size; `None` when nothing of it is on the target.
fn copy_region(area: [f32; 4], origin: [u32; 2], target: &wgpu::Texture) -> Option<([u32; 2], [u32; 2])> {
    let clamp = |value: f32, offset: u32, limit: u32| (value + offset as f32).clamp(0., limit as f32) as u32;
    let (width, height) = (target.width(), target.height());
    let [left, top] = [clamp(area[0], origin[0], width), clamp(area[1], origin[1], height)];
    let [right, bottom] = [clamp(area[2], origin[0], width), clamp(area[3], origin[1], height)];
    (left < right && top < bottom).then_some(([left, top], [right - left, bottom - top]))
}

/// Copies `region` of `source` to the same place in `copy`.
fn copy_texture_region(
    encoder: &mut wgpu::CommandEncoder,
    source: &wgpu::Texture,
    copy: &wgpu::Texture,
    ([x, y], [width, height]): ([u32; 2], [u32; 2]),
) {
    fn at(texture: &wgpu::Texture, x: u32, y: u32) -> wgpu::TexelCopyTextureInfo<'_> {
        let mut place = texture.as_image_copy();
        place.origin = wgpu::Origin3d { x, y, z: 0 };
        place
    }
    encoder.copy_texture_to_texture(at(source, x, y), at(copy, x, y), wgpu::Extent3d { width, height, depth_or_array_layers: 1 });
}

/// The main pass again after work outside it, keeping what it drew.
fn continue_pass<'a>(encoder: &'a mut wgpu::CommandEncoder, view: &wgpu::TextureView) -> wgpu::RenderPass<'a> {
    count_pass(PassCount::Pass, 1);
    encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("main_pass_continued"),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view,
            resolve_target: None,
            ops: wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store },
            depth_slice: None,
        })],
        depth_stencil_attachment: None,
        ..Default::default()
    })
}

/// Graffitty: what a lazy surface reconfigure adds: COPY_SRC for backdrop
/// quads and an sRGB view format for LinearLight content.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct SurfaceOptIns {
    copies: bool,
    srgb: Option<wgpu::TextureFormat>,
}

impl SurfaceOptIns {
    fn applied_to(self, config: &wgpu::SurfaceConfiguration, srgb_needs_copies: bool) -> wgpu::SurfaceConfiguration {
        let mut config = config.clone();
        if self.copies || (srgb_needs_copies && self.srgb.is_some()) {
            config.usage |= wgpu::TextureUsages::COPY_SRC;
        }
        if let Some(format) = self.srgb {
            config.view_formats = vec![format];
        }
        config
    }
}

/// Whether an sRGB view of the surface also needs COPY_SRC. Metal forbids
/// texture views of framebufferOnly drawables, and wgpu-hal's Metal surface
/// sets framebufferOnly whenever the usage is RENDER_ATTACHMENT alone (it
/// ignores `view_formats`). Any other usage turns it off; COPY_SRC is the
/// one backdrop quads already use.
fn srgb_view_needs_copies(backend: wgpu::Backend) -> bool {
    backend == wgpu::Backend::Metal
}

/// Reconfigures `config` with as much of `wanted` as `configure` accepts:
/// all of it at once, else copies alone, else the sRGB view alone (each
/// distinct configuration tried once; with `srgb_needs_copies` the sRGB view
/// always carries COPY_SRC, so it is never configured without it). Returns
/// what was granted, with `config` matching the surface; a request the
/// surface already has costs no reconfigure. Err: even the previous
/// configuration was refused, so the caller unconfigures the surface.
fn opt_in_surface(
    config: &mut wgpu::SurfaceConfiguration,
    wanted: SurfaceOptIns,
    srgb_needs_copies: bool,
    mut configure: impl FnMut(&wgpu::SurfaceConfiguration) -> anyhow::Result<()>,
) -> anyhow::Result<SurfaceOptIns> {
    let both = wanted.copies && wanted.srgb.is_some();
    let attempts = [
        Some(wanted),
        both.then_some(SurfaceOptIns { srgb: None, ..wanted }),
        both.then_some(SurfaceOptIns { copies: false, ..wanted }),
    ];
    let mut refused: SmallVec<[wgpu::SurfaceConfiguration; 3]> = SmallVec::new();
    for attempt in attempts.into_iter().flatten() {
        let next = attempt.applied_to(config, srgb_needs_copies);
        if next == *config {
            return Ok(attempt);
        }
        if refused.contains(&next) {
            continue;
        }
        match configure(&next) {
            Ok(()) => {
                *config = next;
                return Ok(attempt);
            }
            Err(err) => log::warn!("surface reconfigure for {attempt:?} refused: {err:#}"),
        }
        refused.push(next);
    }
    // A refused configure can leave the surface unusable: restore the last one.
    configure(config)?;
    Ok(SurfaceOptIns::default())
}

/// Graffitty: applies `opt_in_surface` and records the requested flags only
/// when the surface stays configured (`Ok`). A failed revert leaves
/// `surface_copies` and `surface_linear` untouched so they retry after recovery.
fn apply_surface_opt_ins(
    surface_copies: &mut Option<bool>,
    surface_linear: &mut Option<bool>,
    ask_copies: bool,
    ask_linear: bool,
    config: &mut wgpu::SurfaceConfiguration,
    wanted: SurfaceOptIns,
    srgb_needs_copies: bool,
    configure: impl FnMut(&wgpu::SurfaceConfiguration) -> anyhow::Result<()>,
) -> anyhow::Result<()> {
    let granted = opt_in_surface(config, wanted, srgb_needs_copies, configure)?;
    if ask_copies {
        *surface_copies = Some(granted.copies);
    }
    if ask_linear {
        *surface_linear = Some(granted.srgb.is_some());
    }
    Ok(())
}

/// Graffitty: the sRGB view format LinearLight quads blend through on a
/// `format` target, when the adapter can view that texture as sRGB and blend
/// into the view. GLES and WebGL cannot: wgpu-hal's GL adapter never reports
/// `DownlevelFlags::VIEW_FORMATS`, so no sRGB view or view format is requested;
/// an already sRGB target blends in linear light for every quad.
fn linear_light_format(adapter: &wgpu::Adapter, format: wgpu::TextureFormat) -> Option<wgpu::TextureFormat> {
    let srgb = format.add_srgb_suffix();
    if srgb == format {
        return None;
    }
    if !adapter.get_downlevel_capabilities().flags.contains(wgpu::DownlevelFlags::VIEW_FORMATS) {
        return None;
    }
    let features = adapter.get_texture_format_features(srgb);
    (features.allowed_usages.contains(wgpu::TextureUsages::RENDER_ATTACHMENT)
        && features.flags.contains(wgpu::TextureFormatFeatureFlags::BLENDABLE))
    .then_some(srgb)
}

/// Graffitty: the sRGB format LinearLight paths rasterize in: the
/// intermediate's sRGB view (`linear_light_format`), or without view
/// formats a native sRGB intermediate (`fs_path_linear_sampled`). `None`
/// when it cannot render, blend, filter or multisample like the target.
fn linear_path_format(
    adapter: &wgpu::Adapter,
    format: wgpu::TextureFormat,
    sample_count: u32,
) -> Option<wgpu::TextureFormat> {
    use wgpu::TextureFormatFeatureFlags as Flags;
    let srgb = format.add_srgb_suffix();
    let features = adapter.get_texture_format_features(srgb);
    let usages = wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING;
    let mut flags = Flags::BLENDABLE | Flags::FILTERABLE;
    if sample_count > 1 {
        flags |= Flags::MULTISAMPLE_RESOLVE;
    }
    (srgb != format
        && features.allowed_usages.contains(usages)
        && features.flags.contains(flags)
        && features.flags.sample_count_supported(sample_count))
    .then_some(srgb)
}

fn instance_range(range: Range<usize>) -> Range<u32> {
    range.start as u32..range.end as u32
}

fn surface_layer<'a>(
    surface: &'a gpui::PaintSurface,
    device: &wgpu::Device,
) -> Option<(&'a WgpuLayer, bool)> {
    #[allow(irrefutable_let_patterns)]
    let gpui::PaintSurfaceSource::Layer(texture) = &surface.source else {
        return None;
    };
    let layer = texture.get::<WgpuLayer>()?;
    (layer.device.as_ref() == device && !layer.device_lost())
        .then_some((layer, texture.is_linear_light()))
}

/// Yield the next run of consecutive surfaces in `*cursor..end` sharing both the
/// identical `Rc` texture binding and `linear_light` mode, skipping missing or
/// lost-device layers without merging across skipped slots.
fn next_surface_run<'a>(
    surfaces: &'a [gpui::PaintSurface],
    cursor: &mut usize,
    end: usize,
    first_instance: u32,
    device: &wgpu::Device,
) -> Option<(&'a WgpuLayer, bool, Range<u32>)> {
    while *cursor < end {
        let Some((layer, linear)) = surface_layer(&surfaces[*cursor], device) else {
            *cursor += 1;
            continue;
        };
        let run_start = *cursor;
        *cursor += 1;
        while *cursor < end
            && surface_layer(&surfaces[*cursor], device).is_some_and(|(next, next_linear)| {
                next_linear == linear && Rc::ptr_eq(&layer.binding, &next.binding)
            })
        {
            *cursor += 1;
        }
        let start = first_instance + run_start as u32;
        let run_end = first_instance + *cursor as u32;
        return Some((layer, linear, start..run_end));
    }
    None
}

/// Merge consecutive surfaces in `range` that share the identical `Rc` texture
/// binding and `linear_light` mode into one instanced draw, preserving
/// `first_instance` and skipping missing or lost-device layers.
#[cfg(test)]
fn for_each_surface_run<'a>(
    surfaces: &'a [gpui::PaintSurface],
    range: Range<usize>,
    first_instance: u32,
    device: &wgpu::Device,
    mut draw: impl FnMut(&'a WgpuLayer, bool, Range<u32>),
) {
    let mut cursor = range.start;
    while let Some((layer, linear, instances)) =
        next_surface_run(surfaces, &mut cursor, range.end, first_instance, device)
    {
        draw(layer, linear, instances);
    }
}

#[cfg(not(target_family = "wasm"))]
fn create_surface(
    instance: &wgpu::Instance,
    raw_window_handle: raw_window_handle::RawWindowHandle,
) -> anyhow::Result<wgpu::Surface<'static>> {
    unsafe {
        instance
            .create_surface_unsafe(wgpu::SurfaceTargetUnsafe::RawHandle {
                // Fall back to the display handle already provided via InstanceDescriptor::display.
                raw_display_handle: None,
                raw_window_handle,
            })
            .map_err(|e| anyhow::anyhow!("{e}"))
    }
}

/// Graffitty: returns the shared context's instance when its device is still
/// healthy, clearing a lost shared context first so a new window creates a
/// fresh instance and device before attaching a surface.
#[cfg(not(target_family = "wasm"))]
fn reusable_context_instance(gpu_context: &GpuContext) -> Option<wgpu::Instance> {
    let mut ctx_ref = gpu_context.borrow_mut();
    if ctx_ref.as_ref().is_some_and(WgpuContext::device_lost) {
        log::warn!("Shared GPU device was lost; discarding context before creating renderer.");
        let discarded = ctx_ref.take();
        drop(ctx_ref);
        drop(discarded);
        return None;
    }
    ctx_ref.as_ref().map(|ctx| ctx.instance.clone())
}

/// Graffitty: whether a renderer recovery needs a new GPU context. `lost`
/// is the shared context's state (`None`: none left), `serves_new_surface`
/// whether that working context's adapter can present to the surface the
/// recovery made on it. A working context that serves it is kept, so a
/// transient surface failure never rebuilds the device.
#[cfg(not(target_family = "wasm"))]
fn recreates_context(lost: Option<bool>, serves_new_surface: bool) -> bool {
    lost != Some(false) || !serves_new_surface
}

/// Graffitty: a lost device retries recovery in a draw once `retry_after`
/// passes (at once if no attempt failed yet); a working device never does.
#[cfg(any(test, not(target_family = "wasm")))]
fn recovery_due_at(
    lost: bool,
    retry_after: Option<std::time::Instant>,
    now: impl FnOnce() -> std::time::Instant,
) -> bool {
    lost && retry_after.is_none_or(|at| now() >= at)
}

/// Graffitty: text gamma and contrast supplied by the platform.
#[derive(Clone, Copy, Debug, PartialEq)]
struct TextContrast {
    gamma_ratios: [f32; 4],
    grayscale_enhanced_contrast: f32,
    subpixel_enhanced_contrast: f32,
}

impl TextContrast {
    /// Contrast clamps at zero like the `ZED_FONTS_*` values; `None` when any
    /// value is not finite.
    fn new(gamma_ratios: [f32; 4], grayscale: f32, subpixel: f32) -> Option<Self> {
        (gamma_ratios.iter().all(|v| v.is_finite())
            && grayscale.is_finite()
            && subpixel.is_finite())
        .then(|| Self {
            gamma_ratios,
            grayscale_enhanced_contrast: grayscale.max(0.0),
            subpixel_enhanced_contrast: subpixel.max(0.0),
        })
    }

    fn apply(self, params: &mut RenderingParameters) {
        params.gamma_ratios = self.gamma_ratios;
        params.grayscale_enhanced_contrast = self.grayscale_enhanced_contrast;
        params.subpixel_enhanced_contrast = self.subpixel_enhanced_contrast;
    }
}

struct RenderingParameters {
    float_layer_blending: bool,
    filterable_rgba16float_target: bool,
    path_sample_count: u32,
    gamma_ratios: [f32; 4],
    grayscale_enhanced_contrast: f32,
    subpixel_enhanced_contrast: f32,
}

// GPUI does not request adapter-specific texture features. A path must also
// resolve into the single-sample texture that the composite pass samples.
fn path_samples(format: wgpu::TextureFormat, advertised: wgpu::TextureFormatFeatureFlags) -> u32 {
    use wgpu::TextureFormatFeatureFlags as Flags;
    let guaranteed = format.guaranteed_format_features(wgpu::Features::empty()).flags;
    if (advertised & guaranteed).contains(Flags::MULTISAMPLE_X4 | Flags::MULTISAMPLE_RESOLVE) {
        4
    } else {
        1
    }
}

impl RenderingParameters {
    fn new(adapter: &wgpu::Adapter, surface_format: wgpu::TextureFormat) -> Self {
        use std::env;

        let format_features = adapter.get_texture_format_features(surface_format);
        let path_sample_count = path_samples(surface_format, format_features.flags);

        // CoreText supplies the same coverage as the native Metal renderer.
        // Applying the default contrast curve again thickens fine strokes.
        let core_text = cfg!(target_os = "macos");
        let gamma = env::var("ZED_FONTS_GAMMA")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(if core_text { 1.0_f32 } else { 1.8 })
            .clamp(1.0, 2.2);
        let gamma_ratios = get_gamma_correction_ratios(gamma);

        let grayscale_enhanced_contrast = env::var("ZED_FONTS_GRAYSCALE_ENHANCED_CONTRAST")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(if core_text { 0.0_f32 } else { 1.0 })
            .max(0.0);

        let subpixel_enhanced_contrast = env::var("ZED_FONTS_SUBPIXEL_ENHANCED_CONTRAST")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(0.5_f32)
            .max(0.0);

        let half = adapter.get_texture_format_features(wgpu::TextureFormat::Rgba16Float);
        let filterable_rgba16float_target = half.allowed_usages.contains(
            wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::RENDER_ATTACHMENT,
        ) && half.flags.contains(wgpu::TextureFormatFeatureFlags::FILTERABLE);
        Self {
            float_layer_blending: filterable_rgba16float_target
                && half.flags.contains(wgpu::TextureFormatFeatureFlags::BLENDABLE)
                && adapter.get_texture_format_features(wgpu::TextureFormat::R32Float)
                    .allowed_usages.contains(wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::RENDER_ATTACHMENT),
            filterable_rgba16float_target,
            path_sample_count,
            gamma_ratios,
            grayscale_enhanced_contrast,
            subpixel_enhanced_contrast,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{
        BorderStyle, ColorSpace, ContentMask, Corners, Edges, Hsla, MonochromeSprite,
        PolychromeSprite, Quad, Shadow, Size, SubpixelSprite, Underline, linear_color_stop,
        linear_gradient,
    };
    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    use gpui::{DevicePixels, PlatformHeadlessRenderer, Scene};

    #[test]
    fn path_samples_require_guaranteed_resolve_and_driver_support() {
        use wgpu::TextureFormatFeatureFlags as Flags;
        let format = wgpu::TextureFormat::Bgra8Unorm;
        let resolve = Flags::MULTISAMPLE_RESOLVE;
        assert_eq!(path_samples(format, Flags::MULTISAMPLE_X2 | resolve), 1);
        assert_eq!(path_samples(format, Flags::MULTISAMPLE_X4), 1);
        let full = Flags::MULTISAMPLE_X4 | resolve;
        assert_eq!(path_samples(format, full), 4);
        assert_eq!(path_samples(wgpu::TextureFormat::Rgba32Float, full), 1);
    }

    #[test]
    fn a_failed_surface_replacement_recreates_only_a_context_that_cannot_serve_the_surface() {
        // Android/iOS `replace_surface` failed (size, handle, configure) but
        // the device works and presents to the new surface: keep it.
        assert!(!recreates_context(Some(false), true));
        // The adapter reports no formats for the new surface: same-context
        // recovery would fail the same way on every retry.
        assert!(recreates_context(Some(false), false));
        // A lost device, or a context another recovery dropped and did not replace.
        assert!(recreates_context(Some(true), false));
        assert!(recreates_context(Some(true), true));
        assert!(recreates_context(None, false));
    }

    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    #[test]
    fn reusable_context_instance_discards_lost_shared_context() -> anyhow::Result<()> {
        let (base, _) = WgpuContext::new_headless()?;

        let healthy = Rc::new(RefCell::new(Some(base.clone_with_isolated_errors(false))));
        assert!(reusable_context_instance(&healthy).is_some());
        assert!(healthy.borrow().is_some());

        let lost = Rc::new(RefCell::new(Some(base.clone_with_isolated_errors(true))));
        assert!(reusable_context_instance(&lost).is_none());
        assert!(lost.borrow().is_none());

        let empty: GpuContext = Rc::new(RefCell::new(None));
        assert!(reusable_context_instance(&empty).is_none());
        assert!(empty.borrow().is_none());
        Ok(())
    }

    #[test]
    fn recovery_is_due_only_for_a_lost_device_after_its_backoff() {
        let now = std::time::Instant::now();
        let later = now + std::time::Duration::from_secs(1);
        assert!(!recovery_due_at(false, None, || panic!("healthy idle tick")));
        assert!(!recovery_due_at(false, Some(now), || panic!("already recovered")));
        assert!(recovery_due_at(true, None, || panic!("first attempt")));
        assert!(!recovery_due_at(true, Some(later), || now));
        assert!(recovery_due_at(true, Some(later), || later));
    }

    fn default_text_parameters() -> RenderingParameters {
        RenderingParameters {
            float_layer_blending: false,
            filterable_rgba16float_target: false,
            path_sample_count: 1,
            gamma_ratios: get_gamma_correction_ratios(1.8),
            grayscale_enhanced_contrast: 1.0,
            subpixel_enhanced_contrast: 0.5,
        }
    }

    #[test]
    fn platform_text_contrast_replaces_the_defaults_in_the_shader_uniform() {
        // A ClearType-tuned DirectWrite: gamma 2.2, softer grayscale, stronger subpixel.
        let direct_write = TextContrast::new(get_gamma_correction_ratios(2.2), 0.25, 1.5).unwrap();
        let mut params = default_text_parameters();
        direct_write.apply(&mut params);
        let gamma = GammaParams::new(&params, true);
        assert_eq!(gamma.gamma_ratios, get_gamma_correction_ratios(2.2));
        assert_eq!(gamma.grayscale_enhanced_contrast, 0.25);
        assert_eq!(gamma.subpixel_enhanced_contrast, 1.5);
        assert_eq!(gamma.is_bgr, 1);
        let defaults = GammaParams::new(&default_text_parameters(), true);
        assert_ne!(bytemuck::bytes_of(&gamma), bytemuck::bytes_of(&defaults));

        // Device recovery rebuilds the defaults; reapplying restores the platform's values.
        let mut rebuilt = default_text_parameters();
        direct_write.apply(&mut rebuilt);
        assert_eq!(
            bytemuck::bytes_of(&GammaParams::new(&rebuilt, true)),
            bytemuck::bytes_of(&gamma)
        );
    }

    #[test]
    fn unusable_platform_text_contrast_is_rejected_and_negative_contrast_clamps() {
        let ratios = get_gamma_correction_ratios(1.8);
        assert!(TextContrast::new([f32::NAN, 0.0, 0.0, 0.0], 1.0, 0.5).is_none());
        assert!(TextContrast::new(ratios, f32::INFINITY, 0.5).is_none());
        assert!(TextContrast::new(ratios, 1.0, f32::NAN).is_none());
        let clamped = TextContrast::new(ratios, -1.0, -0.5).unwrap();
        assert_eq!(clamped.grayscale_enhanced_contrast, 0.0);
        assert_eq!(clamped.subpixel_enhanced_contrast, 0.0);
    }

    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    fn device_size(width: i32, height: i32) -> Size<DevicePixels> {
        Size {
            width: DevicePixels(width),
            height: DevicePixels(height),
        }
    }

    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    fn solid_quad(x: f32, y: f32, width: f32, height: f32, color: Hsla) -> Quad {
        let bounds = Bounds {
            origin: Point {
                x: x.into(),
                y: y.into(),
            },
            size: Size {
                width: width.into(),
                height: height.into(),
            },
        };
        Quad {
            order: 0,
            border_style: BorderStyle::Solid,
            bounds,
            content_mask: ContentMask { bounds },
            background: color.into(),
            border_color: color,
            corner_radii: Corners::default(),
            border_widths: Edges::default(),
        }
    }

    /// Channels are compared with a small tolerance so the assertions hold across
    /// drivers without pinning exact rasterizer output.
    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    fn assert_pixel(image: &image::RgbaImage, x: u32, y: u32, expected: [u8; 4]) {
        let actual = image.get_pixel(x, y).0;
        assert!(
            actual
                .iter()
                .zip(expected)
                .all(|(actual, expected)| actual.abs_diff(expected) <= 3),
            "pixel ({x}, {y}) was {actual:?}, expected {expected:?}"
        );
    }

    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    const RED: [u8; 4] = [255, 0, 0, 255];
    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    const BLUE: [u8; 4] = [0, 0, 255, 255];
    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    const BLACK: [u8; 4] = [0, 0, 0, 255];

    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    #[test]
    fn instance_data_changes_across_reused_ranges_and_growth() -> anyhow::Result<()> {
        for (mut renderer, direct) in upload_modes()? {
            instance_data_changes(&mut renderer, direct)?;
        }
        Ok(())
    }

    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    fn instance_data_changes(renderer: &mut WgpuHeadlessRenderer, direct: bool) -> anyhow::Result<()> {
        let size = device_size(64, 32);
        for color in [gpui::red(), gpui::blue()] {
            let mut scene = Scene::default();
            scene.insert_primitive(solid_quad(0., 0., 32., 32., color));
            scene.finish();
            let frame = renderer.render_scene_to_image(&scene, size)?;
            assert_pixel(&frame, 8, 8, if color == gpui::red() { RED } else { BLUE });
            assert_pixel(&frame, 48, 8, BLACK);
        }
        let empty = renderer.render_scene_to_image(&Scene::default(), size)?;
        assert_pixel(&empty, 8, 8, BLACK);
        // Quads alone fit. Adding underlines must replace the shared buffer.
        let cap = (8 * std::mem::size_of::<Quad>()) as u64;
        renderer.core.instance_data_capacity = cap;
        for flip in [false, true] {
            let mut scene = Scene::default();
            for i in 0..8 {
                let x = (i * 8) as f32;
                let (a, b) = if flip {
                    (gpui::blue(), gpui::red())
                } else {
                    (gpui::red(), gpui::blue())
                };
                scene.insert_primitive(solid_quad(x, 0., 8., 12., a));
                let bounds = solid_quad(x, 18., 8., 4., b).bounds;
                scene.insert_primitive(Underline {
                    order: 0,
                    pad: 0,
                    bounds,
                    content_mask: ContentMask { bounds },
                    color: b,
                    thickness: 4.0.into(),
                    wavy: false.into(),
                });
            }
            scene.finish();
            let frame = renderer.render_scene_to_image(&scene, size)?;
            // Direct slots never resize the staging buffer.
            assert_eq!(renderer.core.instance_data_capacity > cap, !direct);
            for i in 0..8 {
                assert_pixel(&frame, i * 8 + 4, 5, if flip { BLUE } else { RED });
                assert_pixel(&frame, i * 8 + 4, 20, if flip { RED } else { BLUE });
            }
        }
        Ok(())
    }

    /// Graffitty: an unsnapped pane's top border, white over a black fill, at
    /// `[top, width]` in device pixels, inside a content mask ending at x = 32.
    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    fn unsnapped_pane(x: f32, top: f32, width: f32, background: gpui::Background) -> Quad {
        let mut quad = solid_quad(x, top, 8., 16., gpui::black());
        quad.background = background;
        quad.border_color = gpui::white();
        quad.border_style = BorderStyle::Unsnapped;
        quad.border_widths = Edges {
            top: width.into(),
            ..Default::default()
        };
        quad.content_mask.bounds = Bounds {
            origin: Point { x: 4.0.into(), y: 0.0.into() },
            size: Size { width: 28.0.into(), height: 32.0.into() },
        };
        quad
    }

    /// `[top, width]` and the expected coverage of rows 9..=12. Each row is the
    /// outer ramp times the inner ramp, so a band across a pixel boundary keeps
    /// its exact area and a band inside one pixel is never lost.
    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    const UNSNAPPED_ROWS: [([f32; 2], [f32; 4]); 5] = [
        ([10.6, 0.7], [0., 0.4, 0.3, 0.]),
        ([10.25, 0.35], [0., 0.45, 0., 0.]),
        // Between two pixel centres: without the outer ramp it would vanish.
        ([10.55, 0.35], [0., 0.405, 0., 0.]),
        ([10.0, 1.0], [0., 1., 0., 0.]),
        ([10.5, 1.4], [0., 0.5, 0.9, 0.]),
    ];

    /// Graffitty: unsnapped quads cover fractional borders by area, including
    /// the pixel past their bounds, and a content mask still cuts them on the
    /// device grid. On the grid they draw exactly like snapped quads.
    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    #[test]
    fn unsnapped_quads_cover_fractional_borders_and_clip_at_the_mask() -> anyhow::Result<()> {
        let mut renderer = WgpuHeadlessRenderer::new()?;
        let coverage = |frame: &image::RgbaImage, x: u32, y: u32| f32::from(frame.get_pixel(x, y).0[0]) / 255.;
        for ([top, width], expected) in UNSNAPPED_ROWS {
            let mut scene = Scene::default();
            // x = 3.5: the left edge's outer pixel (x = 3) lies outside the mask.
            let mut pane = unsnapped_pane(3.5, top, width, gpui::black().into());
            pane.bounds.size.width = 40.0.into();
            scene.insert_primitive(pane);
            scene.finish();
            let frame = renderer.render_scene_to_image(&scene, device_size(64, 32))?;
            let rows: Vec<f32> = (9..=12).map(|y| coverage(&frame, 16, y)).collect();
            for (got, want) in rows.iter().zip(expected) {
                assert!((got - want).abs() <= 2. / 255., "top {top} width {width}: rows {rows:?}");
            }
            // Never less ink than the stroke's area, never a whole pixel for a thin one.
            let ink: f32 = rows.iter().sum();
            assert!(ink >= width - 3. / 255., "ink {ink} for width {width}");
            assert!(ink <= ((1. + width) / 2.).powi(2).max(width) + 3. / 255.);
            // The mask spans x = 4..32 on the device grid.
            let edge_row = if expected[1] > 0. { 10 } else { 11 };
            assert_pixel(&frame, 3, edge_row, BLACK);
            assert_pixel(&frame, 31, edge_row, frame.get_pixel(16, edge_row).0);
            assert_pixel(&frame, 32, edge_row, BLACK);
            assert_pixel(&frame, 40, edge_row, BLACK);
        }

        // On the device grid, Unsnapped draws byte for byte like Solid.
        let aligned = |style| {
            let mut quad = unsnapped_pane(4., 10., 1., gpui::black().into());
            quad.border_style = style;
            quad.corner_radii = Corners::all(3.0.into());
            quad.border_widths = Edges::all(1.0.into());
            let mut scene = Scene::default();
            scene.insert_primitive(quad);
            scene.finish();
            scene
        };
        let solid = renderer.render_scene_to_image(&aligned(BorderStyle::Solid), device_size(64, 32))?;
        let unsnapped = renderer.render_scene_to_image(&aligned(BorderStyle::Unsnapped), device_size(64, 32))?;
        assert_eq!(solid.as_raw(), unsnapped.as_raw());

        // Borderless unsnapped fills (e.g. zoom-aligned box lines) keep exact area
        // and centroid at fractional offsets without snapping inner pixels to 1.0.
        for (top, height) in [(10.25_f32, 2.5_f32), (10.5, 3.0), (10.0, 2.0), (10.6, 0.7)] {
            let mut scene = Scene::default();
            scene.insert_primitive(solid_quad(0., 0., 64., 32., gpui::black()));
            let mut fill_quad = solid_quad(4., top, 24., height, gpui::white());
            fill_quad.border_style = BorderStyle::Unsnapped;
            scene.insert_primitive(fill_quad);
            scene.finish();
            let frame = renderer.render_scene_to_image(&scene, device_size(64, 32))?;
            let (mut area, mut moment) = (0.0_f32, 0.0_f32);
            for y in 8..16 {
                let c = coverage(&frame, 16, y);
                area += c;
                moment += (y as f32 + 0.5) * c;
            }
            assert!((area - height).abs() <= 4. / 255., "top {top} height {height}: area {area}");
            let centroid = moment / area;
            let expected = top + height * 0.5;
            assert!(
                (centroid - expected).abs() <= 0.02,
                "top {top} height {height}: centroid {centroid} vs {expected}"
            );
        }
        Ok(())
    }

    /// Graffitty: the Flat2D pane draws through `fs_linear_quad`, which shares
    /// the outer pixel and covers each row the same way, in linear light.
    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    #[test]
    fn unsnapped_linear_light_quads_cover_fractional_borders() -> anyhow::Result<()> {
        let mut renderer = WgpuHeadlessRenderer::new()?;
        if renderer.core.linear_format.is_none() {
            return Ok(());
        }
        let decode = |c: u8| {
            let c = f32::from(c) / 255.;
            if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
        };
        for ([top, width], expected) in UNSNAPPED_ROWS {
            let mut scene = Scene::default();
            scene.insert_primitive(solid_quad(0., 0., 64., 32., gpui::black()));
            let fill = gpui::linear_light_fill(gpui::Rgba { r: 0., g: 0., b: 0., a: 1. });
            scene.insert_primitive(unsnapped_pane(8., top, width, fill));
            scene.finish();
            let frame = render_transparent(&mut renderer, &scene, device_size(64, 32))?;
            let rows: Vec<f32> = (9..=12).map(|y| decode(frame.get_pixel(12, y).0[0])).collect();
            for (got, want) in rows.iter().zip(expected) {
                assert!((got - want).abs() <= 0.02, "top {top} width {width}: rows {rows:?}");
            }
        }
        Ok(())
    }

    /// Graffitty: a transparent-background unsnapped outline (Main View's
    /// `4 * scale` `#8ecaff` border) keeps fractional area coverage on both
    /// outer and inner edges in LinearLight, and avoids inner-edge darkening
    /// in premultiplied sRGB transition captures when transparent background
    /// carries the border RGB.
    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    #[test]
    fn unsnapped_transparent_outline_matches_fractional_area_and_linear_blend() -> anyhow::Result<()> {
        let mut renderer = WgpuHeadlessRenderer::new()?;
        let tint = gpui::rgb(0x8ecaff);
        let transparent_tint = gpui::Rgba { a: 0., ..tint };
        let decode = |c: u8| {
            let c = f32::from(c) / 255.;
            if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
        };
        let encode = |c: f32| {
            let s = if c <= 0.0031308 { c * 12.92 } else { 1.055 * c.powf(1. / 2.4) - 0.055 };
            (s.clamp(0., 1.) * 255.).round() as u8
        };
        let outline_quad = |top: f32, width: f32, background: gpui::Background| {
            let mut quad = solid_quad(8., top, 48., 16., gpui::black());
            quad.background = background;
            quad.border_color = tint.into();
            quad.border_style = BorderStyle::Unsnapped;
            quad.border_widths = Edges::all(width.into());
            quad.content_mask.bounds = Bounds {
                origin: Point { x: 0.0.into(), y: 0.0.into() },
                size: Size { width: 64.0.into(), height: 32.0.into() },
            };
            quad
        };

        // 1. Live LinearLight outline over world backdrop (16-pane width 3.04 dp,
        //    100-pane width 1.44 dp at fractional top 10.54).
        if renderer.core.linear_format.is_some() {
            let backdrop = gpui::Rgba { r: 36. / 255., g: 40. / 255., b: 48. / 255., a: 1. };
            for (width, expected_cov) in [
                (3.04_f32, [0.0_f32, 0.46, 1.0, 1.0, 0.58, 0.0]),
                (1.44_f32, [0.0_f32, 0.46, 0.98, 0.0, 0.0, 0.0]),
            ] {
                let mut scene = Scene::default();
                scene.insert_primitive(solid_quad(0., 0., 64., 32., backdrop.into()));
                scene.insert_primitive(outline_quad(10.54, width, gpui::linear_light_fill(transparent_tint)));
                scene.finish();
                let frame = render_transparent(&mut renderer, &scene, device_size(64, 32))?;
                for (offset, cov) in expected_cov.into_iter().enumerate() {
                    let y = 9 + offset as u32;
                    let expected = [
                        encode(decode(36) * (1. - cov) + decode(142) * cov),
                        encode(decode(40) * (1. - cov) + decode(202) * cov),
                        encode(decode(48) * (1. - cov) + decode(255) * cov),
                        255,
                    ];
                    assert_pixel(&frame, 32, y, expected);
                }
            }
        }

        // 2. Normal sRGB outline (`!linear` transition / GLES fallback):
        //    matching border RGB at alpha 0 gives exact linear coverage on both
        //    outer (row 10) and inner (row 13) edges without the cov^2 darkening
        //    that `transparent_black()` produces in `fs_quad`.
        let mut scene = Scene::default();
        scene.insert_primitive(outline_quad(10.54, 3.04, transparent_tint.into()));
        scene.finish();
        let frame = render_transparent(&mut renderer, &scene, device_size(64, 32))?;
        for (y, cov) in [(9u32, 0.0_f32), (10, 0.46), (11, 1.0), (12, 1.0), (13, 0.58), (14, 0.0)] {
            let expected = [
                (142. * cov).round() as u8,
                (202. * cov).round() as u8,
                (255. * cov).round() as u8,
                (255. * cov).round() as u8,
            ];
            assert_pixel(&frame, 32, y, expected);
        }
        Ok(())
    }

    /// Graffitty: OpaqueAlpha writes alpha to every fragment it shades, so
    /// an unsnapped quad on that pipeline must not grow its raster: the pixel
    /// whose centre lies outside the bounds keeps its alpha.
    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    #[test]
    fn unsnapped_margin_skips_pipelines_that_ignore_coverage() -> anyhow::Result<()> {
        let mut renderer = WgpuHeadlessRenderer::new()?;
        let mut scene = Scene::default();
        let mut quad = unsnapped_pane(8.2, 10.2, 0.5, gpui::black().into());
        quad.background.composite = QuadComposite::OpaqueAlpha;
        scene.insert_primitive(quad);
        scene.finish();
        let frame = render_transparent(&mut renderer, &scene, device_size(64, 32))?;
        let alpha = |x: u32, y: u32| frame.get_pixel(x, y).0[3];
        // Centres inside the bounds (8.2..16.2 x 10.2..26.2) are opaque.
        assert_eq!(alpha(12, 18), 255);
        assert_eq!(alpha(8, 18), 255);
        assert_eq!(alpha(12, 10), 255);
        // The 1 px margin's pixels (centres 7.5 and 9.5) stay transparent.
        assert_eq!(alpha(7, 18), 0);
        assert_eq!(alpha(12, 9), 0);
        assert_eq!(alpha(16, 18), 0);
        Ok(())
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn headless_renderer_draws_quads_with_distinct_colors() -> anyhow::Result<()> {
        let mut renderer = WgpuHeadlessRenderer::new()?;
        let mut scene = Scene::default();
        scene.insert_primitive(solid_quad(0.0, 0.0, 32.0, 32.0, gpui::red()));
        scene.insert_primitive(solid_quad(32.0, 0.0, 32.0, 32.0, gpui::blue()));
        scene.finish();

        let image = renderer.render_scene_to_image(&scene, device_size(64, 32))?;
        assert_eq!(image.dimensions(), (64, 32));
        assert_pixel(&image, 8, 16, RED);
        assert_pixel(&image, 24, 16, RED);
        assert_pixel(&image, 40, 16, BLUE);
        assert_pixel(&image, 56, 16, BLUE);
        Ok(())
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn headless_renderer_captures_each_requested_size() -> anyhow::Result<()> {
        let mut renderer = WgpuHeadlessRenderer::new()?;
        let mut scene = Scene::default();
        scene.insert_primitive(solid_quad(2.0, 2.0, 4.0, 3.0, gpui::red()));
        scene.finish();

        // 13 px rows are 52 bytes, forcing readback to strip copy-row padding.
        let image = renderer.render_scene_to_image(&scene, device_size(13, 7))?;
        assert_eq!(image.dimensions(), (13, 7));
        assert_pixel(&image, 0, 0, BLACK);
        assert_pixel(&image, 3, 3, RED);
        assert_pixel(&image, 12, 6, BLACK);

        let image = renderer.render_scene_to_image(&scene, device_size(17, 9))?;
        assert_eq!(image.dimensions(), (17, 9));
        assert_pixel(&image, 3, 3, RED);
        assert_pixel(&image, 16, 8, BLACK);

        let image = renderer.render_scene_to_image(&Scene::default(), device_size(13, 7))?;
        assert_eq!(image.dimensions(), (13, 7));
        assert!(image.pixels().all(|pixel| pixel.0 == BLACK));
        Ok(())
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn headless_renderer_reuses_target_for_same_size() -> anyhow::Result<()> {
        let mut renderer = WgpuHeadlessRenderer::new()?;
        let target_texture = |renderer: &WgpuHeadlessRenderer| {
            renderer
                .render_target
                .as_ref()
                .map(|target| target.texture.clone())
        };

        renderer.render_scene(&Scene::default(), device_size(16, 16))?;
        let first = target_texture(&renderer);
        assert!(first.is_some());

        renderer.render_scene(&Scene::default(), device_size(16, 16))?;
        assert_eq!(target_texture(&renderer), first);

        renderer.render_scene(&Scene::default(), device_size(16, 17))?;
        assert_ne!(target_texture(&renderer), first);
        Ok(())
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn headless_renderer_rejects_invalid_sizes() -> anyhow::Result<()> {
        let mut renderer = WgpuHeadlessRenderer::new()?;
        let too_large = renderer.core.max_texture_size as i32 + 1;

        for size in [
            device_size(0, 8),
            device_size(8, 0),
            device_size(-1, 8),
            device_size(too_large, 8),
        ] {
            assert!(
                renderer.render_scene(&Scene::default(), size).is_err(),
                "{size:?} should be rejected"
            );
            assert!(
                renderer
                    .render_scene_to_image(&Scene::default(), size)
                    .is_err(),
                "{size:?} should be rejected"
            );
        }

        // Rejection must leave the renderer usable.
        let image = renderer.render_scene_to_image(&Scene::default(), device_size(4, 4))?;
        assert_eq!(image.dimensions(), (4, 4));
        Ok(())
    }

    #[test]
    fn gles_uniforms_match_host_and_fill_16_byte_slots() {
        let module = naga::front::wgsl::parse_str(WEBGL_SHADERS).unwrap();
        let mut checked = 0;
        for (_, var) in module.global_variables.iter() {
            if var.space != naga::AddressSpace::Uniform {
                continue;
            }
            let ty = &module.types[var.ty];
            let naga::TypeInner::Struct { span, .. } = &ty.inner else {
                panic!("expected uniform struct for {:?}", var.name);
            };
            let host = match ty.name.as_deref() {
                Some("GlobalParams") => std::mem::size_of::<GlobalParams>(),
                Some("GammaParams") => std::mem::size_of::<GammaParams>(),
                Some("SurfaceParams") => std::mem::size_of::<SurfaceParams>(),
                name => panic!("unverified uniform {name:?}"),
            };
            assert_eq!(*span as usize, host, "{:?}", ty.name);
            assert_eq!(host % 16, 0, "{:?}", ty.name);
            checked += 1;
        }
        assert_eq!(checked, 3);
    }

    #[test]
    fn webgl_shader_is_valid_wgsl_without_storage_buffers() {
        assert!(!WEBGL_SHADERS.contains("var<storage"));
        validate_wgsl(WEBGL_SHADERS, naga::valid::Capabilities::empty());
    }

    #[test]
    fn storage_buffer_shader_is_valid_wgsl() {
        validate_wgsl(STORAGE_BUFFER_SHADERS, naga::valid::Capabilities::empty());
    }

    #[test]
    fn subpixel_shader_is_valid_wgsl() {
        validate_wgsl(
            SUBPIXEL_SHADERS,
            naga::valid::Capabilities::DUAL_SOURCE_BLENDING,
        );
    }

    fn validate_wgsl(source: &str, capabilities: naga::valid::Capabilities) {
        let module = naga::front::wgsl::parse_str(source).expect("shader should parse");
        naga::valid::Validator::new(naga::valid::ValidationFlags::all(), capabilities)
            .validate(&module)
            .expect("shader should validate");
    }

    #[test]
    fn webgl_record_sizes_match_shader_word_strides() {
        assert_eq!(std::mem::size_of::<LayerParams>(), 24 * 4);
        assert_eq!(std::mem::size_of::<Quad>(), 40 * 4);
        assert_eq!(std::mem::size_of::<Shadow>(), 28 * 4);
        assert_eq!(std::mem::size_of::<PathRasterizationVertex>(), 6 * 4);
        assert_eq!(std::mem::size_of::<PathStyle>(), 22 * 4);
        assert_eq!(std::mem::size_of::<PathSprite>(), 4 * 4);
        assert_eq!(std::mem::size_of::<Underline>(), 16 * 4);
        assert_eq!(std::mem::size_of::<MonochromeSprite>(), 28 * 4);
        assert_eq!(std::mem::size_of::<SubpixelSprite>(), 28 * 4);
        assert_eq!(std::mem::size_of::<PolychromeSprite>(), 24 * 4);
    }

    #[test]
    fn webgl_layer_layout_matches_decoder() {
        assert_eq!(std::mem::offset_of!(LayerParams, bounds), 0);
        assert_eq!(std::mem::offset_of!(LayerParams, content_mask), 16);
        assert_eq!(std::mem::offset_of!(LayerParams, clip), 32);
        assert_eq!(std::mem::offset_of!(LayerParams, region), 48);
        assert_eq!(std::mem::offset_of!(LayerParams, texture_size), 64);
        assert_eq!(std::mem::offset_of!(LayerParams, opacity), 72);
        assert_eq!(std::mem::offset_of!(LayerParams, clip_radius), 76);
        assert_eq!(std::mem::offset_of!(LayerParams, matte), 80);
    }

    #[test]
    fn webgl_path_layout_matches_decoder() {
        assert_eq!(std::mem::offset_of!(PathRasterizationVertex, xy_position), 0);
        assert_eq!(std::mem::offset_of!(PathRasterizationVertex, st_position), 8);
        assert_eq!(std::mem::offset_of!(PathRasterizationVertex, style), 16);
        assert_eq!(std::mem::offset_of!(PathRasterizationVertex, pad), 20);
        assert_eq!(std::mem::offset_of!(PathStyle, color), 0);
        assert_eq!(std::mem::offset_of!(PathStyle, bounds), 72);
        assert_eq!(std::mem::offset_of!(PathSprite, bounds), 0);
        // Texture path addressing relies on 4-byte word indexing into texel-aligned slices.
        assert_eq!(std::mem::size_of::<PathRasterizationVertex>() % 4, 0);
        assert_eq!(std::mem::size_of::<PathStyle>() % 4, 0);
        assert_eq!(std::mem::size_of::<PathSprite>() as u64, INSTANCE_TEXTURE_TEXEL_SIZE);
    }

    #[test]
    fn webgl_quad_layout_matches_fixed_decoder() {
        let quad = Quad {
            order: 41,
            border_style: BorderStyle::Dashed,
            bounds: Bounds {
                origin: Point {
                    x: 1.0.into(),
                    y: 2.0.into(),
                },
                size: Size {
                    width: 3.0.into(),
                    height: 4.0.into(),
                },
            },
            content_mask: ContentMask {
                bounds: Bounds {
                    origin: Point {
                        x: 5.0.into(),
                        y: 6.0.into(),
                    },
                    size: Size {
                        width: 7.0.into(),
                        height: 8.0.into(),
                    },
                },
            },
            background: linear_gradient(
                11.0,
                linear_color_stop(
                    Hsla {
                        h: 12.0,
                        s: 13.0,
                        l: 14.0,
                        a: 15.0,
                    },
                    16.0,
                ),
                linear_color_stop(
                    Hsla {
                        h: 17.0,
                        s: 18.0,
                        l: 19.0,
                        a: 20.0,
                    },
                    21.0,
                ),
            )
            .color_space(ColorSpace::Oklab),
            border_color: Hsla {
                h: 22.0,
                s: 23.0,
                l: 24.0,
                a: 25.0,
            },
            corner_radii: Corners {
                top_left: 26.0.into(),
                top_right: 27.0.into(),
                bottom_right: 28.0.into(),
                bottom_left: 29.0.into(),
            },
            border_widths: Edges {
                top: 30.0.into(),
                right: 31.0.into(),
                bottom: 32.0.into(),
                left: 33.0.into(),
            },
        };

        let bytes = unsafe { InstanceArray::new(std::slice::from_ref(&quad)).bytes };
        let words: &[u32] = bytemuck::cast_slice(bytes);
        assert_eq!(
            words,
            &[
                41,
                1,
                1.0_f32.to_bits(),
                2.0_f32.to_bits(),
                3.0_f32.to_bits(),
                4.0_f32.to_bits(),
                5.0_f32.to_bits(),
                6.0_f32.to_bits(),
                7.0_f32.to_bits(),
                8.0_f32.to_bits(),
                1,
                1,
                0,
                0,
                0,
                0,
                11.0_f32.to_bits(),
                12.0_f32.to_bits(),
                13.0_f32.to_bits(),
                14.0_f32.to_bits(),
                15.0_f32.to_bits(),
                16.0_f32.to_bits(),
                17.0_f32.to_bits(),
                18.0_f32.to_bits(),
                19.0_f32.to_bits(),
                20.0_f32.to_bits(),
                21.0_f32.to_bits(),
                0,
                22.0_f32.to_bits(),
                23.0_f32.to_bits(),
                24.0_f32.to_bits(),
                25.0_f32.to_bits(),
                26.0_f32.to_bits(),
                27.0_f32.to_bits(),
                28.0_f32.to_bits(),
                29.0_f32.to_bits(),
                30.0_f32.to_bits(),
                31.0_f32.to_bits(),
                32.0_f32.to_bits(),
                33.0_f32.to_bits(),
            ]
        );
    }
    #[cfg(all(
        feature = "render-counts",
        any(target_os = "linux", target_os = "macos", target_os = "windows")
    ))]
    #[test]
    fn steady_mixed_scene_uses_one_instance_upload() -> anyhow::Result<()> {
        for (mut renderer, direct) in upload_modes()? {
            steady_mixed_scene(&mut renderer, direct)?;
        }
        Ok(())
    }

    #[cfg(all(
        feature = "render-counts",
        any(target_os = "linux", target_os = "macos", target_os = "windows")
    ))]
    fn steady_mixed_scene(renderer: &mut WgpuHeadlessRenderer, direct: bool) -> anyhow::Result<()> {
        let size = device_size(96, 64);
        // The texture transport uses write_texture, outside the buffer
        // counter; direct uploads write mapped memory without staging.
        let instance_writes = u64::from(!renderer.core.uses_texture_instances && !direct);
        let mut scene = Scene::default();
        let quad = solid_quad(0., 0., 13., 13., gpui::red());
        let bounds = solid_quad(4., 18., 32., 4., gpui::blue()).bounds;
        scene.insert_primitive(quad);
        scene.insert_primitive(Underline {
            order: 0,
            pad: 0,
            bounds,
            content_mask: ContentMask { bounds },
            color: gpui::blue(),
            thickness: 4.0.into(),
            wavy: false.into(),
        });
        scene.finish();
        renderer.render_scene(&scene, size)?;
        take_render_counts();
        let frame = renderer.render_scene_to_image(&scene, size)?;
        assert_pixel(&frame, 8, 8, RED);
        assert_pixel(&frame, 12, 20, BLUE);
        let [_, writes, groups, _] = take_render_counts();
        assert_eq!((writes, groups), (instance_writes, 0));
        renderer.render_scene(&Scene::default(), size)?;
        assert_eq!(take_render_counts()[1], 0);
        let frame = renderer.render_scene_to_image(&scene, device_size(192, 128))?;
        assert_eq!(take_render_counts()[1], instance_writes + 1);
        assert_pixel(&frame, 8, 8, RED);
        assert_pixel(&frame, 12, 20, BLUE);
        assert_pixel(&frame, 24, 8, BLACK);
        // Alternating a strip and the enclosing window should only upload instances.
        for target in [size, device_size(192, 128), size] {
            let frame = renderer.render_scene_to_image(&scene, target)?;
            assert_eq!(take_render_counts()[1], instance_writes);
            assert_pixel(&frame, 12, 20, BLUE);
            assert_pixel(&frame, 24, 8, BLACK);
        }
        let frame = renderer.render_scene_to_image(&scene, device_size(80, 48))?;
        assert_eq!(take_render_counts()[1], instance_writes + 1);
        assert_pixel(&frame, 12, 20, BLUE);
        for target in [size, device_size(192, 128), device_size(80, 48)] {
            let frame = renderer.render_scene_to_image(&scene, target)?;
            assert_eq!(take_render_counts()[1], instance_writes);
            assert_pixel(&frame, 12, 20, BLUE);
        }
        renderer.render_scene(&scene, device_size(48, 48))?;
        assert_eq!(take_render_counts()[1], instance_writes + 1);
        renderer.render_scene(&scene, size)?;
        assert_eq!(take_render_counts()[1], instance_writes + 1);
        Ok(())
    }
    #[cfg(all(
        feature = "render-counts",
        any(target_os = "linux", target_os = "macos", target_os = "windows")
    ))]
    #[test]
    fn path_growth_and_resize() -> anyhow::Result<()> {
        for (mut renderer, direct) in upload_modes()? {
            path_growth(&mut renderer, direct)?;
        }
        Ok(())
    }

    #[cfg(all(
        feature = "render-counts",
        any(target_os = "linux", target_os = "macos", target_os = "windows")
    ))]
    fn path_growth(renderer: &mut WgpuHeadlessRenderer, direct: bool) -> anyhow::Result<()> {
        renderer.core.instance_data_capacity = std::mem::size_of::<Quad>() as u64;
        let mut scene = Scene::default();
        scene.insert_primitive(solid_quad(0., 0., 16., 16., gpui::red()));
        let xy = |x, y| gpui::point(gpui::px(x), gpui::px(y));
        let mut path = Path::new(xy(24., 8.));
        path.line_to(xy(56., 8.));
        path.line_to(xy(56., 40.));
        path.line_to(xy(24., 40.));
        path.color = gpui::blue().into();
        path.content_mask.bounds = path.bounds;
        scene.insert_primitive(path.scale(1.));
        scene.finish();
        // Staging makes its instance group, then grows it once; direct
        // slots are pooled outside the counts.
        let first = if direct { 1 } else { 3 };
        for (n, expected_groups) in [(64, first), (64, 0), (96, 1), (64, 1)] {
            take_render_counts();
            let frame = renderer.render_scene_to_image(&scene, device_size(n, n))?;
            assert_eq!(take_render_counts()[2], expected_groups);
            assert_pixel(&frame, 8, 8, RED);
            assert_pixel(&frame, 36, 30, BLUE);
            assert_pixel(&frame, 58, 30, BLACK);
        }

        if direct {
            return Ok(());
        }
        // Fill the buffer exactly with one path scene, then queue one small
        // pane before it. The same path scene must still fit without growth.
        let core = &mut renderer.core;
        let (texture, view) = WgpuRendererCore::create_path_intermediate(
            &core.resources.device, core.target_format, 64, 64,
        );
        let capture = |core: &mut WgpuRendererCore, scene: &Scene| {
            core.render_pass(scene, &view, Some(&texture), device_size(64, 64),
                false, wgpu::Color::BLACK, true)
        };
        core.instance_data_capacity = 1024 * 1024;
        capture(core, &scene)?;
        let required = core.resources.captures.end.get();
        core.resources.captures.flush(&core.resources.queue);
        core.instance_data_capacity = required;
        core.max_instance_data_size = required;
        let mut pane = Scene::default();
        pane.insert_primitive(solid_quad(0., 0., 4., 4., gpui::red()));
        pane.finish();
        capture(core, &pane)?;
        capture(core, &scene)?;
        assert_eq!(core.resources.captures.end.get(), required);
        core.resources.captures.flush(&core.resources.queue);
        Ok(())
    }

    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    #[test]
    fn oversized_scene_is_rejected_before_any_partial_upload() -> anyhow::Result<()> {
        for (mut renderer, _) in upload_modes()? {
            oversized_scene(&mut renderer.core)?;
        }
        Ok(())
    }

    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    fn oversized_scene(core: &mut WgpuRendererCore) -> anyhow::Result<()> {
        let cap = 8 * std::mem::size_of::<Quad>() as u64;
        core.instance_data_capacity = cap;
        core.max_instance_data_size = cap + std::mem::size_of::<Underline>() as u64;
        let mut scene = Scene::default();
        for i in 0..8 {
            let quad = solid_quad(i as f32 * 8., 0., 8., 8., gpui::red());
            let bounds = quad.bounds;
            scene.insert_primitive(quad);
            scene.insert_primitive(Underline {
                order: 0,
                pad: 0,
                bounds,
                content_mask: ContentMask { bounds },
                color: gpui::blue(),
                thickness: 1.0.into(),
                wavy: false.into(),
            });
        }
        scene.finish();
        for _ in 0..2 {
            assert!(core.write_instances(&scene, &mut 0).is_err());
            assert_eq!(core.instance_data_capacity, cap);
            let ring = core.resources.captures.direct.borrow();
            assert!(!ring.has_open() && ring.slots.is_empty(), "no direct slot either");
        }
        Ok(())
    }

    #[test]
    fn instance_offsets_address_whole_records_and_upload_units() {
        for alignment in [wgpu::COPY_BUFFER_ALIGNMENT, INSTANCE_TEXTURE_TEXEL_SIZE] {
            let mut end = 0;
            let bytes = [0u8; 512];
            for stride in [
                std::mem::size_of::<Quad>(),
                std::mem::size_of::<PathRasterizationVertex>(),
                std::mem::size_of::<PathStyle>(),
                std::mem::size_of::<PathSprite>(),
                std::mem::size_of::<Underline>(),
            ] {
                let array = InstanceArray {
                    bytes: &bytes[..stride],
                    stride: stride as u64,
                };
                let previous = end;
                let offset = array.reserve(&mut end, alignment);
                assert!(offset >= previous);
                assert_eq!(offset % alignment, 0);
                assert_eq!(offset % array.stride, 0);
                assert!(end >= offset + array.stride);
                assert_eq!(end % alignment, 0);
                let before_empty = end;
                InstanceArray { bytes: &[], ..array }.reserve(&mut end, alignment);
                assert_eq!(end, before_empty);
            }
        }
    }

    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    #[test]
    fn layers_use_their_own_bounds_clip_and_opacity_after_quads() -> anyhow::Result<()> {
        for (mut renderer, direct) in upload_modes()? {
            layers_after_quads(&mut renderer, direct)?;
        }
        Ok(())
    }

    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    fn layers_after_quads(renderer: &mut WgpuHeadlessRenderer, direct: bool) -> anyhow::Result<()> {
        #[cfg(not(feature = "render-counts"))]
        let _ = direct;
        let core = &mut renderer.core;
        let (texture, view) = WgpuRendererCore::create_path_intermediate(
            &core.resources.device,
            core.target_format,
            16,
            16,
        );
        core.render_frame(
            &Scene::default(),
            &view,
            Some(&texture),
            device_size(16, 16),
            false,
            wgpu::Color::RED,
        )?;
        let source = gpui::LayerTexture::new(WgpuLayer {
            sampling: None,
            texture: Rc::new(texture),
            view,
            region: [0., 0., 16., 16.],
            device: core.resources.device.clone(),
            binding: Default::default(),
            errors: renderer.context.errors().clone(),
        });
        let mut scene = Scene::default();
        scene.insert_primitive(solid_quad(0., 0., 8., 8., gpui::blue()));
        for (index, opacity) in [1., 0., 1.].into_iter().enumerate() {
            let bounds = solid_quad(16. + 16. * index as f32, 0., 16., 16., gpui::red()).bounds;
            scene.insert_primitive(gpui::PaintSurface {
                order: 0,
                bounds,
                content_mask: ContentMask { bounds },
                opacity,
                clip: bounds,
                corner_radii: Corners::all(if index == 2 { 8. } else { 0. }.into()),
                source: gpui::PaintSurfaceSource::Layer(source.clone()),
            });
        }
        scene.finish();
        #[cfg(feature = "render-counts")]
        {
            renderer.render_scene(&scene, device_size(64, 16))?;
            take_render_counts();
        }
        let frame = renderer.render_scene_to_image(&scene, device_size(64, 16))?;
        #[cfg(feature = "render-counts")]
        if !renderer.core.uses_texture_instances {
            assert_eq!(take_render_counts()[1], u64::from(!direct));
        }
        assert_pixel(&frame, 4, 4, BLUE);
        assert_pixel(&frame, 16, 0, RED);
        assert_pixel(&frame, 40, 8, BLACK);
        assert_pixel(&frame, 48, 0, BLACK);
        assert_pixel(&frame, 56, 8, RED);
        Ok(())
    }

    /// Alternating composite modes must split even when the texture is shared.
    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    #[test]
    fn linear_light_layer_opacity_matches_live_quads() -> anyhow::Result<()> {
        let mut renderer = WgpuHeadlessRenderer::new()?;
        let core = &mut renderer.core;
        let (texture, view) = WgpuRendererCore::create_path_intermediate(
            &core.resources.device, core.target_format, 16, 16,
        );
        core.render_frame(
            &Scene::default(), &view, Some(&texture), device_size(16, 16), false, wgpu::Color::RED,
        )?;
        let layer = gpui::LayerTexture::new(WgpuLayer {
            sampling: None,
            texture: Rc::new(texture),
            view,
            region: [0., 0., 16., 16.],
            device: core.resources.device.clone(),
            binding: Default::default(),
            errors: renderer.context.errors().clone(),
        });
        let mut scene = Scene::default();
        scene.insert_primitive(solid_quad(0., 0., 48., 16., gpui::blue()));
        for (index, linear) in [false, true, false].into_iter().enumerate() {
            let bounds = solid_quad(16. * index as f32, 0., 16., 16., gpui::red()).bounds;
            scene.insert_primitive(gpui::PaintSurface {
                order: 0,
                bounds,
                content_mask: ContentMask { bounds },
                opacity: 0.5,
                clip: bounds,
                corner_radii: Corners::default(),
                source: gpui::PaintSurfaceSource::Layer(layer.clone().with_linear_light(linear)),
            });
        }
        scene.finish();
        for format in [renderer.core.linear_format, None] {
            renderer.core.linear_format = format;
            let frame = renderer.render_scene_to_image(&scene, device_size(48, 16))?;
            assert_pixel(&frame, 8, 8, [128, 0, 128, 255]);
            assert_pixel(&frame, 24, 8, [188, 0, 188, 255]);
            assert_pixel(&frame, 40, 8, [128, 0, 128, 255]);
        }
        Ok(())
    }

    /// Capturing Flat 2D `QuadComposite::LinearLight` chrome (pane fills, borders,
    /// selection glow, Main View outline) into a transparent layer and compositing
    /// it back over the world backdrop at opacity 1 must match the direct live
    /// frame on both the sRGB-view and GLES/WebGL sampled paths, while normal
    /// layers stay on sRGB blending.
    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    #[test]
    fn linear_light_captured_layer_matches_direct_render_for_pane_border_and_glow() -> anyhow::Result<()> {
        let rgba = |[r, g, b]: [u8; 3], a: f32| gpui::Rgba {
            r: r as f32 / 255.,
            g: g as f32 / 255.,
            b: b as f32 / 255.,
            a,
        };
        const W: i32 = 96;
        const H: i32 = 48;
        let size = device_size(W, H);
        let full = solid_quad(0., 0., W as f32, H as f32, gpui::black()).bounds;

        let insert_chrome = |scene: &mut Scene| {
            // Selection glow around the primary pane.
            let mut glow = solid_quad(5., 5., 46., 38., gpui::black());
            glow.corner_radii = Corners::all(ScaledPixels(13.));
            glow.background = gpui::outer_glow_fill(rgba(GLOW_TINT, 0.25), 9.);
            glow.background.composite = QuadComposite::LinearLight;
            scene.insert_primitive(glow);

            // Primary translucent pane fill + 1 px rounded border (#282c34 @ 0.85, #384151).
            let mut pane = solid_quad(14., 14., 28., 20., rgba([0x38, 0x41, 0x51], 1.).into());
            pane.background = gpui::linear_light_fill(rgba([0x28, 0x2c, 0x34], 0.85));
            pane.border_widths = Edges::all(ScaledPixels(1.));
            pane.corner_radii = Corners::all(ScaledPixels(4.));
            scene.insert_primitive(pane);

            // Second pane at 50% alpha (high gamma sensitivity).
            let mut soft = solid_quad(52., 10., 28., 28., rgba([0x28, 0x2c, 0x34], 0.5).into());
            soft.background = gpui::linear_light_fill(rgba([0x28, 0x2c, 0x34], 0.5));
            scene.insert_primitive(soft);

            // Main View outline (transparent tint fill + 2 px border).
            let mut outline = solid_quad(2., 2., 92., 44., rgba(GLOW_TINT, 1.).into());
            outline.background = gpui::linear_light_fill(rgba(GLOW_TINT, 0.));
            outline.border_widths = Edges::all(ScaledPixels(2.));
            scene.insert_primitive(outline);
        };

        let max_rgb_delta = |a: &image::RgbaImage, b: &image::RgbaImage| -> u8 {
            a.pixels()
                .zip(b.pixels())
                .flat_map(|(pa, pb)| (0..3).map(move |c| pa.0[c].abs_diff(pb.0[c])))
                .max()
                .unwrap_or(0)
        };

        let mut renderer = WgpuHeadlessRenderer::new()?;
        let view_format = renderer.core.linear_format;

        for format in [view_format, None] {
            renderer.core.linear_format = format;
            renderer.core.resources.offscreen = None;
            let mode = if format.is_some() { "srgb_view" } else { "sampled" };

            // Capture LinearLight chrome into a transparent layer (like `filter_layer`).
            let mut capture_scene = Scene::default();
            insert_chrome(&mut capture_scene);
            capture_scene.finish();
            assert!(capture_scene.has_linear_light());

            let capture_tex = renderer.core.resources.device.create_texture(&wgpu::TextureDescriptor {
                label: Some("linear_layer_capture"),
                size: wgpu::Extent3d { width: W as u32, height: H as u32, depth_or_array_layers: 1 },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: renderer.core.target_format,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::TEXTURE_BINDING
                    | wgpu::TextureUsages::COPY_SRC
                    | wgpu::TextureUsages::COPY_DST,
                view_formats: renderer.core.target_view_formats(),
            });
            let capture_view = capture_tex.create_view(&wgpu::TextureViewDescriptor::default());
            renderer.core.render_frame(
                &capture_scene,
                &capture_view,
                Some(&capture_tex),
                size,
                false,
                wgpu::Color::TRANSPARENT,
            )?;
            let captured = gpui::LayerTexture::new(WgpuLayer {
                sampling: None,
                texture: Rc::new(capture_tex),
                view: capture_view,
                region: [0., 0., W as f32, H as f32],
                device: renderer.core.resources.device.clone(),
                binding: Default::default(),
                errors: renderer.context.errors().clone(),
            });

            let surface_scene = |backdrop: [u8; 3], layer: gpui::LayerTexture| {
                let mut scene = Scene::default();
                scene.push_layer(full);
                scene.insert_primitive(solid_quad(0., 0., W as f32, H as f32, rgba(backdrop, 1.).into()));
                scene.pop_layer();
                scene.push_layer(full);
                scene.insert_primitive(gpui::PaintSurface {
                    order: 0,
                    bounds: full,
                    content_mask: ContentMask { bounds: full },
                    opacity: 1.,
                    clip: full,
                    corner_radii: Corners::default(),
                    source: gpui::PaintSurfaceSource::Layer(layer),
                });
                scene.pop_layer();
                scene.finish();
                scene
            };

            for (name, backdrop) in [("dark", [37u8, 40, 48]), ("light", [204u8, 204, 204])] {
                let mut direct_scene = Scene::default();
                direct_scene.push_layer(full);
                direct_scene.insert_primitive(solid_quad(0., 0., W as f32, H as f32, rgba(backdrop, 1.).into()));
                direct_scene.pop_layer();
                direct_scene.push_layer(full);
                insert_chrome(&mut direct_scene);
                direct_scene.pop_layer();
                direct_scene.finish();

                let direct = render_transparent(&mut renderer, &direct_scene, size)?;

                let linear_scene = surface_scene(backdrop, captured.clone().with_linear_light(true));
                assert!(linear_scene.has_linear_light(), "{mode}/{name}: linear layer must mark scene");
                let linear_img = render_transparent(&mut renderer, &linear_scene, size)?;
                let delta = max_rgb_delta(&direct, &linear_img);
                assert!(delta <= 1, "{mode}/{name}: linear layer shifted by {delta}/255 vs direct");

                // Unmarked sRGB composite of the same capture shows the old frame-0 shift.
                let srgb_scene = surface_scene(backdrop, captured.clone());
                assert!(!srgb_scene.has_linear_light(), "{mode}/{name}: unmarked layer must stay normal");
                let srgb_img = render_transparent(&mut renderer, &srgb_scene, size)?;
                let old_shift = max_rgb_delta(&direct, &srgb_img);
                assert!(
                    old_shift >= 20,
                    "{mode}/{name}: expected old sRGB layer composite to shift noticeably, got {old_shift}/255"
                );
            }

            // Control: a Normal translucent layer stays on sRGB blending and matches direct Normal.
            let mut normal_cap_scene = Scene::default();
            normal_cap_scene.insert_primitive(solid_quad(10., 10., 32., 24., rgba([0x8e, 0xca, 0xff], 0.5).into()));
            normal_cap_scene.finish();
            assert!(!normal_cap_scene.has_linear_light());
            let (norm_tex, norm_view) = WgpuRendererCore::create_path_intermediate(
                &renderer.core.resources.device,
                renderer.core.target_format,
                W as u32,
                H as u32,
            );
            renderer.core.render_frame(
                &normal_cap_scene,
                &norm_view,
                Some(&norm_tex),
                size,
                false,
                wgpu::Color::TRANSPARENT,
            )?;
            let norm_layer = gpui::LayerTexture::new(WgpuLayer {
                sampling: None,
                texture: Rc::new(norm_tex),
                view: norm_view,
                region: [0., 0., W as f32, H as f32],
                device: renderer.core.resources.device.clone(),
                binding: Default::default(),
                errors: renderer.context.errors().clone(),
            });
            let mut normal_direct_scene = Scene::default();
            normal_direct_scene.push_layer(full);
            normal_direct_scene.insert_primitive(solid_quad(0., 0., W as f32, H as f32, rgba([204, 204, 204], 1.).into()));
            normal_direct_scene.pop_layer();
            normal_direct_scene.push_layer(full);
            normal_direct_scene.insert_primitive(solid_quad(10., 10., 32., 24., rgba([0x8e, 0xca, 0xff], 0.5).into()));
            normal_direct_scene.pop_layer();
            normal_direct_scene.finish();
            let normal_direct = render_transparent(&mut renderer, &normal_direct_scene, size)?;
            let normal_composed = render_transparent(&mut renderer, &surface_scene([204, 204, 204], norm_layer), size)?;
            let normal_delta = max_rgb_delta(&normal_direct, &normal_composed);
            assert!(normal_delta <= 1, "{mode}: normal layer shifted by {normal_delta}/255");
        }

        renderer.core.linear_format = view_format;
        Ok(())
    }

    /// Manual offscreen GPU readback pressure probe: quantifies what happens when a
    /// transparent capture mixes Normal translucent quads (pane fill, status-strip
    /// card, 50% white high-gamma cell) with a `QuadComposite::LinearLight` quad
    /// (exited 55% black cover over opaque white). Because `filter_layer` marks any
    /// scene with `has_linear_light()` as a linear-light capture, compares the real
    /// GPU readback against a Normal-only capture, direct rendering, and the
    /// analytic HDR 2D linear-light composite across both sRGB-view and sampled
    /// fallback paths.
    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    #[test]
    #[ignore = "manual GPU readback pressure probe: run with --ignored --nocapture"]
    fn mixed_normal_and_linear_light_capture_readback_pressure() -> anyhow::Result<()> {
        let rgba = |[r, g, b]: [u8; 3], a: f32| gpui::Rgba {
            r: r as f32 / 255.,
            g: g as f32 / 255.,
            b: b as f32 / 255.,
            a,
        };
        let to_lin = |c: f32| {
            if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
        };
        let to_srgb = |l: f32| {
            let l = l.clamp(0., 1.);
            if l <= 0.0031308 { l * 12.92 } else { 1.055 * l.powf(1. / 2.4) - 0.055 }
        };
        let byte = |c: f32| (c.clamp(0., 1.) * 255.).round() as u8;
        let reference_over = |fg: [u8; 3], a: f32, bg: [u8; 3]| -> [u8; 4] {
            [
                byte(to_srgb(to_lin(fg[0] as f32 / 255.) * a + to_lin(bg[0] as f32 / 255.) * (1. - a))),
                byte(to_srgb(to_lin(fg[1] as f32 / 255.) * a + to_lin(bg[1] as f32 / 255.) * (1. - a))),
                byte(to_srgb(to_lin(fg[2] as f32 / 255.) * a + to_lin(bg[2] as f32 / 255.) * (1. - a))),
                255,
            ]
        };
        let rgb_diff = |a: [u8; 4], b: [u8; 4]| -> u8 {
            (0..3).map(|c| a[c].abs_diff(b[c])).max().unwrap_or(0)
        };

        const W: i32 = 128;
        const H: i32 = 48;
        let size = device_size(W, H);
        let full = solid_quad(0., 0., W as f32, H as f32, gpui::black()).bounds;

        const PANE_FILL: [u8; 3] = [0x28, 0x2c, 0x34];
        const PANE_ALPHA: f32 = 0.85;
        const STRIP_CARD: [u8; 3] = [0x09, 0x0b, 0x0f];
        const STRIP_ALPHA: f32 = 128. / 255.;
        const WHITE: [u8; 3] = [255, 255, 255];
        const STRESS_ALPHA: f32 = 0.5;
        const EXITED_ALPHA: f32 = 0.55;

        let insert_normal_tiles = |scene: &mut Scene| {
            scene.push_layer(full);
            // Tile A: Normal translucent pane fill (#282c34 @ 0.85).
            scene.insert_primitive(solid_quad(0., 0., 32., H as f32, rgba(PANE_FILL, PANE_ALPHA).into()));
            // Tile B: Normal translucent status-strip card (#090b0f80).
            scene.insert_primitive(solid_quad(32., 0., 32., H as f32, rgba(STRIP_CARD, STRIP_ALPHA).into()));
            // Tile C: Normal 50% white high-gamma stress cell.
            scene.insert_primitive(solid_quad(64., 0., 32., H as f32, rgba(WHITE, STRESS_ALPHA).into()));
            scene.pop_layer();
        };
        let insert_exited_tile = |scene: &mut Scene| {
            // Tile D: opaque white under LinearLight 55% black exited overlay.
            scene.push_layer(full);
            scene.insert_primitive(solid_quad(96., 0., 32., H as f32, rgba(WHITE, 1.).into()));
            scene.pop_layer();
            scene.push_layer(full);
            let mut exited = solid_quad(96., 0., 32., H as f32, gpui::black());
            exited.background = gpui::linear_light_fill(rgba([0, 0, 0], EXITED_ALPHA));
            scene.insert_primitive(exited);
            scene.pop_layer();
        };

        let mut normal_scene = Scene::default();
        insert_normal_tiles(&mut normal_scene);
        normal_scene.finish();
        assert!(!normal_scene.has_linear_light());

        let mut mixed_scene = Scene::default();
        insert_normal_tiles(&mut mixed_scene);
        insert_exited_tile(&mut mixed_scene);
        mixed_scene.finish();
        assert!(mixed_scene.has_linear_light());

        let capture_layer = |renderer: &mut WgpuHeadlessRenderer, scene: &Scene, linear: bool| -> anyhow::Result<gpui::LayerTexture> {
            let texture = renderer.core.resources.device.create_texture(&wgpu::TextureDescriptor {
                label: Some("mixed_pressure_capture"),
                size: wgpu::Extent3d { width: W as u32, height: H as u32, depth_or_array_layers: 1 },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: renderer.core.target_format,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::TEXTURE_BINDING
                    | wgpu::TextureUsages::COPY_SRC
                    | wgpu::TextureUsages::COPY_DST,
                view_formats: renderer.core.target_view_formats(),
            });
            let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
            renderer.core.render_frame(
                scene,
                &view,
                Some(&texture),
                size,
                false,
                wgpu::Color::TRANSPARENT,
            )?;
            Ok(gpui::LayerTexture::new(WgpuLayer {
                sampling: None,
                texture: Rc::new(texture),
                view,
                region: [0., 0., W as f32, H as f32],
                device: renderer.core.resources.device.clone(),
                binding: Default::default(),
                errors: renderer.context.errors().clone(),
            })
            .with_linear_light(linear))
        };

        let surface_scene = |backdrop: [u8; 3], layer: gpui::LayerTexture| {
            let mut scene = Scene::default();
            scene.push_layer(full);
            scene.insert_primitive(solid_quad(0., 0., W as f32, H as f32, rgba(backdrop, 1.).into()));
            scene.pop_layer();
            scene.push_layer(full);
            scene.insert_primitive(gpui::PaintSurface {
                order: 0,
                bounds: full,
                content_mask: ContentMask { bounds: full },
                opacity: 1.,
                clip: full,
                corner_radii: Corners::default(),
                source: gpui::PaintSurfaceSource::Layer(layer),
            });
            scene.pop_layer();
            scene.finish();
            scene
        };

        let tiles: [(&str, u32, Option<([u8; 3], f32)>); 4] = [
            ("pane_fill_85", 16, Some((PANE_FILL, PANE_ALPHA))),
            ("strip_card_50", 48, Some((STRIP_CARD, STRIP_ALPHA))),
            ("white_50_stress", 80, Some((WHITE, STRESS_ALPHA))),
            ("exited_white_linear", 112, None),
        ];
        let backdrops: [(&str, [u8; 3]); 2] = [
            ("dark_252830", [0x25, 0x28, 0x30]),
            ("light_cccccc", [0xcc, 0xcc, 0xcc]),
        ];

        let mut renderer = WgpuHeadlessRenderer::new()?;
        let view_format = renderer.core.linear_format;
        let formats: Vec<Option<wgpu::TextureFormat>> = if view_format.is_some() {
            vec![view_format, None]
        } else {
            vec![None]
        };

        let mut srgb_view_mixed: Vec<[u8; 4]> = Vec::new();
        let mut max_tile_c_vs_normal = 0u8;
        let mut max_tile_c_vs_reference = 0u8;

        for format in formats {
            renderer.core.linear_format = format;
            renderer.core.resources.offscreen = None;
            let mode = if format.is_some() { "srgb_view" } else { "sampled" };

            let raw_capture = render_transparent(&mut renderer, &mixed_scene, size)?;
            for (tile_name, x, _) in tiles {
                let raw = raw_capture.get_pixel(x, 24).0;
                eprintln!("mixed-capture-raw mode={mode} tile={tile_name}: capture_rgba={raw:?}");
            }

            let mixed_layer = capture_layer(&mut renderer, &mixed_scene, true)?;
            let normal_layer = capture_layer(&mut renderer, &normal_scene, false)?;
            let mut mode_mixed_samples = Vec::new();

            for (bg_name, bg) in backdrops {
                let mut direct_scene = Scene::default();
                direct_scene.push_layer(full);
                direct_scene.insert_primitive(solid_quad(0., 0., W as f32, H as f32, rgba(bg, 1.).into()));
                direct_scene.pop_layer();
                insert_normal_tiles(&mut direct_scene);
                insert_exited_tile(&mut direct_scene);
                direct_scene.finish();

                let direct_img = render_transparent(&mut renderer, &direct_scene, size)?;
                let mixed_img = render_transparent(&mut renderer, &surface_scene(bg, mixed_layer.clone()), size)?;
                let normal_img = render_transparent(&mut renderer, &surface_scene(bg, normal_layer.clone()), size)?;

                for (tile_name, x, normal_spec) in tiles {
                    let got_mixed = mixed_img.get_pixel(x, 24).0;
                    let got_direct = direct_img.get_pixel(x, 24).0;
                    let got_normal = normal_img.get_pixel(x, 24).0;
                    let want_reference = match normal_spec {
                        Some((fg, a)) => reference_over(fg, a, bg),
                        None => reference_over([0, 0, 0], EXITED_ALPHA, WHITE),
                    };
                    let d_normal = rgb_diff(got_mixed, got_normal);
                    let d_direct = rgb_diff(got_mixed, got_direct);
                    let d_reference = rgb_diff(got_mixed, want_reference);
                    mode_mixed_samples.push(got_mixed);

                    eprintln!(
                        "mixed-capture-pressure mode={mode} bg={bg_name} tile={tile_name}: \
                         mixed_linear={got_mixed:?} normal_capture={got_normal:?} direct={got_direct:?} \
                         reference={want_reference:?} | d_normal={d_normal} d_direct={d_direct} d_reference={d_reference}"
                    );

                    if normal_spec.is_some() {
                        let base_shift = rgb_diff(got_normal, got_direct);
                        assert!(
                            base_shift <= 1,
                            "{mode}/{bg_name}/{tile_name}: normal capture baseline shifted by {base_shift}/255 vs direct",
                        );
                    } else {
                        assert!(
                            d_direct <= 2 && d_reference <= 2,
                            "{mode}/{bg_name}/{tile_name}: LinearLight exited tile drifted: got {got_mixed:?}, direct {got_direct:?}, reference {want_reference:?}",
                        );
                    }

                    if tile_name == "white_50_stress" {
                        max_tile_c_vs_normal = max_tile_c_vs_normal.max(d_normal);
                        max_tile_c_vs_reference = max_tile_c_vs_reference.max(d_reference);
                    }
                }
            }

            if format.is_some() {
                srgb_view_mixed = mode_mixed_samples;
            } else if !srgb_view_mixed.is_empty() {
                for (i, (&a, &b)) in srgb_view_mixed.iter().zip(&mode_mixed_samples).enumerate() {
                    let path_delta = rgb_diff(a, b);
                    assert!(
                        path_delta <= 1,
                        "sample {i}: srgb_view {a:?} vs sampled {b:?} differed by {path_delta}/255",
                    );
                }
            }
        }

        assert!(
            max_tile_c_vs_normal >= 10 && max_tile_c_vs_reference >= 30,
            "expected measurable mixed-capture drift on white_50_stress, got d_normal={max_tile_c_vs_normal} d_reference={max_tile_c_vs_reference}",
        );

        renderer.core.linear_format = view_format;
        Ok(())
    }

    /// A headless renderer that only uses staging uploads.
    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    fn staging_renderer() -> anyhow::Result<WgpuHeadlessRenderer> {
        let renderer = WgpuHeadlessRenderer::new()?;
        renderer.core.resources.captures.direct.borrow_mut().enabled = false;
        Ok(renderer)
    }

    /// Staging, then direct uploads where the device has them, as
    /// `(renderer, direct)`: upload tests check both paths.
    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    fn upload_modes() -> anyhow::Result<Vec<(WgpuHeadlessRenderer, bool)>> {
        let mut modes = vec![(staging_renderer()?, false)];
        if let Some(renderer) = direct_renderer(direct_upload::DirectRing::SLOT_BYTES)? {
            modes.push((renderer, true));
        }
        Ok(modes)
    }

    /// A headless renderer with direct uploads on, or `None` without
    /// `MAPPABLE_PRIMARY_BUFFERS` (anything but macOS Metal with unified memory).
    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    fn direct_renderer(slot_bytes: u64) -> anyhow::Result<Option<WgpuHeadlessRenderer>> {
        let renderer = WgpuHeadlessRenderer::new()?;
        let features = renderer.core.resources.device.features();
        if renderer.core.uses_texture_instances || !features.contains(wgpu::Features::MAPPABLE_PRIMARY_BUFFERS) {
            return Ok(None);
        }
        let mut ring = renderer.core.resources.captures.direct.borrow_mut();
        ring.enabled = true;
        ring.slot_bytes = slot_bytes;
        drop(ring);
        Ok(Some(renderer))
    }

    /// Draws one 16 x 16 quad into a new target; `defer` keeps it pending.
    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    fn draw_quad(core: &mut WgpuRendererCore, color: Hsla, defer: bool) -> anyhow::Result<wgpu::Texture> {
        let target = core.resources.device.create_texture(&wgpu::TextureDescriptor {
            label: None,
            size: wgpu::Extent3d { width: 16, height: 16, depth_or_array_layers: 1 },
            mip_level_count: 1, sample_count: 1,
            dimension: wgpu::TextureDimension::D2, format: core.target_format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let mut scene = Scene::default();
        scene.insert_primitive(solid_quad(0., 0., 16., 16., color));
        scene.finish();
        core.render_pass(&scene, &target.create_view(&Default::default()), Some(&target),
            device_size(16, 16), false, wgpu::Color::TRANSPARENT, defer)?;
        Ok(target)
    }

    /// Deferred captures in one submission spread over every direct slot,
    /// then staging, and each keeps its own instances.
    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    #[test]
    fn direct_upload_keeps_deferred_captures_apart() -> anyhow::Result<()> {
        // One quad (160 B) per 256-byte slot: three slots, then staging.
        let Some(mut renderer) = direct_renderer(256)? else { return Ok(()) };
        let core = &mut renderer.core;
        let staging = core.instance_data_capacity;
        let white = [255, 255, 255, 255];
        let colors = [(gpui::red(), RED), (gpui::blue(), BLUE), (gpui::white(), white), (gpui::black(), BLACK)];
        #[cfg(feature = "render-counts")]
        take_profile();
        let mut targets = Vec::new();
        for (color, pixel) in colors {
            targets.push((draw_quad(core, color, true)?, pixel));
        }
        {
            let ring = core.resources.captures.direct.borrow();
            assert_eq!(ring.slots.len(), direct_upload::DirectRing::MAX_SLOTS);
            assert!(ring.slots.iter().all(|slot| slot.open), "every slot is in this submission");
        }
        assert_eq!(core.resources.captures.commands.borrow().len(), colors.len());
        core.resources.captures.flush(&core.resources.queue);
        assert!(core.resources.captures.direct.borrow().slots.iter().all(|slot| !slot.open));
        for (target, pixel) in &targets {
            assert_pixel(&core.resources.read_rgba(target)?, 8, 8, *pixel);
        }
        assert_eq!(core.instance_data_capacity, staging, "direct slots never resize staging");
        #[cfg(feature = "render-counts")]
        {
            let [off, _] = take_profile();
            let entry = |name: &str| off[PROFILE_NAMES.iter().position(|n| *n == name).expect(name)];
            assert_eq!(entry("direct_uploads"), 3);
            assert!(entry("stage_ns") > 0, "the fourth capture used staging");
        }
        Ok(())
    }

    /// The GPU may still read a submitted slot, so the next frame never
    /// writes it until it is mapped again. A held capture keeps its pixels
    /// while later frames cycle the slots.
    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    #[test]
    fn direct_upload_never_writes_a_slot_in_flight() -> anyhow::Result<()> {
        let Some(mut renderer) = direct_renderer(256)? else { return Ok(()) };
        let core = &mut renderer.core;
        let held = draw_quad(core, gpui::red(), false)?;
        {
            let ring = core.resources.captures.direct.borrow();
            assert_eq!(ring.slots.len(), 1);
            let state = ring.slots[0].state.load(std::sync::atomic::Ordering::Acquire);
            assert_eq!(state, direct_upload::IN_FLIGHT, "submitted and not yet mapped");
        }
        let white = [255, 255, 255, 255];
        for frame in 0..6 {
            #[cfg(feature = "render-counts")]
            take_profile();
            let (color, pixel) = if frame % 2 == 0 { (gpui::blue(), BLUE) } else { (gpui::white(), white) };
            let target = draw_quad(core, color, false)?;
            #[cfg(feature = "render-counts")]
            {
                let [off, _] = take_profile();
                let entry = |name: &str| off[PROFILE_NAMES.iter().position(|n| *n == name).expect(name)];
                assert_eq!(entry("direct_uploads"), 1, "frame {frame} wrote a mapped slot");
                assert_eq!(entry("stage_ns"), 0, "frame {frame} fell back to staging");
            }
            assert_pixel(&core.resources.read_rgba(&target)?, 8, 8, pixel);
            assert!(core.resources.captures.direct.borrow().slots.len() <= direct_upload::DirectRing::MAX_SLOTS);
        }
        assert_pixel(&core.resources.read_rgba(&held)?, 8, 8, RED);
        Ok(())
    }

    /// On by default only for macOS Metal with unified memory; other
    /// devices never ask for mappable storage. Resizes keep the slots, a
    /// memory trim drops them.
    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    #[test]
    fn direct_upload_is_on_for_unified_memory_and_trimmed() -> anyhow::Result<()> {
        let renderer = WgpuHeadlessRenderer::new()?;
        let adapter = &renderer.context.adapter;
        let device = &renderer.core.resources.device;
        let mappable = device.features().contains(wgpu::Features::MAPPABLE_PRIMARY_BUFFERS);
        assert_eq!(mappable, direct_upload::supported(adapter));
        if !cfg!(target_os = "macos") {
            assert!(!mappable);
        }
        let enabled = renderer.core.resources.captures.direct.borrow().enabled;
        assert_eq!(enabled, direct_upload::available(adapter, device, renderer.core.uses_texture_instances));
        #[cfg(not(feature = "render-counts"))]
        assert_eq!(enabled, mappable && !renderer.core.uses_texture_instances);
        drop(renderer);

        let Some(mut renderer) = direct_renderer(256)? else { return Ok(()) };
        let core = &mut renderer.core;
        let target = draw_quad(core, gpui::blue(), false)?;
        assert_pixel(&core.resources.read_rgba(&target)?, 8, 8, BLUE);
        assert_eq!(core.resources.captures.direct.borrow().slots.len(), 1);
        core.resources.invalidate_intermediate_textures();
        assert_eq!(core.resources.captures.direct.borrow().slots.len(), 1, "a resize keeps slots");
        core.resources.trim();
        assert!(core.resources.captures.direct.borrow().slots.is_empty());
        let target = draw_quad(core, gpui::red(), false)?;
        assert_pixel(&core.resources.read_rgba(&target)?, 8, 8, RED);
        Ok(())
    }

    /// A slot that fails to map, as on a lost device, turns direct uploads
    /// off: the frame falls back to staging and the slots are dropped.
    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    #[test]
    fn direct_upload_failure_falls_back_to_staging() -> anyhow::Result<()> {
        let Some(mut renderer) = direct_renderer(256)? else { return Ok(()) };
        let core = &mut renderer.core;
        let target = draw_quad(core, gpui::red(), false)?;
        // The readback waits for the GPU, so the slot's map callback has run.
        assert_pixel(&core.resources.read_rgba(&target)?, 8, 8, RED);
        {
            let ring = core.resources.captures.direct.borrow();
            assert_eq!(ring.slots[0].state.load(std::sync::atomic::Ordering::Acquire), direct_upload::FREE);
            ring.slots[0].state.store(direct_upload::FAILED, std::sync::atomic::Ordering::Release);
        }
        #[cfg(feature = "render-counts")]
        take_render_counts();
        for (color, pixel) in [(gpui::blue(), BLUE), (gpui::red(), RED)] {
            let target = draw_quad(core, color, false)?;
            #[cfg(feature = "render-counts")]
            assert!(take_render_counts()[1] >= 1, "staging wrote the instances");
            assert_pixel(&core.resources.read_rgba(&target)?, 8, 8, pixel);
            let ring = core.resources.captures.direct.borrow();
            assert!(!ring.enabled && ring.slots.is_empty() && !ring.has_open());
        }
        Ok(())
    }

    /// Bench profile entries land in the bank of the work that ran them:
    /// captures off-screen, the window draw on-screen.
    #[cfg(all(feature = "render-counts", any(target_os = "linux", target_os = "macos", target_os = "windows")))]
    #[test]
    fn profile_splits_off_screen_and_on_screen_work() -> anyhow::Result<()> {
        for (mut renderer, direct) in upload_modes()? {
            profile_split(&mut renderer.core, direct)?;
        }
        Ok(())
    }

    #[cfg(all(feature = "render-counts", any(target_os = "linux", target_os = "macos", target_os = "windows")))]
    fn profile_split(core: &mut WgpuRendererCore, direct: bool) -> anyhow::Result<()> {
        let entry = |bank: &[u64; PROFILE_LEN], name: &str| {
            bank[PROFILE_NAMES.iter().position(|n| *n == name).expect(name)]
        };
        let mut scene = Scene::default();
        scene.insert_primitive(solid_quad(0., 0., 8., 8., gpui::red()));
        scene.finish();
        let target = core.resources.device.create_texture(&wgpu::TextureDescriptor {
            label: None,
            size: wgpu::Extent3d { width: 16, height: 16, depth_or_array_layers: 1 },
            mip_level_count: 1, sample_count: 1,
            dimension: wgpu::TextureDimension::D2, format: core.target_format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let view = target.create_view(&Default::default());
        let draw = |core: &mut WgpuRendererCore, defer: bool| core.render_pass(
            &scene, &view, Some(&target), device_size(16, 16), false, wgpu::Color::BLACK, defer,
        );
        let quad = std::mem::size_of::<Quad>() as u64;
        // Mapped ranges round up to MAP_ALIGNMENT.
        let bytes = if direct { quad.next_multiple_of(wgpu::MAP_ALIGNMENT) } else { quad };
        let (upload, skipped) = if direct {
            ("direct_uploads", "stage_ns")
        } else if core.uses_texture_instances {
            ("write_ns", "direct_uploads")
        } else {
            ("stage_ns", "direct_uploads")
        };
        take_profile();

        // A capture submitted right away is all off-screen.
        draw(core, false)?;
        let [off, on] = take_profile();
        assert!(on.iter().all(|&n| n == 0), "nothing on-screen: {on:?}");
        assert_eq!(entry(&off, "upload_bytes"), bytes);
        assert_eq!(entry(&off, "grows"), 0);
        assert_eq!(entry(&off, skipped), 0, "{skipped}");
        for name in ["record_ns", upload, "prepare_ns", "encode_ns", "finish_ns", "submit_ns"] {
            assert!(entry(&off, name) > 0, "{name}");
        }

        // A deferred capture committed before the window draw stays
        // off-screen; the window's own upload, growth and submit do not.
        draw(core, true)?;
        core.resources.captures.flush(&core.resources.queue);
        {
            let _on_screen = OnScreen::begin();
            core.instance_data_capacity = quad - 4;
            draw(core, false)?;
        }
        let [off, on] = take_profile();
        assert_eq!(entry(&off, "upload_bytes"), bytes);
        assert!(entry(&off, "submit_ns") > 0, "the deferred capture's submit");
        assert_eq!(entry(&off, "grows"), 0);
        assert_eq!(entry(&on, "upload_bytes"), bytes);
        assert!(entry(&on, upload) > 0 && entry(&on, "submit_ns") > 0);
        // Only staging grows; direct slots ignore the staging capacity.
        assert_eq!(entry(&on, "grows"), u64::from(!direct));
        assert_eq!(entry(&on, "grow_ns") > 0, !direct);

        // Dropping the guard returns to the off-screen bank.
        draw(core, false)?;
        let [off, on] = take_profile();
        assert!(entry(&off, "record_ns") > 0);
        assert!(on.iter().all(|&n| n == 0), "{on:?}");
        Ok(())
    }

    /// Layer passes that match GPUI's LinearLight paths (the graph ribbon
    /// pass) get the sRGB view and sample count only when paths really
    /// render through a view of the target.
    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    #[test]
    fn layer_passes_see_the_srgb_view_linear_light_paths_render_through() -> anyhow::Result<()> {
        let mut renderer = WgpuHeadlessRenderer::new()?;
        let core = &mut renderer.core;
        let srgb = core.target_format.add_srgb_suffix();
        let samples = core.rendering_params.path_sample_count;
        core.linear_format = Some(srgb);
        core.linear_path_format = Some(srgb);
        assert_eq!(core.linear_path(), Some((srgb, samples)));
        // Without view formats (GLES) paths use a separate sRGB texture.
        core.linear_format = None;
        assert_eq!(core.linear_path(), None);
        // LinearLight paths drawn as normal paths.
        core.linear_format = Some(srgb);
        core.linear_path_format = None;
        assert_eq!(core.linear_path(), None);
        Ok(())
    }

    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    #[test]
    fn only_recycle_submitted_damage_strips_without_live_crops() -> anyhow::Result<()> {
        let mut renderer = WgpuHeadlessRenderer::new()?;
        let core = &mut renderer.core;
        let mut commands = LayerCommands {
            capture: None,
            captures: core.resources.captures.clone(),
            copies: core.resources.layer_copies.clone(),
            errors: renderer.context.errors().clone(),
            device: core.resources.device.clone(),
            queue: core.resources.queue.clone(),
            target_format: core.target_format,
            filterable_rgba16float_target: core.rendering_params.filterable_rgba16float_target,
            float_layer_blending: core.rendering_params.float_layer_blending,
            linear_path: core.linear_path(),
        };
        let device = commands.device.clone();
        let make = |height| device.create_texture(&wgpu::TextureDescriptor {
            label: None,
            size: wgpu::Extent3d { width: 16, height, depth_or_array_layers: 1 },
            mip_level_count: 1, sample_count: 1,
            dimension: wgpu::TextureDimension::D2, format: commands.target_format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_SRC | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let target = make(16);
        let frame = make(16);
        let view = frame.create_view(&Default::default());
        let draw = |core: &mut WgpuRendererCore| core.render_frame(
            &Scene::default(), &view, Some(&frame), device_size(16, 16), false, wgpu::Color::BLACK,
        );
        let patch = commands.layer(make(4));
        assert!(commands.copy_patch_before_draw(&patch, &target, 4).is_none());
        commands.capture = Some(patch.get::<WgpuLayer>().unwrap().texture.clone());
        let crop = commands.crop(&patch, [0., 0., 2., 2.]).unwrap();
        commands.copy_patch_before_draw(&patch, &target, 4).unwrap();
        commands.capture = None;
        drop(patch);
        draw(core)?;
        assert!(core.resources.patches.0.is_empty());
        drop(crop);
        let patch = commands.layer(make(4));
        commands.capture = Some(patch.get::<WgpuLayer>().unwrap().texture.clone());
        let src = commands.texture(&patch).unwrap();
        core.render_frame(&Scene::default(), &src.create_view(&Default::default()), Some(src),
            device_size(16, 4), false, wgpu::Color::RED)?;
        commands.copy_patch_before_draw(&patch, &target, 4).unwrap();
        commands.capture = None;
        drop(patch);
        assert!(core.resources.patches.0.is_empty());
        draw(core)?;
        let pool = &mut core.resources.patches;
        pool.recycle(make(4));
        assert!(pool.take(16, 5, commands.target_format).is_none());
        assert!(pool.take(16, 4, commands.target_format).is_some());
        assert!(pool.take(16, 4, commands.target_format).is_some());
        assert!(pool.take(16, 4, commands.target_format).is_none());
        pool.recycle(make(4));
        pool.recycle(make(6));
        pool.recycle(make(7));
        assert_eq!(pool.0.len(), 2);
        assert!(pool.take(16, 4, commands.target_format).is_none());
        let pixels = core.resources.read_rgba(&target)?;
        assert_pixel(&pixels, 8, 4, RED);
        assert_pixel(&pixels, 8, 7, RED);
        core.resources.invalidate_intermediate_textures();
        assert!(core.resources.patches.0.is_empty());
        Ok(())
    }
    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    #[test]
    fn atlas_binding_survives_an_empty_pass_but_not_page_replacement() -> anyhow::Result<()> {
        use gpui::{AtlasKey, ImageId, PlatformAtlas, RenderImageParams};
        let mut renderer = WgpuHeadlessRenderer::new()?;
        let core = &mut renderer.core;
        let atlas = core.atlas.clone();
        let key = AtlasKey::Image(RenderImageParams { image_id: ImageId(1), frame_index: 0 });
        let insert = || atlas.get_or_insert_with(key.clone(), &mut || {
            Ok(Some((device_size(4, 4), std::borrow::Cow::Owned(vec![255; 64]))))
        }).unwrap().unwrap();
        let tile = insert();
        let id = tile.texture_id;
        let mut scene = Scene::default();
        let bounds = solid_quad(0., 0., 4., 4., gpui::red()).bounds;
        scene.insert_primitive(PolychromeSprite {
            order: 0, pad: 0, tile, grayscale: false.into(), opacity: 1., bounds,
            content_mask: ContentMask { bounds }, corner_radii: Corners::all(0.0.into()),
        });
        scene.finish();
        core.prepare_texture_bind_groups(&scene);
        let original = core.resources.atlas_texture_bind_groups[&id].bind_group.clone();
        core.prepare_texture_bind_groups(&Scene::default());
        core.prepare_texture_bind_groups(&scene);
        assert_eq!(core.resources.atlas_texture_bind_groups[&id].bind_group, original);
        atlas.remove(&key);
        assert_eq!(insert().texture_id, id);
        core.prepare_texture_bind_groups(&scene);
        assert_ne!(core.resources.atlas_texture_bind_groups[&id].bind_group, original);
        atlas.remove(&key);
        core.prepare_texture_bind_groups(&Scene::default());
        assert!(core.resources.atlas_texture_bind_groups.is_empty());
        Ok(())
    }

    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    #[test]
    fn deferred_captures_keep_their_draws_and_flush_before_external_queue_access() -> anyhow::Result<()> {
        let mut renderer = WgpuHeadlessRenderer::new()?;
        let core = &mut renderer.core;
        let commands = LayerCommands {
            capture: None,
            captures: core.resources.captures.clone(),
            copies: core.resources.layer_copies.clone(),
            errors: renderer.context.errors().clone(),
            device: core.resources.device.clone(),
            queue: core.resources.queue.clone(),
            target_format: core.target_format,
            filterable_rgba16float_target: core.rendering_params.filterable_rgba16float_target,
            float_layer_blending: core.rendering_params.float_layer_blending,
            linear_path: core.linear_path(),
        };
        let make = |width| commands.device().create_texture(&wgpu::TextureDescriptor {
            label: None,
            size: wgpu::Extent3d { width, height: 16, depth_or_array_layers: 1 },
            mip_level_count: 1, sample_count: 1,
            dimension: wgpu::TextureDimension::D2, format: commands.target_format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let draw = |core: &mut WgpuRendererCore, target: &wgpu::Texture, x: f32| -> anyhow::Result<()> {
            let mut scene = Scene::default();
            scene.insert_primitive(solid_quad(x, 0., 4., 16., gpui::red()));
            scene.finish();
            core.render_pass(&scene, &target.create_view(&Default::default()), Some(target),
                device_size(target.width() as i32, 16), false, wgpu::Color::BLACK, true)
        };
        let a = make(32);
        let b = make(32);
        draw(core, &a, 0.)?;
        draw(core, &b, 8.)?;
        assert_eq!(commands.captures.commands.borrow().len(), 2);
        let _ = commands.queue();
        assert!(commands.captures.commands.borrow().is_empty());
        let first = core.resources.read_rgba(&a)?;
        let second = core.resources.read_rgba(&b)?;
        assert_pixel(&first, 1, 8, RED);
        assert_pixel(&first, 9, 8, BLACK);
        assert_pixel(&second, 1, 8, BLACK);
        assert_pixel(&second, 9, 8, RED);

        // A fourth viewport replaces a live uniform slot.
        let targets = [make(16), make(24), make(32), make(48)];
        for target in &targets {
            draw(core, target, 8.)?;
        }
        core.resources.invalidate_intermediate_textures();
        assert!(commands.captures.commands.borrow().is_empty());
        for target in &targets {
            let image = core.resources.read_rgba(target)?;
            assert_pixel(&image, 9, 8, RED);
            assert_pixel(&image, 13, 8, BLACK);
        }
        Ok(())
    }

    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    #[test]
    fn paths_select_their_own_background_after_a_nonempty_upload() -> anyhow::Result<()> {
        let mut renderer = WgpuHeadlessRenderer::new()?;
        let mut scene = Scene::default();
        scene.insert_primitive(solid_quad(0., 0., 4., 4., gpui::blue()));
        let xy = |x, y| gpui::point(gpui::px(x), gpui::px(y));
        for (x, color) in [(8., gpui::red()), (32., gpui::blue())] {
            let mut path = Path::new(xy(x, 8.));
            path.line_to(xy(x + 20., 8.));
            path.line_to(xy(x + 20., 28.));
            path.line_to(xy(x, 28.));
            path.color = color.into();
            path.content_mask.bounds = Bounds::new(xy(x + 3.25, 8.), gpui::size(gpui::px(12.), gpui::px(20.)));
            scene.insert_primitive(path.scale(1.));
        }
        scene.finish();
        let frame = renderer.render_scene_to_image(&scene, device_size(64, 32))?;
        assert_pixel(&frame, 9, 16, BLACK);
        assert_pixel(&frame, 16, 16, RED);
        assert_pixel(&frame, 40, 16, BLUE);
        assert_pixel(&frame, 51, 16, BLACK);
        Ok(())
    }

    /// A path keeps only the edge pixels whose centres lie in its bounds: the
    /// rasterization clip and the composite sprite both use the bounding box,
    /// and the sprite's top-left rule drops a centre on its bottom or right
    /// edge. Each band is drawn twice: with tight bounds, and with bounds 4 px
    /// wider from a zero-area triangle, which draws nothing. The difference
    /// is the clip. Bands 8 px wide, edges at .5, .3 and .7 of a pixel. A
    /// centre exactly on the leading edge is only reported: the sprite keeps
    /// it, and the rasterization clip reads an interpolated distance of zero.
    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    #[test]
    fn paths_drop_edge_pixels_whose_centres_leave_their_bounds() -> anyhow::Result<()> {
        let mut renderer = WgpuHeadlessRenderer::new()?;
        anyhow::ensure!(
            renderer.core.rendering_params.path_sample_count > 1,
            "partial edge coverage needs multisampled paths"
        );
        // Band start, and whether the leading (top/left) and trailing
        // (bottom/right) edge pixels keep their centres inside the band
        // (`None`: on the edge, reported only).
        const BANDS: [(f32, Option<bool>, Option<bool>); 3] =
            [(8.5, None, Some(false)), (24.3, Some(true), Some(false)), (40.7, Some(false), Some(true))];
        let canvas = Bounds::new(gpui::point(gpui::px(0.), gpui::px(0.)), gpui::size(gpui::px(64.), gpui::px(64.)));
        let render = |renderer: &mut WgpuHeadlessRenderer, vertical: bool, loose: bool| {
            let xy = |along: f32, across: f32| {
                if vertical { gpui::point(gpui::px(across), gpui::px(along)) } else { gpui::point(gpui::px(along), gpui::px(across)) }
            };
            let mut scene = Scene::default();
            for (start, ..) in BANDS {
                let end = start + 8.;
                let mut path = Path::new(xy(8., start));
                path.line_to(xy(56., start));
                path.line_to(xy(56., end));
                path.line_to(xy(8., end));
                if loose {
                    let (a, b) = (xy(4., start - 4.), xy(60., end + 4.));
                    path.push_triangle((a, b, a), (gpui::point(0., 1.), gpui::point(0., 1.), gpui::point(0., 1.)));
                }
                path.color = gpui::white().into();
                path.content_mask = ContentMask { bounds: canvas };
                scene.insert_primitive(path.scale(1.));
            }
            scene.finish();
            renderer.render_scene_to_image(&scene, device_size(64, 64))
        };
        for vertical in [false, true] {
            let tight = render(&mut renderer, vertical, false)?;
            let loose = render(&mut renderer, vertical, true)?;
            // Red channel at `pixel` across the band, halfway along it.
            let red = |image: &image::RgbaImage, pixel: u32| {
                let (x, y) = if vertical { (pixel, 32) } else { (32, pixel) };
                image.get_pixel(x, y).0[0]
            };
            for (start, leading, trailing) in BANDS {
                let end = start + 8.;
                let (first, last) = (start.floor() as u32, end.floor() as u32);
                for pixel in first + 1..last {
                    assert!(red(&tight, pixel) >= 252 && red(&loose, pixel) >= 252, "band {start} interior {pixel}");
                }
                for (pixel, kept) in [(first, leading), (last, trailing)] {
                    let (clipped, full) = (red(&tight, pixel), red(&loose, pixel));
                    eprintln!("vertical {vertical} band {start} pixel {pixel}: tight {clipped}, loose {full}");
                    assert!(full >= 20, "band {start} pixel {pixel}: the edge is partly covered ({full})");
                    match kept {
                        Some(true) => assert!(clipped.abs_diff(full) <= 1, "band {start} pixel {pixel}: centre inside, kept ({clipped} vs {full})"),
                        Some(false) => assert!(clipped <= 1, "band {start} pixel {pixel}: centre outside, dropped ({clipped} vs {full})"),
                        None => {}
                    }
                }
            }
        }
        Ok(())
    }

    /// Abutting opaque paths must match a continuous band even when the
    /// seam passes between the pixel centre and a covered MSAA sample.
    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    #[test]
    fn abutting_paths_share_an_edge_without_a_seam() -> anyhow::Result<()> {
        let mut renderer = WgpuHeadlessRenderer::new()?;
        anyhow::ensure!(
            renderer.core.rendering_params.path_sample_count > 1,
            "partial edge coverage needs multisampled paths"
        );
        let canvas = Bounds::new(gpui::point(gpui::px(0.), gpui::px(0.)), gpui::size(gpui::px(64.), gpui::px(64.)));
        let mut seams = Vec::new();
        for vertical in [false, true] {
            let xy = |along: f32, across: f32| {
                if vertical { gpui::point(gpui::px(across), gpui::px(along)) } else { gpui::point(gpui::px(along), gpui::px(across)) }
            };
            // An opaque white band from `from` to `to` along the seam axis.
            let band = |from: f32, to: f32| {
                let mut path = Path::new(xy(from, 16.));
                path.line_to(xy(to, 16.));
                path.line_to(xy(to, 48.));
                path.line_to(xy(from, 48.));
                path.color = gpui::white().into();
                path.content_mask = ContentMask { bounds: canvas };
                path.scale(1.)
            };
            // Red channel at `pixel` along the seam axis, halfway across the band.
            let red = |image: &image::RgbaImage, pixel: u32| {
                let (x, y) = if vertical { (32, pixel) } else { (pixel, 32) };
                image.get_pixel(x, y).0[0]
            };
            for seam in [24.3, 24.5, 24.7] {
                let mut split = Scene::default();
                split.insert_primitive(band(8., seam));
                split.insert_primitive(band(seam, 56.));
                split.finish();
                let mut whole = Scene::default();
                whole.insert_primitive(band(8., 56.));
                whole.finish();
                let split = renderer.render_scene_to_image(&split, device_size(64, 64))?;
                let whole = renderer.render_scene_to_image(&whole, device_size(64, 64))?;
                let pixel = seam.floor() as u32;
                let (got, reference) = (red(&split, pixel), red(&whole, pixel));
                eprintln!("vertical {vertical} seam {seam}: pixel {pixel} split {got}, whole {reference}");
                assert!(reference >= 252, "the reference covers pixel {pixel} ({reference})");
                for neighbour in [pixel - 1, pixel + 1] {
                    assert!(red(&split, neighbour) >= 252, "seam {seam}: pixel {neighbour} is inside one band");
                }
                if got.abs_diff(reference) > 3 {
                    seams.push(format!("vertical {vertical} seam {seam}: {got} vs {reference}"));
                }
            }
        }
        anyhow::ensure!(seams.is_empty(), "abutting paths leave seams: {seams:?}");
        Ok(())
    }

    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    #[test]
    fn interleaved_paths_composite_at_their_original_draw_order() -> anyhow::Result<()> {
        let mut renderer = WgpuHeadlessRenderer::new()?;
        check_interleaved_paths(&mut renderer)
    }

    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    #[test]
    fn texture_paths_address_geometry_and_styles_after_other_draws() -> anyhow::Result<()> {
        let mut renderer = WgpuHeadlessRenderer::new()?;
        renderer.core = WgpuRendererCore::with_instance_mode(
            &renderer.context,
            renderer.core.atlas.clone(),
            renderer.core.target_format,
            wgpu::CompositeAlphaMode::Opaque,
            true,
        );
        check_interleaved_paths(&mut renderer)
    }

    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    #[test]
    fn texture_paths_survive_instance_growth() -> anyhow::Result<()> {
        let mut renderer = WgpuHeadlessRenderer::new()?;
        renderer.core = WgpuRendererCore::with_instance_mode(
            &renderer.context,
            renderer.core.atlas.clone(),
            renderer.core.target_format,
            wgpu::CompositeAlphaMode::Opaque,
            true,
        );
        // Fit the scene's two quads so the first path batch forces a mid-frame
        // instance-texture grow and rebases vertices, styles and sprites together.
        let cap = 2 * std::mem::size_of::<Quad>() as u64;
        renderer.core.instance_data_capacity = cap;
        check_interleaved_paths(&mut renderer)?;
        assert!(
            renderer.core.instance_data_capacity > cap,
            "expected texture path batch to grow the instance texture mid-frame"
        );
        check_interleaved_paths(&mut renderer)
    }

    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    #[test]
    fn texture_paths_without_msaa() -> anyhow::Result<()> {
        let mut renderer = WgpuHeadlessRenderer::new()?;
        renderer.core = WgpuRendererCore::with_instance_mode(
            &renderer.context,
            renderer.core.atlas.clone(),
            renderer.core.target_format,
            wgpu::CompositeAlphaMode::Opaque,
            true,
        );
        let core = &mut renderer.core;
        core.rendering_params.path_sample_count = 1;
        core.resources.pipelines = WgpuRendererCore::create_pipelines(
            &core.resources.device,
            &core.resources.bind_group_layouts,
            core.target_format,
            wgpu::CompositeAlphaMode::Opaque,
            1,
            core.dual_source_blending,
            core.uses_texture_instances,
            core.linear_format,
            core.linear_path_format,
        );
        core.resources.invalidate_intermediate_textures();
        check_interleaved_paths(&mut renderer)?;
        assert!(renderer.core.resources.path_msaa_view.is_none());
        Ok(())
    }

    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    fn check_interleaved_paths(renderer: &mut WgpuHeadlessRenderer) -> anyhow::Result<()> {
        const GREEN: [u8; 4] = [0, 255, 0, 255];
        const YELLOW: [u8; 4] = [255, 255, 0, 255];
        let xy = |x: f32, y: f32| gpui::point(gpui::px(x), gpui::px(y));
        let clip_rect = |x: f32, y: f32, w: f32, h: f32| Bounds {
            origin: xy(x, y),
            size: Size { width: gpui::px(w), height: gpui::px(h) },
        };
        let rect = |x: f32, y: f32, w: f32, h: f32, color: Hsla, clip: Bounds<gpui::Pixels>| {
            let mut path = Path::new(xy(x, y));
            path.line_to(xy(x + w, y));
            path.line_to(xy(x + w, y + h));
            path.line_to(xy(x, y + h));
            path.color = color.into();
            path.content_mask = ContentMask { bounds: clip };
            path.scale(1.)
        };

        let mut scene = Scene::default();
        // Preceding quad ensures nonzero path offsets in both storage and texture modes.
        scene.insert_primitive(solid_quad(0., 0., 64., 48., gpui::blue()));

        // Pass 1 (order 1): two paths with differing colors/clips and odd total (3 tris = 9 verts).
        let mut p0 = Path::new(xy(4., 4.));
        p0.line_to(xy(36., 4.));
        p0.line_to(xy(4., 36.));
        p0.color = gpui::red().into();
        p0.content_mask = ContentMask { bounds: clip_rect(4., 4., 22., 18.) };
        scene.insert_primitive(p0.scale(1.));
        scene.insert_primitive(rect(
            34., 4., 26., 18., gpui::rgb(0x00ff00).into(), clip_rect(44., 4., 16., 18.),
        ));

        // Interleaved quad (order 2) overlapping both Pass 1 paths.
        scene.insert_primitive(solid_quad(14., 16., 40., 28., gpui::black()));

        // Pass 2 (order 3): two paths with differing colors/clips and odd total (5 tris = 15 verts).
        let mut p2 = Path::new(xy(18., 24.));
        p2.line_to(xy(38., 24.));
        p2.line_to(xy(40., 34.));
        p2.line_to(xy(34., 42.));
        p2.line_to(xy(18., 42.));
        p2.color = gpui::yellow().into();
        p2.content_mask = ContentMask { bounds: clip_rect(18., 26., 16., 16.) };
        scene.insert_primitive(p2.scale(1.));
        scene.insert_primitive(rect(
            38., 24., 12., 18., gpui::red(), clip_rect(38., 32., 12., 10.),
        ));
        scene.finish();

        let batches: Vec<_> = scene.batches().collect();
        assert!(
            matches!(
                batches.as_slice(),
                [
                    PrimitiveBatch::Quads(q0),
                    PrimitiveBatch::Paths(r0),
                    PrimitiveBatch::Quads(q1),
                    PrimitiveBatch::Paths(r1),
                ] if *q0 == (0..1) && *r0 == (0..2) && *q1 == (1..2) && *r1 == (2..4)
            ),
            "unexpected interleaved path batches: {batches:?}"
        );
        let vert_counts: Vec<usize> = scene.paths.iter().map(|p| p.vertices.len()).collect();
        assert_eq!(vert_counts, [3, 6, 9, 6]);

        let frame = renderer.render_scene_to_image(&scene, device_size(64, 48))?;
        assert_pixel(&frame, 2, 44, BLUE);
        // Pass 1: RED triangle clipped at x=26, GREEN rect clipped at x=44.
        assert_pixel(&frame, 12, 10, RED);
        assert_pixel(&frame, 28, 6, BLUE);
        assert_pixel(&frame, 38, 12, BLUE);
        assert_pixel(&frame, 52, 12, GREEN);
        // Interleaved BLACK quad covers both Pass 1 paths where they overlap.
        assert_pixel(&frame, 18, 19, BLACK);
        assert_pixel(&frame, 48, 19, BLACK);
        // Pass 2: YELLOW 3-tri pentagon clipped at x=34, RED rect clipped at y=32, over BLACK.
        assert_pixel(&frame, 26, 34, YELLOW);
        assert_pixel(&frame, 37, 34, BLACK);
        assert_pixel(&frame, 44, 28, BLACK);
        assert_pixel(&frame, 44, 37, RED);
        Ok(())
    }

    /// One LinearLight regression layer: kind, [x, y, width, height] within its
    /// 16 px cell, straight sRGB color. `N`/`L` are normal/LinearLight quads,
    /// `n`/`l` normal/LinearLight paths.
    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    type LinearLayer = (char, [f32; 4], [f32; 4]);

    /// Cell `i` at x = 16 i. Layers go in layer by layer across cells, so a
    /// later layer always draws after an earlier one in its cell.
    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    fn linear_scene(cells: &[&[LinearLayer]]) -> Scene {
        let mut scene = Scene::default();
        let xy = |x, y| gpui::point(gpui::px(x), gpui::px(y));
        let depth = cells.iter().map(|cell| cell.len()).max().unwrap_or(0);
        for layer in 0..depth {
            for (i, cell) in cells.iter().enumerate() {
                let Some(&(kind, [x, y, w, h], [r, g, b, a])) = cell.get(layer) else { continue };
                let x = x + 16. * i as f32;
                let color = gpui::Rgba { r, g, b, a };
                let background = if matches!(kind, 'L' | 'l') { gpui::linear_light_fill(color) } else { color.into() };
                if kind.is_ascii_uppercase() {
                    let mut quad = solid_quad(x, y, w, h, color.into());
                    quad.background = background;
                    scene.insert_primitive(quad);
                } else {
                    let mut path = Path::new(xy(x, y));
                    path.line_to(xy(x + w, y));
                    path.line_to(xy(x + w, y + h));
                    path.line_to(xy(x, y + h));
                    path.color = background;
                    path.content_mask.bounds = path.bounds;
                    scene.insert_primitive(path.scale(1.));
                }
            }
        }
        scene.finish();
        scene
    }

    /// Renders onto a transparent target, so translucent results stay visible.
    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    fn render_transparent(
        renderer: &mut WgpuHeadlessRenderer,
        scene: &Scene,
        size: Size<DevicePixels>,
    ) -> anyhow::Result<image::RgbaImage> {
        renderer.ensure_render_target(size)?;
        let target = renderer.render_target.as_ref().unwrap();
        let (view, texture) = (target.view.clone(), target.texture.clone());
        renderer.core.render_frame(scene, &view, Some(&texture), size, false, wgpu::Color::TRANSPARENT)?;
        renderer.read_image()
    }

    // --- selection glow: OuterGlow quads, normal and LinearLight --- //

    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    const GLOW_BACKDROP: [u8; 3] = [36, 40, 48];
    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    const GLOW_TINT: [u8; 3] = [0x8e, 0xca, 0xff];

    /// A pane's selection glow over an opaque workspace: the glow quad is the
    /// pane (13..51 x 13..19) grown by its 9 px width, as `paint_selection_glow`.
    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    fn glow_scene(composite: QuadComposite) -> Scene {
        let rgba = |[r, g, b]: [u8; 3], a: f32| gpui::Rgba { r: r as f32 / 255., g: g as f32 / 255., b: b as f32 / 255., a };
        let mut scene = Scene::default();
        let all = solid_quad(0., 0., 64., 32., gpui::black()).bounds;
        scene.push_layer(all);
        scene.insert_primitive(solid_quad(0., 0., 64., 32., rgba(GLOW_BACKDROP, 1.).into()));
        scene.pop_layer();
        scene.push_layer(all);
        let mut glow = solid_quad(4., 4., 56., 24., gpui::black());
        glow.corner_radii = Corners::all(ScaledPixels(10.));
        glow.background = gpui::outer_glow_fill(rgba(GLOW_TINT, 0.85), 9.);
        glow.background.composite = composite;
        scene.insert_primitive(glow);
        scene.pop_layer();
        scene.finish();
        scene
    }

    /// The glow's opacity at a pixel of a normal (sRGB) render, read back from
    /// the channel with the most contrast.
    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    fn glow_alpha(pixel: &image::Rgba<u8>) -> f32 {
        (pixel.0[2] as f32 - GLOW_BACKDROP[2] as f32) / (GLOW_TINT[2] as f32 - GLOW_BACKDROP[2] as f32)
    }

    /// Normal OuterGlow quads keep `fs_quad`'s coverage: linear from the quad's
    /// edge to the pane, nothing inside the pane, blended in sRGB.
    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    #[test]
    fn normal_outer_glow_keeps_its_srgb_falloff() -> anyhow::Result<()> {
        let mut renderer = WgpuHeadlessRenderer::new()?;
        let image = render_transparent(&mut renderer, &glow_scene(QuadComposite::Normal), device_size(64, 32))?;
        // Middle row, straight left side: `inward` is the distance from x = 4.
        for x in 0..20u32 {
            let inward = x as f32 + 0.5 - 4.;
            let coverage = (9. - inward + 0.5).clamp(0., 1.) * (inward / 9.).clamp(0., 1.);
            let alpha = 0.85 * coverage;
            let pixel = image.get_pixel(x, 16);
            for channel in 0..3 {
                let want = GLOW_TINT[channel] as f32 * alpha + GLOW_BACKDROP[channel] as f32 * (1. - alpha);
                let got = pixel.0[channel] as f32;
                assert!((got - want).abs() <= 2., "x {x} channel {channel}: {got} vs {want}");
            }
        }
        assert_eq!(&image.get_pixel(32, 16).0[..3], &GLOW_BACKDROP[..], "no glow inside the pane");
        Ok(())
    }

    /// A LinearLight glow has the normal glow's coverage, blended in linear
    /// light: the same alpha, a brighter mid-band, untouched pixels kept.
    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    #[test]
    fn linear_light_glow_blends_the_same_coverage_in_linear_light() -> anyhow::Result<()> {
        let mut renderer = WgpuHeadlessRenderer::new()?;
        if renderer.core.linear_format.is_none() {
            return Ok(()); // GLES: see linear_light_glow_without_an_srgb_view_blends_like_a_normal_glow.
        }
        let size = device_size(64, 32);
        let normal = render_transparent(&mut renderer, &glow_scene(QuadComposite::Normal), size)?;
        let linear = render_transparent(&mut renderer, &glow_scene(QuadComposite::LinearLight), size)?;
        let decode = |c: f32| if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) };
        let encode = |c: f32| if c <= 0.0031308 { c * 12.92 } else { 1.055 * c.powf(1. / 2.4) - 0.055 };
        let (mut glowing, mut brighter) = (0, 0);
        for (x, y, pixel) in normal.enumerate_pixels() {
            let alpha = glow_alpha(pixel);
            let got = linear.get_pixel(x, y);
            if pixel.0[..3] == GLOW_BACKDROP {
                assert_eq!(got.0[..3], GLOW_BACKDROP, "({x}, {y}) has no glow, so stays untouched");
                continue;
            }
            glowing += 1;
            for channel in 0..3 {
                let light = decode(GLOW_TINT[channel] as f32 / 255.) * alpha
                    + decode(GLOW_BACKDROP[channel] as f32 / 255.) * (1. - alpha);
                let want = encode(light) * 255.;
                let got = got.0[channel] as f32;
                assert!((got - want).abs() <= 3., "({x}, {y}) channel {channel}: {got} vs {want}, alpha {alpha}");
            }
            brighter += usize::from(got.0[2] > pixel.0[2]);
        }
        assert!(glowing > 200, "{glowing} glow pixels");
        assert!(brighter * 2 > glowing, "{brighter} of {glowing} brighter in linear light");
        Ok(())
    }

    /// Without an sRGB view or a copy of the target (a GL surface) a
    /// LinearLight glow falls back to the normal pipeline: identical pixels.
    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    #[test]
    fn linear_light_glow_without_an_srgb_view_or_copy_blends_like_a_normal_glow() -> anyhow::Result<()> {
        let mut renderer = WgpuHeadlessRenderer::new()?;
        let size = device_size(64, 32);
        let normal = render_transparent(&mut renderer, &glow_scene(QuadComposite::Normal), size)?;
        renderer.core.linear_format = None;
        renderer.core.linear_sampled = false;
        let fallback = render_transparent(&mut renderer, &glow_scene(QuadComposite::LinearLight), size)?;
        assert_eq!(fallback, normal);
        Ok(())
    }

    /// Renders through the offscreen frame onto the headless target, as
    /// `draw` does for a surface that cannot blend LinearLight in place.
    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    fn render_offscreen_transparent(
        renderer: &mut WgpuHeadlessRenderer,
        scene: &Scene,
        size: Size<DevicePixels>,
    ) -> anyhow::Result<image::RgbaImage> {
        renderer.ensure_render_target(size)?;
        let view = renderer.render_target.as_ref().unwrap().view.clone();
        renderer.core.render_offscreen(scene, &view, true, size, false, wgpu::Color::TRANSPARENT)?;
        renderer.read_image()
    }

    /// Stripes, an optional BlurredBackdrop panel over the left half, and a
    /// LinearLight quad over the right half, so the frame goes offscreen.
    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    fn backdrop_and_linear_scene(panel: bool) -> Scene {
        let mut scene = Scene::default();
        let all = solid_quad(0., 0., 1024., 64., gpui::black()).bounds;
        scene.push_layer(all);
        scene.insert_primitive(solid_quad(0., 0., 1024., 64., gpui::black()));
        for stripe in 0..16 {
            let shade = if stripe % 3 == 0 { gpui::white() } else { gpui::red() };
            scene.insert_primitive(solid_quad(stripe as f32 * 64., 0., 24., 64., shade));
        }
        scene.pop_layer();
        scene.push_layer(all);
        if panel {
            let mut backdrop = solid_quad(0., 0., 512., 64., gpui::black());
            backdrop.background = gpui::blurred_backdrop_fill(gpui::Rgba { r: 0., g: 0., b: 0., a: 0. }, 1., 12.);
            scene.insert_primitive(backdrop);
        }
        let mut linear = solid_quad(512., 0., 512., 64., gpui::black());
        linear.background = gpui::linear_light_fill(gpui::Rgba { r: 1., g: 1., b: 1., a: 0.5 });
        scene.insert_primitive(linear);
        scene.pop_layer();
        scene.finish();
        scene
    }

    /// LinearLight alone never turns BlurredBackdrop on: an offscreen frame
    /// for an unreadable surface (GLES, WebGL) skips the panel as the
    /// surface would, while a readable surface's frame still blurs.
    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    #[test]
    fn offscreen_frames_keep_the_surfaces_backdrop_readability() -> anyhow::Result<()> {
        let mut renderer = WgpuHeadlessRenderer::new()?;
        renderer.core.linear_format = None;
        let size = device_size(1024, 64);
        renderer.ensure_render_target(size)?;
        let view = renderer.render_target.as_ref().unwrap().view.clone();
        let mut offscreen = |scene: &Scene, backdrops: bool| -> anyhow::Result<image::RgbaImage> {
            renderer.core.render_offscreen(scene, &view, backdrops, size, false, wgpu::Color::TRANSPARENT)?;
            renderer.read_image()
        };
        // An unblurred panel is a clear fill: it leaves the stripes as they are.
        let no_panel = offscreen(&backdrop_and_linear_scene(false), false)?;
        let unreadable = offscreen(&backdrop_and_linear_scene(true), false)?;
        assert!(unreadable == no_panel, "an unreadable surface's offscreen frame blurred the panel");
        let readable = offscreen(&backdrop_and_linear_scene(true), true)?;
        assert!(readable != no_panel, "a readable surface's offscreen frame lost the blur");
        // LinearLight still blends in linear light in both.
        assert_eq!(readable.get_pixel(1000, 32), unreadable.get_pixel(1000, 32));
        Ok(())
    }

    /// Adapters with an sRGB view never build the sampled pipeline; without
    /// one it is built on the first LinearLight run and then reused.
    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    #[test]
    fn the_sampled_pipeline_is_built_on_first_use() -> anyhow::Result<()> {
        let mut renderer = WgpuHeadlessRenderer::new()?;
        let size = device_size(64, 32);
        let scene = glow_scene(QuadComposite::LinearLight);
        render_transparent(&mut renderer, &glow_scene(QuadComposite::Normal), size)?;
        assert!(renderer.core.resources.pipelines.linear_quads_sampled.is_none(), "built at startup");
        if renderer.core.linear_format.is_some() {
            render_transparent(&mut renderer, &scene, size)?;
            assert!(renderer.core.resources.pipelines.linear_quads_sampled.is_none(), "built despite the sRGB view");
        }
        renderer.core.linear_format = None;
        render_transparent(&mut renderer, &scene, size)?;
        assert!(renderer.core.resources.pipelines.linear_quads_sampled.is_some(), "not built for a sampled run");
        Ok(())
    }

    /// The offscreen frame plus its present pass changes no byte: the same
    /// scenes, with and without LinearLight, through the sRGB view (when the
    /// adapter has one) and over copies (forced, as GLES and WebGL).
    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    #[test]
    fn offscreen_frames_match_direct_frames_byte_for_byte() -> anyhow::Result<()> {
        let mut renderer = WgpuHeadlessRenderer::new()?;
        let view_format = renderer.core.linear_format;
        let cells: &[&[LinearLayer]] = &[
            &[('N', FULL, [0., 0., 0., 1.]), ('L', FULL, [1., 1., 1., 0.5]), ('L', FULL, [1., 1., 1., 0.5])],
            &[('N', FULL, [1., 0., 0., 0.25]), ('L', FULL, [0., 1., 0., 0.6])],
            &[('L', FULL, [1., 0.5, 0.25, 0.5])],
            &[('N', FULL, [0.2, 0.4, 0.8, 0.5]), ('N', [2., 2., 12., 12.], [1., 1., 1., 0.5])],
        ];
        let scenes = [
            (glow_scene(QuadComposite::LinearLight), device_size(64, 32)),
            (glow_scene(QuadComposite::Normal), device_size(64, 32)),
            (linear_scene(cells), device_size(16 * cells.len() as i32, 16)),
        ];
        // Without an sRGB view on this adapter both rounds take the copies.
        for format in [view_format, None] {
            renderer.core.linear_format = format;
            for (i, (scene, size)) in scenes.iter().enumerate() {
                let direct = render_transparent(&mut renderer, scene, *size)?;
                let offscreen = render_offscreen_transparent(&mut renderer, scene, *size)?;
                assert!(direct == offscreen, "scene {i}, sRGB view {}: offscreen frame differs", format.is_some());
            }
        }
        renderer.core.linear_format = view_format;
        Ok(())
    }

    /// A GLES or WebGL surface cannot be read, so drawn straight to it a
    /// LinearLight glow blends like a normal one; through the offscreen frame
    /// it blends in linear light, as the sampled fallback on a readable target.
    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    #[test]
    fn unreadable_surfaces_get_linear_light_through_the_offscreen_frame() -> anyhow::Result<()> {
        let mut renderer = WgpuHeadlessRenderer::new()?;
        renderer.core.linear_format = None;
        let size = device_size(64, 32);
        let scene = glow_scene(QuadComposite::LinearLight);
        let normal = render_transparent(&mut renderer, &glow_scene(QuadComposite::Normal), size)?;
        // What `draw` used to do on GLES: no copy source, so Normal blending.
        renderer.ensure_render_target(size)?;
        let view = renderer.render_target.as_ref().unwrap().view.clone();
        renderer.core.render_frame(&scene, &view, None, size, false, wgpu::Color::TRANSPARENT)?;
        assert_eq!(renderer.read_image()?, normal);
        let sampled = render_transparent(&mut renderer, &scene, size)?;
        assert_ne!(sampled, normal, "the glow blends in linear light over copies");
        #[cfg(feature = "render-counts")]
        take_render_counts();
        renderer.core.render_offscreen(&scene, &view, true, size, false, wgpu::Color::TRANSPARENT)?;
        #[cfg(feature = "render-counts")]
        assert_eq!(take_render_counts()[0], 1, "submit the frame and presentation together");
        assert!(renderer.core.resources.captures.commands.borrow().is_empty());
        assert_eq!(renderer.read_image()?, sampled);
        assert!(renderer.core.resources.offscreen.is_some());
        assert!(renderer.core.resources.linear_copy.is_some());
        renderer.core.resources.trim();
        assert!(renderer.core.resources.offscreen.is_none());
        assert!(renderer.core.resources.linear_copy.is_none());
        assert_eq!(render_offscreen_transparent(&mut renderer, &scene, size)?, sampled);
        Ok(())
    }

    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    #[test]
    fn sampled_linear_copy_survives_alternating_layer_sizes() -> anyhow::Result<()> {
        let mut renderer = WgpuHeadlessRenderer::new()?;
        renderer.core.linear_format = None;
        let scene = glow_scene(QuadComposite::LinearLight);
        let small = device_size(48, 24);
        let large = device_size(96, 64);
        let layer = render_transparent(&mut renderer, &scene, small)?;
        let frame = render_transparent(&mut renderer, &scene, large)?;
        let scratch = renderer.core.resources.linear_copy.as_ref().unwrap().0.clone();
        for (size, expected) in [(small, layer), (large, frame)] {
            assert_eq!(render_transparent(&mut renderer, &scene, size)?, expected);
            assert_eq!(renderer.core.resources.linear_copy.as_ref().unwrap().0, scratch);
        }
        Ok(())
    }

    /// Forced on any adapter (Metal included): no sRGB view, as on GLES and
    /// WebGL, so LinearLight quads blend over copies of the target. The
    /// glow matches the sRGB view's within rounding, untouched pixels exactly.
    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    #[test]
    fn linear_light_glow_over_a_copy_matches_the_srgb_view() -> anyhow::Result<()> {
        let mut renderer = WgpuHeadlessRenderer::new()?;
        if renderer.core.linear_format.is_none() {
            return Ok(()); // No sRGB view to compare with; the quad test still runs.
        }
        let size = device_size(64, 32);
        let view = render_transparent(&mut renderer, &glow_scene(QuadComposite::LinearLight), size)?;
        renderer.core.linear_format = None;
        let copy = render_transparent(&mut renderer, &glow_scene(QuadComposite::LinearLight), size)?;
        for (x, y, pixel) in view.enumerate_pixels() {
            let got = copy.get_pixel(x, y);
            let off = pixel.0.iter().zip(got.0).map(|(a, b)| a.abs_diff(b)).max().unwrap_or(0);
            assert!(off <= 1, "({x}, {y}): copy {got:?} vs view {pixel:?}");
        }
        Ok(())
    }

    /// Overlapping LinearLight quads on a sampleable target without an sRGB
    /// view batch into one sRGB bridge (constant passes, zero copies), match
    /// the sRGB view within rounding, and restore scissor for later draws.
    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    #[test]
    fn linear_bridge_overlapping_quads_match_srgb_view_and_restore_scissor() -> anyhow::Result<()> {
        let mut renderer = WgpuHeadlessRenderer::new()?;
        if renderer.core.linear_bridge_format.is_none() {
            return Ok(());
        }
        let size = device_size(128, 64);
        let mut scene = Scene::default();
        let all = solid_quad(0., 0., 128., 64., gpui::black()).bounds;
        scene.push_layer(all);
        scene.insert_primitive(solid_quad(0., 0., 128., 64., gpui::Rgba { r: 0.12, g: 0.16, b: 0.24, a: 1. }.into()));
        for i in 0..12usize {
            let mut quad = solid_quad(8. + i as f32 * 3., 6. + (i % 4) as f32 * 5., 28., 24., gpui::black());
            quad.corner_radii = Corners::all(ScaledPixels(4.));
            quad.background = gpui::linear_light_fill(gpui::Rgba {
                r: 0.95 - (i % 3) as f32 * 0.25, g: 0.35 + (i % 4) as f32 * 0.15, b: 0.25 + (i % 5) as f32 * 0.14, a: 0.30,
            });
            scene.insert_primitive(quad);
        }
        // Normal quad AFTER the bridge, strictly OUTSIDE the bridged region.
        scene.insert_primitive(solid_quad(92., 16., 24., 32., gpui::red()));
        scene.pop_layer();
        scene.finish();

        let reference = renderer.core.linear_format.is_some()
            .then(|| render_offscreen_transparent(&mut renderer, &scene, size)).transpose()?;
        renderer.core.resources.offscreen = None;
        renderer.core.linear_format = None;
        #[cfg(feature = "render-counts")]
        let _ = take_pass_counts();
        let bridged = render_offscreen_transparent(&mut renderer, &scene, size)?;
        #[cfg(feature = "render-counts")]
        {
            let [passes, linear_passes, ..] = take_pass_counts();
            assert_eq!((passes, linear_passes), (4, 1), "main + srgb bridge + encode + present");
        }
        assert!(renderer.core.resources.linear_bridge.is_some());
        assert!(renderer.core.resources.linear_copy.is_none());
        assert_pixel(&bridged, 104, 32, [255, 0, 0, 255]); // post-bridge scissor restored
        assert_pixel(&bridged, 2, 2, [31, 41, 61, 255]); // untouched exterior pixel
        assert_pixel(&bridged, 66, 8, [31, 41, 61, 255]); // uncovered pixel inside bridged union rect
        if let Some(reference) = reference {
            for (x, y, pixel) in reference.enumerate_pixels() {
                let got = bridged.get_pixel(x, y);
                let off = pixel.0.iter().zip(got.0).map(|(a, b)| a.abs_diff(b)).max().unwrap_or(0);
                assert!(off <= 1, "({x}, {y}): bridge {got:?} vs view {pixel:?}");
            }
        }
        Ok(())
    }

    /// Sampleable target WITHOUT `COPY_SRC` bridges cleanly without panicking;
    /// 3+ overlapping quads also preserve non-zero `content_origin`, grow-only
    /// scratch reuse across alternating sizes, and `trim()` recovery.
    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    #[test]
    fn linear_bridge_handles_no_copy_src_origin_and_resize() -> anyhow::Result<()> {
        let mut renderer = WgpuHeadlessRenderer::new()?;
        if renderer.core.linear_bridge_format.is_none() {
            return Ok(());
        }
        let view_format = renderer.core.linear_format;
        let glow = glow_scene(QuadComposite::LinearLight);
        let glow_size = device_size(64, 32);
        let view_glow = view_format.is_some()
            .then(|| render_offscreen_transparent(&mut renderer, &glow, glow_size)).transpose()?;

        // 1. Target with RENDER_ATTACHMENT | TEXTURE_BINDING only (NO COPY_SRC).
        renderer.core.resources.offscreen = None;
        renderer.core.linear_format = None;
        let no_copy = renderer.core.resources.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("no_copy_src_target"),
            size: wgpu::Extent3d { width: 64, height: 32, depth_or_array_layers: 1 },
            mip_level_count: 1, sample_count: 1, dimension: wgpu::TextureDimension::D2,
            format: renderer.core.target_format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let no_copy_view = no_copy.create_view(&wgpu::TextureViewDescriptor::default());
        renderer.core.render_frame(&glow, &no_copy_view, Some(&no_copy), glow_size, false, wgpu::Color::TRANSPARENT)?;
        assert!(renderer.core.resources.linear_bridge.is_some());
        assert!(renderer.core.resources.linear_copy.is_none());
        renderer.ensure_render_target(glow_size)?;
        let binding = renderer.core.create_texture_bind_group("no_copy_read", &no_copy_view);
        let present = offscreen::Present::new(
            &renderer.core.resources.device, renderer.core.target_format, &renderer.core.resources.bind_group_layouts.texture,
        );
        let mut encoder = renderer.core.resources.device.create_command_encoder(&Default::default());
        present.draw(&mut encoder, &binding, &renderer.render_target.as_ref().unwrap().view);
        renderer.core.resources.captures.submit(&renderer.core.resources.queue, Some(encoder.finish()));
        let bridged_glow = renderer.read_image()?;
        if let Some(view_glow) = view_glow {
            for (x, y, pixel) in view_glow.enumerate_pixels() {
                let got = bridged_glow.get_pixel(x, y);
                let off = pixel.0.iter().zip(got.0).map(|(a, b)| a.abs_diff(b)).max().unwrap_or(0);
                assert!(off <= 1, "no-COPY_SRC ({x}, {y}): {got:?} vs {pixel:?}");
            }
        }

        // 2. Three overlapping clipped quads with non-zero content_origin + alternating sizes + trim().
        let mut overlap = Scene::default();
        let all = solid_quad(0., 0., 64., 48., gpui::black()).bounds;
        overlap.push_layer(all);
        overlap.insert_primitive(solid_quad(0., 0., 64., 48., gpui::black()));
        for (x, y, color) in [
            (6.25, 4.25, gpui::Rgba { r: 1., g: 0.5, b: 0.25, a: 0.45 }),
            (12.0, 8.0, gpui::Rgba { r: 0.2, g: 0.8, b: 1.0, a: 0.35 }),
            (18.0, 12.0, gpui::Rgba { r: 0.8, g: 0.3, b: 0.9, a: 0.35 }),
        ] {
            let mut q = solid_quad(x, y, 28., 22., gpui::black());
            q.corner_radii = Corners::all(ScaledPixels(4.));
            q.border_widths = Edges::all(ScaledPixels(2.));
            q.border_color = gpui::Rgba { r: 1., g: 1., b: 1., a: 0.5 }.into();
            q.background = gpui::linear_light_fill(color);
            q.content_mask = ContentMask { bounds: solid_quad(8.25, 6.75, 28.5, 22.5, gpui::black()).bounds };
            overlap.insert_primitive(q);
        }
        overlap.pop_layer();
        overlap.finish();

        renderer.core.content_origin = [8, 4];
        let origin_size = device_size(80, 60);
        let bridged_origin = render_offscreen_transparent(&mut renderer, &overlap, origin_size)?;
        if view_format.is_some() {
            // Drop the view_formats=[] offscreen frame before restoring linear_format.
            renderer.core.resources.offscreen = None;
            renderer.core.linear_format = view_format;
            let view_origin = render_offscreen_transparent(&mut renderer, &overlap, origin_size)?;
            for (x, y, pixel) in view_origin.enumerate_pixels() {
                let got = bridged_origin.get_pixel(x, y);
                let off = pixel.0.iter().zip(got.0).map(|(a, b)| a.abs_diff(b)).max().unwrap_or(0);
                assert!(off <= 1, "origin ({x}, {y}): {got:?} vs {pixel:?}");
            }
        }
        renderer.core.content_origin = [0, 0];
        renderer.core.resources.offscreen = None;
        renderer.core.linear_format = None;

        let (small, large) = (device_size(48, 24), device_size(96, 64));
        let first_small = render_offscreen_transparent(&mut renderer, &overlap, small)?;
        let first_large = render_offscreen_transparent(&mut renderer, &overlap, large)?;
        let scratch = renderer.core.resources.linear_bridge.as_ref().and_then(|b| b.scratch_texture()).unwrap().clone();
        for (size, expected) in [(small, first_small), (large, first_large.clone())] {
            assert_eq!(render_offscreen_transparent(&mut renderer, &overlap, size)?, expected);
            assert_eq!(renderer.core.resources.linear_bridge.as_ref().and_then(|b| b.scratch_texture()), Some(&scratch));
        }
        renderer.core.resources.trim();
        assert!(renderer.core.resources.linear_bridge.as_ref().and_then(|b| b.scratch_texture()).is_none());
        assert_eq!(render_offscreen_transparent(&mut renderer, &overlap, large)?, first_large);
        Ok(())
    }

    /// Growing the bridge scratch while a deferred layer command still
    /// references the smaller scratch must not destroy it before submission.
    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    #[test]
    fn linear_bridge_deferred_growth_keeps_in_flight_scratch_alive() -> anyhow::Result<()> {
        let mut renderer = WgpuHeadlessRenderer::new()?;
        if renderer.core.linear_bridge_format.is_none() {
            return Ok(());
        }
        renderer.core.resources.offscreen = None;
        renderer.core.linear_format = None;

        let stacked = |w: f32, h: f32| {
            let mut scene = Scene::default();
            let all = solid_quad(0., 0., w, h, gpui::black()).bounds;
            scene.push_layer(all);
            scene.insert_primitive(solid_quad(0., 0., w, h, gpui::black()));
            for _ in 0..3 {
                let mut q = solid_quad(0., 0., w, h, gpui::black());
                q.background = gpui::linear_light_fill(gpui::Rgba { r: 1., g: 1., b: 1., a: 0.5 });
                scene.insert_primitive(q);
            }
            scene.pop_layer();
            scene.finish();
            scene
        };

        let small_tex = renderer.core.resources.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("deferred_bridge_layer"),
            size: wgpu::Extent3d { width: 16, height: 16, depth_or_array_layers: 1 },
            mip_level_count: 1, sample_count: 1, dimension: wgpu::TextureDimension::D2,
            format: renderer.core.target_format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let small_view = small_tex.create_view(&wgpu::TextureViewDescriptor::default());
        renderer.core.render_pass(
            &stacked(16., 16.), &small_view, Some(&small_tex), device_size(16, 16), false, wgpu::Color::TRANSPARENT, true,
        )?;
        assert_eq!(renderer.core.resources.captures.commands.borrow().len(), 1, "small layer deferred");

        // Larger frame grows scratch 16x16 -> 64x64 while the deferred layer
        // command is still queued, then submits both together.
        let large_img = render_offscreen_transparent(&mut renderer, &stacked(64., 64.), device_size(64, 64))?;
        let small_img = renderer.core.resources.read_rgba(&small_tex)?;
        renderer.check_gpu_errors()?;
        assert_pixel(&small_img, 8, 8, [241, 241, 241, 255]);
        assert_pixel(&large_img, 32, 32, [241, 241, 241, 255]);
        Ok(())
    }

    /// Non-sampleable targets, 2-part overlaps (below `MIN_OVERLAP_PARTS`),
    /// and mutually disjoint multi-step runs (`grouping_layered`) keep the
    /// sampled copy path so grouped and ungrouped draws stay byte-for-byte identical.
    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    #[test]
    fn linear_bridge_keeps_sampled_path_for_nonsampleable_two_part_and_disjoint_grouped_runs() -> anyhow::Result<()> {
        let mut renderer = WgpuHeadlessRenderer::new()?;
        renderer.core.resources.offscreen = None;
        renderer.core.linear_format = None;

        // 1. Non-sampleable target with 3 overlapping quads falls back to copy.
        let mut triple = Scene::default();
        let all = solid_quad(0., 0., 16., 16., gpui::black()).bounds;
        triple.push_layer(all);
        triple.insert_primitive(solid_quad(0., 0., 16., 16., gpui::black()));
        for _ in 0..3 {
            let mut q = solid_quad(0., 0., 16., 16., gpui::black());
            q.background = gpui::linear_light_fill(gpui::Rgba { r: 1., g: 1., b: 1., a: 0.5 });
            triple.insert_primitive(q);
        }
        triple.pop_layer();
        triple.finish();
        let direct = render_transparent(&mut renderer, &triple, device_size(16, 16))?;
        assert_pixel(&direct, 8, 8, [241, 241, 241, 255]);
        assert!(renderer.core.resources.linear_bridge.is_none());
        assert!(renderer.core.resources.linear_copy.is_some());

        // 2. Sampleable offscreen frame with 2 overlapping quads stays on sampled copy.
        let mut pair = Scene::default();
        pair.push_layer(all);
        pair.insert_primitive(solid_quad(0., 0., 16., 16., gpui::black()));
        for _ in 0..2 {
            let mut q = solid_quad(0., 0., 16., 16., gpui::black());
            q.background = gpui::linear_light_fill(gpui::Rgba { r: 1., g: 1., b: 1., a: 0.5 });
            pair.insert_primitive(q);
        }
        pair.pop_layer();
        pair.finish();
        let two_part = render_offscreen_transparent(&mut renderer, &pair, device_size(16, 16))?;
        assert_pixel(&two_part, 8, 8, [225, 225, 225, 255]);
        assert!(renderer.core.resources.linear_bridge.is_none(), "2-part run stays on sampled copy");

        // 3. Mutually disjoint grouped multi-step runs stay byte-for-byte identical.
        let scene = layered_linear_scene(4, 12.);
        let size = device_size(128, 16);
        renderer.core.linear_grouping = false;
        let ungrouped = render_offscreen_transparent(&mut renderer, &scene, size)?;
        renderer.core.linear_grouping = true;
        let grouped = render_offscreen_transparent(&mut renderer, &scene, size)?;
        assert_eq!(grouped, ungrouped, "disjoint grouped runs must match ungrouped byte-for-byte");
        assert!(renderer.core.resources.linear_bridge.is_none(), "mutually disjoint steps must not bridge");
        Ok(())
    }

    // --- panel backdrop blur: mip chains: a 1D model of both Graffitty chains
    // (4.8 texture_storage.cpp `render_target_copy_to_back_buffer`) read
    // trilinearly at `log2(radius)`.

    /// Edge spread (sigma, px) of a BlurredBackdrop over a hard vertical edge
    /// at x = 512 in a 1024 x 32 target, with `kernel`'s mip chain.
    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    fn backdrop_edge_sigma(
        renderer: &mut WgpuHeadlessRenderer,
        kernel: crate::wgpu_backdrop::MipKernel,
        radius: f32,
    ) -> anyhow::Result<f32> {
        let core = &mut renderer.core;
        core.resources.backdrop = Some(crate::wgpu_backdrop::Backdrop::with_kernel(
            &core.resources.device,
            core.target_format,
            &core.resources.bind_group_layouts.texture,
            kernel,
        ));
        let mut scene = Scene::default();
        let all = solid_quad(0., 0., 1024., 32., gpui::black()).bounds;
        for (x, color) in [(0., gpui::white()), (512., gpui::black())] {
            scene.push_layer(all);
            scene.insert_primitive(solid_quad(x, 0., 512., 32., color));
            scene.pop_layer();
        }
        scene.push_layer(all);
        let mut panel = solid_quad(0., 0., 1024., 32., gpui::black());
        panel.background = gpui::blurred_backdrop_fill(gpui::Rgba { r: 0., g: 0., b: 0., a: 0. }, 1., radius);
        scene.insert_primitive(panel);
        scene.pop_layer();
        scene.finish();
        let image = render_transparent(renderer, &scene, device_size(1024, 32))?;
        assert_eq!(renderer.core.resources.backdrop.as_ref().map(|b| b.kernel), Some(kernel), "backdrop kept");
        let row: Vec<f32> = (0..1024).map(|x| image.get_pixel(x, 16).0[1] as f32).collect();
        let fall: Vec<f32> = row.windows(2).map(|pair| pair[0] - pair[1]).collect();
        let total: f32 = fall.iter().sum();
        assert!(total > 250., "edge kept its contrast: {total}");
        let at = |i: usize| i as f32 + 0.5;
        let mean = fall.iter().enumerate().map(|(i, d)| at(i) * d).sum::<f32>() / total;
        let variance = fall.iter().enumerate().map(|(i, d)| (at(i) - mean).powi(2) * d).sum::<f32>() / total;
        Ok(variance.sqrt())
    }

    /// Graffitty Mobile (Android/iOS) and Forward+ (desktop) blur the same
    /// `log2(radius)` read by different amounts; each chain must match its own.
    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    #[test]
    fn backdrop_mips_spread_edges_like_references_renderers() -> anyhow::Result<()> {
        use crate::wgpu_backdrop::MipKernel;
        assert_eq!(MipKernel::TARGET, MipKernel::Forward, "desktop follows Forward+");
        let mut renderer = WgpuHeadlessRenderer::new()?;
        for (kernel, radius, model) in [
            (MipKernel::Raster, 12., 11.48),
            (MipKernel::Raster, 24., 22.99),
            (MipKernel::Forward, 12., 26.05),
            (MipKernel::Forward, 24., 52.21),
        ] {
            let sigma = backdrop_edge_sigma(&mut renderer, kernel, radius)?;
            assert!((sigma / model - 1.).abs() < 0.06, "{kernel:?} radius {radius}: sigma {sigma}, reference model {model}");
        }
        Ok(())
    }

    /// Backdrop panels at radius 12 then 32 (lod exactly 5) over stripes.
    /// `offscreen` adds a radius-4096 panel past the right edge: it draws
    /// nothing but makes the frame rebuild every mip.
    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    fn capped_backdrop_scene(offscreen: bool) -> Scene {
        let mut scene = Scene::default();
        let all = solid_quad(0., 0., 1024., 64., gpui::black()).bounds;
        scene.push_layer(all);
        scene.insert_primitive(solid_quad(0., 0., 1024., 64., gpui::black()));
        for stripe in 0..16 {
            let shade = if stripe % 3 == 0 { gpui::white() } else { gpui::red() };
            scene.insert_primitive(solid_quad(stripe as f32 * 64., 0., 24., 64., shade));
        }
        scene.pop_layer();
        let clear = gpui::Rgba { r: 0., g: 0., b: 0., a: 0. };
        let mut panels = vec![(0., 12.), (512., 32.)];
        if offscreen {
            panels.push((2048., 4096.));
        }
        scene.push_layer(all);
        for (x, radius) in panels {
            let mut panel = solid_quad(x, 0., 512., 64., gpui::black());
            panel.background = gpui::blurred_backdrop_fill(clear, 1., radius);
            scene.insert_primitive(panel);
        }
        scene.pop_layer();
        scene.finish();
        scene
    }

    /// A frame rebuilds only the mips its largest backdrop radius reads
    /// (`levels_for_radius`), not just the first panel's. Deeper levels keep
    /// a white frame's mips and must not change a pixel.
    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    #[test]
    fn capped_backdrop_mips_match_the_full_chain() -> anyhow::Result<()> {
        use crate::wgpu_backdrop::levels_for_radius;
        assert_eq!((levels_for_radius(12.), levels_for_radius(32.)), (5, 6));
        let size = device_size(1024, 64);
        let mut renderer = WgpuHeadlessRenderer::new()?;
        let full = render_transparent(&mut renderer, &capped_backdrop_scene(true), size)?;

        let mut white = Scene::default();
        let all = solid_quad(0., 0., 1024., 64., gpui::white()).bounds;
        white.push_layer(all);
        white.insert_primitive(solid_quad(0., 0., 1024., 64., gpui::white()));
        white.pop_layer();
        white.push_layer(all);
        let mut panel = solid_quad(0., 0., 1024., 64., gpui::black());
        panel.background = gpui::blurred_backdrop_fill(gpui::Rgba { r: 0., g: 0., b: 0., a: 0. }, 1., 4096.);
        white.insert_primitive(panel);
        white.pop_layer();
        white.finish();
        let mut stale = WgpuHeadlessRenderer::new()?;
        render_transparent(&mut stale, &white, size)?;
        let capped = render_transparent(&mut stale, &capped_backdrop_scene(false), size)?;

        let differing = full.pixels().zip(capped.pixels()).filter(|(a, b)| a != b).count();
        assert_eq!(differing, 0, "capped mips changed {differing} pixels");
        Ok(())
    }

    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    const FULL: [f32; 4] = [0., 0., 16., 16.];

    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    #[test]
    fn linear_light_quads_blend_in_linear_light_in_draw_order() -> anyhow::Result<()> {
        let mut renderer = WgpuHeadlessRenderer::new()?;
        if renderer.core.linear_format.is_none() {
            return Ok(()); // Covered by the copy test below.
        }
        assert_linear_light_quads(&mut renderer)
    }

    /// The same quads without an sRGB view (forced, as GLES and WebGL):
    /// overlapping LinearLight quads of one run take a copy each.
    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    #[test]
    fn linear_light_quads_without_an_srgb_view_blend_over_copies() -> anyhow::Result<()> {
        let mut renderer = WgpuHeadlessRenderer::new()?;
        renderer.core.linear_format = None;
        assert_linear_light_quads(&mut renderer)?;
        assert_linear_light_corners(&mut renderer)
    }

    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    fn assert_linear_light_quads(renderer: &mut WgpuHeadlessRenderer) -> anyhow::Result<()> {
        let cells: &[(&[LinearLayer], [u8; 4])] = &[
            (&[('N', FULL, [0., 0., 0., 1.]), ('L', FULL, [1., 1., 1., 0.5])], [188, 188, 188, 255]),
            (&[('N', FULL, [0.2, 0.4, 0.8, 1.]), ('L', FULL, [1., 0.5, 0., 0.3])], [154, 110, 174, 255]),
            // Translucent and clear destinations: Metal's alpha and color.
            (&[('N', FULL, [1., 0., 0., 0.25]), ('L', FULL, [0., 1., 0., 0.6])], [39, 203, 0, 179]),
            (&[('L', FULL, [1., 0.5, 0.25, 0.5])], [188, 92, 44, 128]),
            // Consecutive LinearLight quads, and LinearLight around a normal quad.
            (&[('N', FULL, [0., 0., 0., 1.]), ('L', FULL, [1., 1., 1., 0.5]), ('L', FULL, [1., 1., 1., 0.5])], [225, 225, 225, 255]),
            (
                &[('N', FULL, [0.1, 0.1, 0.1, 1.]), ('L', FULL, [1., 1., 1., 0.4]), ('N', FULL, [1., 0., 0., 0.5]), ('L', FULL, [0., 0., 1., 0.6])],
                [141, 54, 209, 255],
            ),
            // Controls: normal quads keep sRGB blending; opaque LinearLight replaces.
            (&[('N', FULL, [0., 0., 0., 1.]), ('N', FULL, [1., 1., 1., 0.5])], [128, 128, 128, 255]),
            (&[('N', FULL, [0.2, 0.2, 0.2, 1.]), ('L', FULL, [0.9, 0.3, 0.1, 1.])], [230, 76, 26, 255]),
        ];
        let layers: Vec<&[LinearLayer]> = cells.iter().map(|(layers, _)| *layers).collect();
        let image = render_transparent(renderer, &linear_scene(&layers), device_size(16 * cells.len() as i32, 16))?;
        for (i, (_, expected)) in cells.iter().enumerate() {
            assert_pixel(&image, 16 * i as u32 + 8, 8, *expected);
        }
        Ok(())
    }

    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    #[test]
    fn linear_light_quads_keep_rounded_corners_and_borders() -> anyhow::Result<()> {
        let mut renderer = WgpuHeadlessRenderer::new()?;
        if renderer.core.linear_format.is_none() {
            return Ok(());
        }
        assert_linear_light_corners(&mut renderer)
    }

    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    fn assert_linear_light_corners(renderer: &mut WgpuHeadlessRenderer) -> anyhow::Result<()> {
        let mut scene = Scene::default();
        scene.insert_primitive(solid_quad(0., 0., 16., 16., gpui::Rgba { r: 0.1, g: 0.2, b: 0.3, a: 1. }.into()));
        let mut quad = solid_quad(2., 2., 12., 12., gpui::black());
        quad.background = gpui::linear_light_fill(gpui::Rgba { r: 1., g: 0.5, b: 0., a: 0.4 });
        quad.corner_radii = Corners::all(5.0.into());
        quad.border_widths = Edges::all(3.0.into());
        quad.border_color = gpui::Rgba { r: 0., g: 0.8, b: 1., a: 0.7 }.into();
        scene.insert_primitive(quad);
        scene.finish();
        let image = render_transparent(renderer, &scene, device_size(16, 16))?;
        assert_pixel(&image, 8, 8, [171, 91, 59, 255]); // fill
        assert_pixel(&image, 3, 8, [98, 180, 220, 255]); // border over fill
        // Outside the rounded corner the destination keeps its exact bytes.
        assert_eq!(image.get_pixel(2, 2), image.get_pixel(0, 0));
        Ok(())
    }

    /// LinearLight paths: over opaque, translucent and clear targets; two
    /// overlapping paths of one run; normal/LinearLight/normal path order;
    /// and a normal-path control.
    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    fn assert_linear_light_paths(renderer: &mut WgpuHeadlessRenderer) -> anyhow::Result<()> {
        let inner = [2., 2., 12., 12.];
        let cells: &[&[LinearLayer]] = &[
            &[('N', FULL, [0., 0., 0., 1.]), ('l', inner, [1., 1., 1., 0.5])],
            &[('N', FULL, [0.2, 0.4, 0.8, 0.5]), ('l', inner, [1., 0.5, 0., 0.5])],
            &[('l', inner, [0., 1., 0.5, 0.6])],
            &[('N', FULL, [0., 0., 0., 1.]), ('l', [0., 4., 10., 8.], [1., 1., 1., 0.4]), ('l', [6., 4., 10., 8.], [1., 1., 1., 0.4])],
            &[('N', FULL, [0.3, 0.3, 0.3, 1.]), ('n', inner, [1., 0., 0., 0.5]), ('l', inner, [1., 1., 1., 0.5]), ('n', inner, [0., 0., 1., 0.5])],
            &[('N', FULL, [0., 0., 0., 1.]), ('n', inner, [1., 1., 1., 0.5])],
        ];
        let image = render_transparent(renderer, &linear_scene(cells), device_size(16 * cells.len() as i32, 16))?;
        assert_pixel(&image, 8, 8, [188, 188, 188, 255]);
        assert_pixel(&image, 24, 8, [188, 99, 73, 192]);
        assert_pixel(&image, 40, 8, [0, 203, 100, 153]);
        assert_pixel(&image, 51, 8, [170, 170, 170, 255]); // one path
        assert_pixel(&image, 56, 8, [210, 210, 210, 255]); // both, blended in linear light
        assert_pixel(&image, 61, 8, [170, 170, 170, 255]);
        assert_pixel(&image, 72, 8, [108, 94, 222, 255]);
        assert_pixel(&image, 88, 8, [128, 128, 128, 255]);
        // Untouched pixels of a LinearLight path's sprite keep their bytes.
        assert_eq!(image.get_pixel(1, 1), image.get_pixel(0, 0));
        Ok(())
    }

    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    #[test]
    fn linear_light_paths_blend_in_linear_light_in_draw_order() -> anyhow::Result<()> {
        let mut renderer = WgpuHeadlessRenderer::new()?;
        if renderer.core.linear_format.is_none() || renderer.core.linear_path_format.is_none() {
            return Ok(()); // No sRGB view or multisampled sRGB: see the copy tests.
        }
        assert_linear_light_paths(&mut renderer)
    }

    /// The same paths without an sRGB view (forced, as GLES and WebGL): an
    /// sRGB intermediate of their own, composited over copies of the target.
    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    #[test]
    fn linear_light_paths_without_an_srgb_view_blend_over_copies() -> anyhow::Result<()> {
        let mut renderer = WgpuHeadlessRenderer::new()?;
        if renderer.core.linear_path_format.is_none() {
            return Ok(()); // No multisampled sRGB: normal paths.
        }
        renderer.core.linear_format = None;
        assert_linear_light_paths(&mut renderer)?;
        let resources = &renderer.core.resources;
        assert!(resources.path_intermediate_srgb.is_some() && resources.linear_copy.is_some());
        Ok(())
    }

    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    #[test]
    fn trim_releases_draw_lists_and_repaints() -> anyhow::Result<()> {
        let mut renderer = WgpuHeadlessRenderer::new()?;
        let scene = linear_scene(&[&[('N', FULL, [0.2, 0.4, 0.8, 1.])]]);
        let size = device_size(16, 16);
        let before = render_transparent(&mut renderer, &scene, size)?;
        let core = &mut renderer.core;
        assert!(core.frame_batches.capacity() > 0);
        core.linear_parts.0.reserve(32);
        core.linear_parts.1.reserve(32);
        core.trim_caches();
        assert_eq!(core.frame_batches.capacity(), 0);
        assert_eq!(core.frame_steps.capacity(), 0);
        assert_eq!(core.linear_parts.0.capacity(), 0);
        assert_eq!(core.linear_parts.1.capacity(), 0);
        assert_eq!(render_transparent(&mut renderer, &scene, size)?, before);
        Ok(())
    }

    /// Over copies (GLES), a frame of LinearLight paths only makes the sRGB
    /// targets: no normal intermediate or multisample target (about 20
    /// bytes a pixel at 4x). Normal paths make theirs on first use; a new
    /// size and `trim` release both kinds.
    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    #[test]
    fn linear_light_paths_over_copies_make_no_normal_path_targets() -> anyhow::Result<()> {
        let mut renderer = WgpuHeadlessRenderer::new()?;
        if renderer.core.linear_path_format.is_none() {
            return Ok(());
        }
        renderer.core.linear_format = None;
        let scene = |kinds: &[char]| {
            let layers: Vec<LinearLayer> =
                kinds.iter().map(|&kind| (kind, [2., 2., 12., 12.], [1., 0.5, 0., 0.5])).collect();
            let cells: [&[LinearLayer]; 2] = [&[('N', FULL, [0.2, 0.4, 0.8, 1.])], &layers];
            linear_scene(&cells)
        };
        let targets = |renderer: &WgpuHeadlessRenderer| {
            let resources = &renderer.core.resources;
            let size = |texture: Option<&wgpu::Texture>| texture.map(|texture| (texture.width(), texture.height()));
            (size(resources.path_intermediate_texture.as_ref()), size(resources.path_intermediate_srgb.as_ref()))
        };
        render_transparent(&mut renderer, &scene(&['l', 'l']), device_size(32, 16))?;
        assert_eq!(targets(&renderer), (None, Some((32, 16))));
        assert!(renderer.core.resources.path_msaa_texture.is_none());
        render_transparent(&mut renderer, &scene(&['l', 'n']), device_size(32, 16))?;
        assert_eq!(targets(&renderer), (Some((32, 16)), Some((32, 16))));
        // A new size drops both kinds; only what the frame needs comes back.
        render_transparent(&mut renderer, &scene(&['l']), device_size(48, 16))?;
        assert_eq!(targets(&renderer), (None, Some((48, 16))));
        renderer.core.resources.trim();
        assert_eq!(targets(&renderer), (None, None));
        assert!(renderer.core.resources.path_size.is_none() && renderer.core.resources.path_msaa_linear.is_none());
        Ok(())
    }

    /// With an sRGB view, LinearLight paths still render through a view of
    /// the normal intermediate: no texture of their own.
    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    #[test]
    fn linear_light_paths_through_the_srgb_view_share_the_normal_intermediate() -> anyhow::Result<()> {
        let mut renderer = WgpuHeadlessRenderer::new()?;
        if renderer.core.linear_format.is_none() || renderer.core.linear_path_format.is_none() {
            return Ok(());
        }
        let layers: &[LinearLayer] = &[('l', [2., 2., 12., 12.], [1., 0.5, 0., 0.5])];
        render_transparent(&mut renderer, &linear_scene(&[layers]), device_size(16, 16))?;
        let resources = &renderer.core.resources;
        assert!(resources.path_intermediate_texture.is_some() && resources.path_intermediate_linear.is_some());
        assert!(resources.path_intermediate_srgb.is_none());
        let multisampled = renderer.core.rendering_params.path_sample_count > 1;
        assert_eq!(resources.path_msaa_linear.is_some(), multisampled);
        assert!(resources.path_msaa_texture.is_none() && resources.path_msaa_view.is_none());

        // The resolved texture already exists when the first normal path arrives.
        let normal: &[LinearLayer] = &[('n', [2., 2., 12., 12.], [1., 0.5, 0., 0.5])];
        render_transparent(&mut renderer, &linear_scene(&[normal]), device_size(16, 16))?;
        let resources = &renderer.core.resources;
        assert_eq!(resources.path_msaa_texture.is_some(), multisampled);
        assert_eq!(resources.path_msaa_view.is_some(), multisampled);
        Ok(())
    }

    /// Layered paths share an order, so each has a sprite that composites
    /// the whole intermediate under it; overlapping sprites take a copy each.
    /// Over copies, the result matches the sRGB view's within rounding.
    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    #[test]
    fn layered_linear_light_paths_over_copies_match_the_srgb_view() -> anyhow::Result<()> {
        let mut renderer = WgpuHeadlessRenderer::new()?;
        if renderer.core.linear_format.is_none() || renderer.core.linear_path_format.is_none() {
            return Ok(()); // Nothing to compare with.
        }
        let xy = |x, y| gpui::point(gpui::px(x), gpui::px(y));
        let mut scene = Scene::default();
        scene.insert_primitive(solid_quad(0., 0., 48., 16., gpui::Rgba { r: 0.2, g: 0.3, b: 0.4, a: 1. }.into()));
        let all = solid_quad(0., 0., 48., 16., gpui::black()).bounds;
        scene.push_layer(all);
        for (x, width, color) in [
            (2., 12., gpui::Rgba { r: 1., g: 1., b: 1., a: 0.4 }),
            (8., 12., gpui::Rgba { r: 1., g: 0.5, b: 0., a: 0.5 }),
            (30., 10., gpui::Rgba { r: 0., g: 1., b: 0.5, a: 0.6 }),
        ] {
            let mut path = Path::new(xy(x, 3.));
            path.line_to(xy(x + width, 3.));
            path.line_to(xy(x + width, 13.5));
            path.line_to(xy(x, 13.5));
            path.color = gpui::linear_light_fill(color);
            path.content_mask.bounds = path.bounds;
            scene.insert_primitive(path.scale(1.));
        }
        scene.pop_layer();
        scene.finish();
        let size = device_size(48, 16);
        let view = render_transparent(&mut renderer, &scene, size)?;
        renderer.core.linear_format = None;
        renderer.core.resources.invalidate_intermediate_textures();
        let copy = render_transparent(&mut renderer, &scene, size)?;
        assert!(renderer.core.resources.path_intermediate_srgb.is_some());
        for (x, y, pixel) in view.enumerate_pixels() {
            let got = copy.get_pixel(x, y);
            let off = pixel.0.iter().zip(got.0).map(|(a, b)| a.abs_diff(b)).max().unwrap_or(0);
            assert!(off <= 1, "({x}, {y}): copy {got:?} vs view {pixel:?}");
        }
        Ok(())
    }

    /// Without an sRGB view or a copy of the target (a GL surface),
    /// LinearLight paths draw as normal paths: identical pixels.
    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    #[test]
    fn linear_light_paths_without_an_srgb_view_or_copy_draw_as_normal_paths() -> anyhow::Result<()> {
        let mut renderer = WgpuHeadlessRenderer::new()?;
        let scene = |kind: char| {
            linear_scene(&[&[('N', FULL, [0.2, 0.4, 0.8, 1.]), (kind, [2., 2., 12., 12.], [1., 0.5, 0., 0.5])]])
        };
        let size = device_size(16, 16);
        let normal = render_transparent(&mut renderer, &scene('n'), size)?;
        renderer.core.linear_format = None;
        renderer.core.linear_sampled = false;
        let fallback = render_transparent(&mut renderer, &scene('l'), size)?;
        assert_eq!(fallback, normal);
        assert!(renderer.core.resources.path_intermediate_linear.is_none());
        Ok(())
    }

    /// The single-sample path: LinearLight runs rasterize straight into the
    /// intermediate's sRGB view, without a resolve.
    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    #[test]
    fn linear_light_paths_without_msaa() -> anyhow::Result<()> {
        let mut renderer = WgpuHeadlessRenderer::new()?;
        if renderer.core.linear_format.is_none() || renderer.core.linear_path_format.is_none() {
            return Ok(());
        }
        let core = &mut renderer.core;
        core.rendering_params.path_sample_count = 1;
        core.resources.pipelines = WgpuRendererCore::create_pipelines(
            &core.resources.device,
            &core.resources.bind_group_layouts,
            core.target_format,
            wgpu::CompositeAlphaMode::Opaque,
            1,
            core.dual_source_blending,
            core.uses_texture_instances,
            core.linear_format,
            core.linear_path_format,
        );
        core.resources.invalidate_intermediate_textures();
        assert_linear_light_paths(&mut renderer)?;
        assert!(renderer.core.resources.path_msaa_linear.is_none());
        // And over copies, as GLES without MSAA.
        renderer.core.linear_format = None;
        renderer.core.resources.invalidate_intermediate_textures();
        assert_linear_light_paths(&mut renderer)?;
        assert!(renderer.core.resources.path_msaa_linear.is_none());
        Ok(())
    }

    /// The lazy surface opt-ins with a fake `configure`: one call when the
    /// pair is accepted, then each alone, and the previous configuration
    /// restored when nothing is.
    #[test]
    fn surface_opt_ins_fall_back_one_at_a_time() {
        let base = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format: wgpu::TextureFormat::Bgra8Unorm,
            color_space: wgpu::SurfaceColorSpace::Auto,
            width: 4,
            height: 4,
            present_mode: wgpu::PresentMode::Fifo,
            desired_maximum_frame_latency: 2,
            alpha_mode: wgpu::CompositeAlphaMode::Opaque,
            view_formats: vec![],
        };
        let both = SurfaceOptIns { copies: true, srgb: Some(wgpu::TextureFormat::Bgra8UnormSrgb) };
        let copies = |c: &wgpu::SurfaceConfiguration| c.usage.contains(wgpu::TextureUsages::COPY_SRC);
        let srgb = |c: &wgpu::SurfaceConfiguration| !c.view_formats.is_empty();
        // (wanted, accepts, granted, configure calls)
        let cases: [(SurfaceOptIns, fn(&wgpu::SurfaceConfiguration) -> bool, SurfaceOptIns, usize); 6] = [
            (both, |_| true, both, 1),
            (both, |c| !(c.usage.contains(wgpu::TextureUsages::COPY_SRC) && !c.view_formats.is_empty()),
                SurfaceOptIns { srgb: None, ..both }, 2),
            (both, |c| !c.usage.contains(wgpu::TextureUsages::COPY_SRC), SurfaceOptIns { copies: false, ..both }, 3),
            (both, |c| c.view_formats.is_empty() && !c.usage.contains(wgpu::TextureUsages::COPY_SRC), SurfaceOptIns::default(), 4),
            (SurfaceOptIns { copies: false, ..both }, |c| c.view_formats.is_empty(), SurfaceOptIns::default(), 2),
            (SurfaceOptIns::default(), |_| false, SurfaceOptIns::default(), 0),
        ];
        for (wanted, accepts, granted, calls) in cases {
            let mut config = base.clone();
            let mut count = 0;
            let result = opt_in_surface(&mut config, wanted, false, |c| {
                count += 1;
                if accepts(c) { Ok(()) } else { anyhow::bail!("refused") }
            });
            assert_eq!(result.unwrap(), granted, "{wanted:?}");
            assert_eq!(count, calls, "{wanted:?}");
            assert_eq!((copies(&config), srgb(&config)), (granted.copies, granted.srgb.is_some()), "{wanted:?}");
        }
        // Nothing accepted, not even the previous configuration.
        let mut config = base.clone();
        assert!(opt_in_surface(&mut config, both, false, |_| anyhow::bail!("lost")).is_err());
        assert_eq!(config, base);
    }

    /// A transient surface reconfigure failure (even the rollback fails) must
    /// leave requested opt-in flags undecided so they retry after recovery,
    /// while preserving any flag already granted earlier.
    #[test]
    fn failed_surface_opt_in_revert_keeps_opt_ins_retryable() {
        let base = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format: wgpu::TextureFormat::Bgra8Unorm,
            color_space: wgpu::SurfaceColorSpace::Auto,
            width: 4,
            height: 4,
            present_mode: wgpu::PresentMode::Fifo,
            desired_maximum_frame_latency: 2,
            alpha_mode: wgpu::CompositeAlphaMode::Opaque,
            view_formats: vec![],
        };
        let srgb = Some(wgpu::TextureFormat::Bgra8UnormSrgb);
        let both = SurfaceOptIns { copies: true, srgb };

        // 1) Transient failure on the first frame leaves both flags None, and a
        // subsequent healthy reconfigure grants both.
        let mut config = base.clone();
        let mut surface_copies = None;
        let mut surface_linear = None;
        let failed = apply_surface_opt_ins(
            &mut surface_copies,
            &mut surface_linear,
            true,
            true,
            &mut config,
            both,
            false,
            |_| anyhow::bail!("surface outdated"),
        );
        assert!(failed.is_err());
        assert_eq!((surface_copies, surface_linear), (None, None));
        assert_eq!(config, base);

        apply_surface_opt_ins(
            &mut surface_copies,
            &mut surface_linear,
            true,
            true,
            &mut config,
            both,
            false,
            |_| Ok(()),
        )
        .unwrap();
        assert_eq!((surface_copies, surface_linear), (Some(true), Some(true)));
        assert!(config.usage.contains(wgpu::TextureUsages::COPY_SRC));
        assert_eq!(config.view_formats, vec![wgpu::TextureFormat::Bgra8UnormSrgb]);

        // 2) Already-granted copies stays Some(true) if a later linear opt-in fails
        // transiently, while surface_linear stays None until recovery.
        let mut config = base.clone();
        let mut surface_copies = None;
        let mut surface_linear = None;
        apply_surface_opt_ins(
            &mut surface_copies,
            &mut surface_linear,
            true,
            false,
            &mut config,
            SurfaceOptIns { copies: true, srgb: None },
            false,
            |_| Ok(()),
        )
        .unwrap();
        assert_eq!((surface_copies, surface_linear), (Some(true), None));
        let with_copies = config.clone();

        let linear_failed = apply_surface_opt_ins(
            &mut surface_copies,
            &mut surface_linear,
            false,
            true,
            &mut config,
            SurfaceOptIns { copies: false, srgb },
            false,
            |_| anyhow::bail!("surface lost"),
        );
        assert!(linear_failed.is_err());
        assert_eq!((surface_copies, surface_linear), (Some(true), None));
        assert_eq!(config, with_copies);

        // 3) When the surface is healthy (rollback succeeds) but genuinely refuses
        // the opt-ins, both flags are recorded as Some(false).
        let mut config = base.clone();
        let mut surface_copies = None;
        let mut surface_linear = None;
        apply_surface_opt_ins(
            &mut surface_copies,
            &mut surface_linear,
            true,
            true,
            &mut config,
            both,
            false,
            |c| {
                if !c.usage.contains(wgpu::TextureUsages::COPY_SRC) && c.view_formats.is_empty() {
                    Ok(())
                } else {
                    anyhow::bail!("unsupported")
                }
            },
        )
        .unwrap();
        assert_eq!((surface_copies, surface_linear), (Some(false), Some(false)));
        assert_eq!(config, base);
    }

    /// Metal: the sRGB view only ever reaches the surface together with
    /// COPY_SRC (no framebufferOnly drawable gets a view), a refused COPY_SRC
    /// drops the sRGB view too, and a request the surface already has
    /// reconfigures nothing.
    #[test]
    fn surface_srgb_view_carries_copies_on_metal() {
        assert!(srgb_view_needs_copies(wgpu::Backend::Metal));
        assert!(!srgb_view_needs_copies(wgpu::Backend::Vulkan));
        let base = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format: wgpu::TextureFormat::Bgra8Unorm,
            color_space: wgpu::SurfaceColorSpace::Auto,
            width: 4,
            height: 4,
            present_mode: wgpu::PresentMode::Fifo,
            desired_maximum_frame_latency: 2,
            alpha_mode: wgpu::CompositeAlphaMode::Opaque,
            view_formats: vec![],
        };
        let srgb = Some(wgpu::TextureFormat::Bgra8UnormSrgb);
        let only_srgb = SurfaceOptIns { copies: false, srgb };
        let both = SurfaceOptIns { copies: true, srgb };
        let copy = |c: &wgpu::SurfaceConfiguration| c.usage.contains(wgpu::TextureUsages::COPY_SRC);
        let view = |c: &wgpu::SurfaceConfiguration| !c.view_formats.is_empty();
        // (wanted, accepts, granted, configure calls, final COPY_SRC, final view)
        let cases: [(SurfaceOptIns, fn(&wgpu::SurfaceConfiguration) -> bool, SurfaceOptIns, usize, bool, bool); 5] = [
            // LinearLight alone: one reconfigure, COPY_SRC added for the view.
            (only_srgb, |_| true, only_srgb, 1, true, true),
            // COPY_SRC refused: no view without it, then the rollback.
            (only_srgb, |c| !c.usage.contains(wgpu::TextureUsages::COPY_SRC), SurfaceOptIns::default(), 2, false, false),
            // Pair refused, copies alone accepted.
            (both, |c| c.view_formats.is_empty(), SurfaceOptIns { srgb: None, ..both }, 2, true, false),
            // COPY_SRC refused: pair, copies alone, rollback; the view alone is the pair again.
            (both, |c| !c.usage.contains(wgpu::TextureUsages::COPY_SRC), SurfaceOptIns::default(), 3, false, false),
            (both, |_| true, both, 1, true, true),
        ];
        for (wanted, accepts, granted, calls, final_copy, final_view) in cases {
            let mut config = base.clone();
            let mut count = 0;
            let result = opt_in_surface(&mut config, wanted, true, |c| {
                count += 1;
                assert!(!view(c) || copy(c), "sRGB view without COPY_SRC: {c:?}");
                if accepts(c) { Ok(()) } else { anyhow::bail!("refused") }
            });
            assert_eq!(result.unwrap(), granted, "{wanted:?}");
            assert_eq!(count, calls, "{wanted:?}");
            assert_eq!((copy(&config), view(&config)), (final_copy, final_view), "{wanted:?}");
        }
        // A backdrop after LinearLight: the surface already copies, no reconfigure.
        let mut config = base.clone();
        opt_in_surface(&mut config, only_srgb, true, |_| Ok(())).unwrap();
        let copies = SurfaceOptIns { copies: true, srgb: None };
        let granted = opt_in_surface(&mut config, copies, true, |_| panic!("reconfigured")).unwrap();
        assert_eq!(granted, copies);
    }

    // --- LinearLight pass grouping (CPU tests: linear_group.rs) --- //

    /// A pixel centre on a fractional clip edge belongs to both masks, so
    /// the LinearLight quad and the normal quad there keep their order.
    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    #[test]
    fn shared_clip_pixel_keeps_original_blend_order() -> anyhow::Result<()> {
        let mut renderer = WgpuHeadlessRenderer::new()?;
        if renderer.core.linear_format.is_none() {
            return Ok(());
        }
        let size = device_size(32, 16);
        let mut scene = Scene::default();
        let all = solid_quad(0., 0., 32., 16., gpui::black()).bounds;
        for i in 0..4 {
            scene.push_layer(all);
            let mut quad = solid_quad(0., 0., 32., 16., gpui::black());
            if i % 2 == 1 {
                quad.background = gpui::linear_light_fill(gpui::Rgba { r: 1., g: 0., b: 0., a: 0.7 });
            }
            quad.content_mask.bounds = match i {
                0 => all,
                1 => solid_quad(0., 0., 15.5, 16., gpui::black()).bounds,
                2 => solid_quad(15.5, 0., 16.5, 16., gpui::black()).bounds,
                _ => solid_quad(26., 0., 6., 16., gpui::black()).bounds,
            };
            scene.insert_primitive(quad);
            scene.pop_layer();
        }
        scene.finish();
        renderer.core.linear_grouping = false;
        let expected = render_transparent(&mut renderer, &scene, size)?;
        renderer.core.linear_grouping = true;
        let actual = render_transparent(&mut renderer, &scene, size)?;
        assert_eq!(actual.get_pixel(15, 8), expected.get_pixel(15, 8));
        assert_eq!(actual, expected);
        Ok(())
    }

    /// Cells 32 px apart, each its own layer like a pane's panel: an opaque
    /// base, a translucent LinearLight quad, then an underline in a later
    /// layer. `reach` widens each underline into the next cell, so grouping
    /// must keep that order.
    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    fn layered_linear_scene(cells: usize, reach: f32) -> Scene {
        let mut scene = Scene::default();
        let all = Bounds {
            origin: Point { x: ScaledPixels(0.), y: ScaledPixels(0.) },
            size: Size { width: ScaledPixels(32. * cells as f32), height: ScaledPixels(16.) },
        };
        for cell in 0..cells {
            let x = 32. * cell as f32;
            let shade = cell as f32 / cells as f32;
            scene.push_layer(all);
            scene.insert_primitive(solid_quad(x, 0., 32., 16., gpui::Rgba { r: shade, g: 0.2, b: 0.4, a: 1. }.into()));
            let mut panel = solid_quad(x + 4., 2., 24., 12., gpui::black());
            panel.background = gpui::linear_light_fill(gpui::Rgba { r: 1., g: 1. - shade, b: 0.5, a: 0.5 });
            scene.insert_primitive(panel);
            scene.pop_layer();
            scene.push_layer(all);
            let bounds = Bounds {
                origin: Point { x: ScaledPixels(x + 12.), y: ScaledPixels(6.) },
                size: Size { width: ScaledPixels(8. + reach), height: ScaledPixels(2.) },
            };
            scene.insert_primitive(Underline {
                order: 0,
                pad: 0,
                bounds,
                content_mask: ContentMask { bounds },
                color: gpui::Rgba { r: 0., g: 1., b: shade, a: 0.7 }.into(),
                thickness: 2.0.into(),
                wavy: false.into(),
            });
            scene.pop_layer();
        }
        scene.finish();
        scene
    }

    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    #[test]
    fn grouped_linear_runs_draw_the_same_pixels() -> anyhow::Result<()> {
        let mut renderer = WgpuHeadlessRenderer::new()?;
        if renderer.core.linear_format.is_none() {
            return Ok(()); // GLES: no sRGB view, scene order.
        }
        let cells = 6;
        let size = device_size(32 * cells as i32, 16);
        for reach in [0., 24.] {
            let scene = layered_linear_scene(cells, reach);
            let batches: Vec<PrimitiveBatch> = scene.batches().collect();
            let is_linear = |step: &Step| matches!(step, Step::Quads { composite: QuadComposite::LinearLight, .. });
            let runs = |steps: &[Step]| steps.iter().filter(|step| is_linear(step)).count();
            let mut scratch = GroupScratch::default();
            let mut scene_order = Vec::new();
            frame_steps(&scene, &batches, true, false, &mut scratch, &mut scene_order);
            assert_eq!(runs(&scene_order[..]), cells, "each layer keeps its own run");
            let mut grouped = Vec::new();
            frame_steps(&scene, &batches, true, true, &mut scratch, &mut grouped);
            let switches = grouped.windows(2).filter(|pair| is_linear(&pair[0]) != is_linear(&pair[1])).count();
            if reach == 0. {
                assert_eq!(switches, 2, "disjoint cells: one LinearLight phase");
            }

            renderer.core.linear_grouping = false;
            #[cfg(feature = "render-counts")]
            let _ = take_pass_counts();
            let expected = render_transparent(&mut renderer, &scene, size)?;
            #[cfg(feature = "render-counts")]
            let before = take_pass_counts()[0];
            renderer.core.linear_grouping = true;
            let actual = render_transparent(&mut renderer, &scene, size)?;
            #[cfg(feature = "render-counts")]
            {
                let after = take_pass_counts()[0];
                eprintln!("reach {reach}: {before} passes in scene order, {after} grouped");
                if reach == 0. {
                    assert!(after < before, "{after} >= {before}");
                }
            }
            let differing = expected.pixels().zip(actual.pixels()).filter(|(a, b)| a != b).count();
            assert_eq!(differing, 0, "reach {reach}: grouping changed {differing} pixels");
        }
        Ok(())
    }

    /// `backdrop_corner_distance` in `shaders.wgsl` must use the exact bits of
    /// `gpui::rounded_corners::CORNER_NORMALS`, which the CPU spans use too.
    /// Stale or rounded decimal constants fail here.
    #[test]
    fn backdrop_corner_normals_match_gpui() {
        let source = include_str!("shaders.wgsl");
        let start = source.find("fn backdrop_corner_distance(").expect("backdrop_corner_distance");
        let end = source[start..].find("\n}\n").expect("end of backdrop_corner_distance");
        let bits: Vec<u32> = source[start..start + end]
            .split("bitcast<f32>(0x")
            .skip(1)
            .map(|rest| u32::from_str_radix(&rest[..8], 16).expect("eight hex digits"))
            .collect();
        let expected: Vec<u32> = gpui::rounded_corners::CORNER_NORMALS
            .iter()
            .flatten()
            .map(|normal| normal.to_bits())
            .collect();
        assert_eq!(bits, expected);
    }

    /// Single-quad GPU rounded backdrop (`with_backdrop_rounding` in `fs_backdrop`)
    /// must match graffitty-gpui's CPU path: `gpui::rounded_corners::rounded_spans`
    /// painted through `Window::paint_quad`'s snapping. Covers 1x through 4x, glass and
    /// plain blur, fractional sizes, fractional positive origins (including
    /// half-device-pixel ones), and outside corners left untouched.
    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    #[test]
    fn rounded_backdrop_single_quad_matches_cpu_spans() -> anyhow::Result<()> {
        let mut renderer = WgpuHeadlessRenderer::new()?;
        let size = device_size(256, 256);

        // `Window::snap_bounds`: whole device pixels, 0.5 ties toward zero.
        let snap = |v: f32| (v.abs() - 0.5).ceil().copysign(v);
        let snapped_quad = |[x, y, w, h]: [f32; 4], sf: f32| {
            let (left, top) = (snap(x * sf), snap(y * sf));
            let right = snap((x + w) * sf).max(left);
            let bottom = snap((y + h) * sf).max(top);
            solid_quad(left, top, right - left, bottom - top, gpui::black())
        };
        let build_backdrop = |glass: bool, ox: f32, oy: f32, w: f32, h: f32, sf: f32, blur: f32, cov: f32| {
            let tint = gpui::Rgba { r: 0.14, g: 0.17, b: 0.22, a: 0.72 };
            if glass {
                gpui::glass_backdrop_fill(tint, cov, blur, [ox * sf, oy * sf, w * sf, h * sf])
            } else {
                gpui::blurred_backdrop_fill(gpui::Rgba { r: 0., g: 0., b: 0., a: 0. }, cov, blur)
            }
        };

        // (ox, oy, w, h, radius, sf, blur, glass), logical points.
        let mut panels = vec![
            (4.0_f32, 4.0_f32, 40.0_f32, 36.0_f32, 8.0_f32, 2.0_f32, 24.0_f32, true),
            (52.0, 4.0, 36.5, 32.25, 8.0, 2.0, 24.0, true),
            (96.0, 4.0, 12.0, 12.0, 8.0, 2.0, 12.0, true),
            (8.0, 82.0, 40.0, 36.0, 8.0, 1.0, 12.0, true),
            (60.0, 42.0, 44.0, 20.0, 6.0, 2.0, 10.0, false),
            // Half-device-pixel origin at 2x: device (222.5, 37.5) snaps to (222, 37).
            (111.25, 18.75, 14.5, 12.0, 8.0, 2.0, 12.0, true),
            // Half-device-pixel origin at 1x.
            (215.5, 82.5, 30.0, 16.0, 6.0, 1.0, 10.0, true),
            // 3x: three physical pixels per point in each corner.
            (17.0, 30.0, 14.0, 10.0, 8.0, 3.0, 12.0, true),
        ];

        // One panel per 32×32 device-pixel tile below the fixed cases. Keep
        // the seed fixed so a mismatch can be reproduced across backends.
        let mut seed = 0x7a3b_19d5_u32;
        let mut jitter = || {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            (seed >> 24) as f32 / 256.
        };
        for row in 0..4 {
            let sf = (row + 1) as f32;
            for col in 0..8 {
                let (w, h) = match col {
                    0 => (0.375, 0.625),
                    1 => (1.25, 5.375),
                    2 => (6.125, 0.875),
                    _ => (6.75, 5.25),
                };
                let mut ox = (col * 32 + 2) as f32 / sf + jitter();
                let mut oy = (128 + row * 32 + 2) as f32 / sf + jitter();
                if sf == 3. {
                    // Fractional 3x origins use the original CPU spans.
                    ox = ox.floor();
                    oy = oy.floor();
                } else if col == 3 {
                    // Exact half-device ties on binary grids.
                    ox = 98.5 / sf;
                    oy = (130.5 + row as f32 * 32.) / sf;
                }
                let radius = if col < 5 { 8. } else { 1.75 };
                panels.push((ox, oy, w, h, radius, sf, 12., col % 2 == 0));
            }
        }

        let make_scene = |single_quad: bool| -> Scene {
            let mut scene = Scene::default();
            let all = solid_quad(0., 0., 256., 256., gpui::black()).bounds;
            scene.push_layer(all);
            for stripe in 0..16 {
                let color = match stripe % 3 {
                    0 => gpui::Rgba { r: 0.9, g: 0.2, b: 0.15, a: 1. }.into(),
                    1 => gpui::Rgba { r: 0.15, g: 0.85, b: 0.3, a: 1. }.into(),
                    _ => gpui::Rgba { r: 0.2, g: 0.35, b: 0.95, a: 1. }.into(),
                };
                scene.insert_primitive(solid_quad(stripe as f32 * 16., 0., 16., 256., color));
            }
            scene.pop_layer();
            scene.push_layer(all);
            for &(ox, oy, w, h, radius, sf, blur, glass) in &panels {
                if single_quad {
                    // graffitty-gpui `dock::paint_rounded_backdrop`'s wgpu branch.
                    let r = radius.min(w * 0.5).min(h * 0.5);
                    let mut q = snapped_quad([ox, oy, w.ceil(), h.ceil()], sf);
                    q.corner_radii = Corners::all(ScaledPixels(r * sf));
                    q.background = build_backdrop(glass, ox, oy, w, h, sf, blur, 1.0).with_backdrop_rounding(sf, w, h);
                    scene.insert_primitive(q);
                } else {
                    // graffitty-gpui `dock::rounded_surface`: one quad per span.
                    gpui::rounded_corners::rounded_spans(w, h, radius, 0., 1. / sf, |[x, y, sw, sh], alpha| {
                        let mut q = snapped_quad([ox + x, oy + y, sw, sh], sf);
                        q.background = build_backdrop(glass, ox, oy, w, h, sf, blur, alpha);
                        scene.insert_primitive(q);
                    });
                }
            }
            scene.pop_layer();
            scene.finish();
            scene
        };

        let cpu_scene = make_scene(false);
        let gpu_scene = make_scene(true);
        assert!(
            cpu_scene.quads.len() > 2000 && gpu_scene.quads.len() == 16 + panels.len(),
            "expected massive quad reduction: cpu={} gpu={}",
            cpu_scene.quads.len(),
            gpu_scene.quads.len()
        );
        let expected = render_transparent(&mut renderer, &cpu_scene, size)?;
        let actual = render_transparent(&mut renderer, &gpu_scene, size)?;
        let differing = expected.pixels().zip(actual.pixels()).filter(|(a, b)| a != b).count();
        if let Some((x, y, pixel)) = expected
            .enumerate_pixels()
            .find(|(x, y, p)| actual.get_pixel(*x, *y) != *p)
        {
            let panel = panels.iter().find(|&&(ox, oy, w, h, _, sf, _, _)| {
                (snap(ox * sf)..snap((ox + w.ceil()) * sf)).contains(&(x as f32))
                    && (snap(oy * sf)..snap((oy + h.ceil()) * sf)).contains(&(y as f32))
            });
            panic!(
                "{differing} differing pixels, first at ({x}, {y}): CPU {pixel:?}, GPU {:?}, panel {panel:?}",
                actual.get_pixel(x, y)
            );
        }
        // Outside corner pixels were discarded and keep the background stripe
        // (the same column above the panel): panel 0 at device (8, 8) and the
        // half-pixel 2x panel at device (222, 37).
        assert_eq!(actual.get_pixel(8, 8), actual.get_pixel(8, 2));
        assert_eq!(actual.get_pixel(222, 37), actual.get_pixel(222, 33));
        Ok(())
    }

    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    #[test]
    fn projected_ink_left_support_reaches_past_half_pixel_and_stays_clean_outside() -> anyhow::Result<()> {
        let bg = [0.15_f32, 0.17, 0.20];
        const EDGE: [u8; 4] = [131, 129, 127, 131];
        let clear = [0u8; 4];
        let mut ink_scene = Scene::default();
        ink_scene.insert_primitive(solid_quad(0., 0., 1., 16., gpui::white()));
        ink_scene.finish();

        for (mut renderer, _) in upload_modes()? {
            let (texture, view) = WgpuRendererCore::create_path_intermediate(
                &renderer.core.resources.device,
                renderer.core.target_format,
                16,
                16,
            );
            renderer.core.render_frame(
                &ink_scene,
                &view,
                Some(&texture),
                device_size(16, 16),
                false,
                wgpu::Color::TRANSPARENT,
            )?;
            let source = gpui::LayerTexture::new(WgpuLayer {
                sampling: None,
                texture: Rc::new(texture),
                view,
                region: [0., 0., 16., 16.],
                device: renderer.core.resources.device.clone(),
                binding: Default::default(),
                errors: renderer.context.errors().clone(),
            });

            let render_layer = |renderer: &mut WgpuHeadlessRenderer,
                                origin_x: f32,
                                pad_left: f32,
                                layer: gpui::LayerTexture,
                                target: Size<DevicePixels>|
             -> anyhow::Result<image::RgbaImage> {
                let bounds = solid_quad(origin_x - pad_left, 0., 16. + pad_left, 16., gpui::black()).bounds;
                let mask = solid_quad(0., 0., target.width.0 as f32, target.height.0 as f32, gpui::black()).bounds;
                let mut scene = Scene::default();
                scene.insert_primitive(gpui::PaintSurface {
                    order: 0,
                    bounds,
                    content_mask: ContentMask { bounds: mask },
                    opacity: 1.,
                    clip: bounds,
                    corner_radii: Corners::default(),
                    source: gpui::PaintSurfaceSource::Layer(layer),
                });
                scene.finish();
                render_transparent(renderer, &scene, target)
            };

            // 1) The ink starts at x = 10.7. Pixel 10 (p = -0.2) reaches 0.3 past the
            // first texel, where Catmull-Rom weighs it 0.2895.
            let ink = WgpuLayer::project_ink(source.clone(), [-0.5, 0., 16.5, 16.], bg);
            let frame = render_layer(&mut renderer, 10.7, 0.5, ink, device_size(32, 16))?;
            assert_pixel(&frame, 10, 8, EDGE);
            assert_eq!(frame.get_pixel(9, 8).0, clear);

            // 2) Wider bounds add nothing: past half a texel the support is empty.
            let wide = WgpuLayer::project_ink(source.clone(), [-1.5, 0., 17.5, 16.], bg);
            let frame_wide = render_layer(&mut renderer, 10.7, 1.5, wide.clone(), device_size(32, 16))?;
            assert_pixel(&frame_wide, 10, 8, EDGE);
            assert_eq!(frame_wide.get_pixel(9, 8).0, clear, "zero-ink negative-UV sample must not leak matte");

            // 3) On the texel grid, ink is copied as it is.
            let frame_exact = render_layer(&mut renderer, 10., 1.5, wide.clone(), device_size(32, 16))?;
            assert_pixel(&frame_exact, 10, 8, [255; 4]);
            assert_eq!(frame_exact.get_pixel(9, 8).0, clear);
            assert_eq!(frame_exact.get_pixel(11, 8).0, clear);

            // 4) Non-projected shrunk layer still discards negative UV past the texture edge.
            let mut shrunk = source.get::<WgpuLayer>().cloned().unwrap();
            shrunk.region = [-2., 0., 18., 16.];
            let frame_shrunk = render_layer(&mut renderer, 10.2, 2., gpui::LayerTexture::new(shrunk), device_size(32, 16))?;
            assert_eq!(frame_shrunk.get_pixel(9, 8).0, clear, "non-projected shrunk layer must stay clear outside [0, 1]");

            // 5) Non-zero surface content_origin (Android/mobile) shifts the left-support column cleanly.
            renderer.core.content_origin = [4, 2];
            let frame_shifted = render_layer(&mut renderer, 10.7, 1.5, wide, device_size(36, 20));
            renderer.core.content_origin = [0, 0];
            let frame_shifted = frame_shifted?;
            assert_pixel(&frame_shifted, 14, 10, EDGE);
            assert_eq!(frame_shifted.get_pixel(9, 8).0, clear);
            assert_eq!(frame_shifted.get_pixel(13, 10).0, clear);
        }
        Ok(())
    }

    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    #[test]
    #[cfg(feature = "test-support")]
    fn adjacent_surfaces_merge_same_binding_and_preserve_order() -> anyhow::Result<()> {
        const YELLOW: [u8; 4] = [255, 255, 0, 255];

        let surface = |x: f32, y: f32, w: f32, h: f32, mw: f32, mh: f32, layer: gpui::LayerTexture| {
            let bounds = solid_quad(x, y, w, h, gpui::black()).bounds;
            let mask = solid_quad(0., 0., mw, mh, gpui::black()).bounds;
            gpui::PaintSurface {
                order: 0,
                bounds,
                content_mask: ContentMask { bounds: mask },
                opacity: 1.,
                clip: bounds,
                corner_radii: Corners::default(),
                source: gpui::PaintSurfaceSource::Layer(layer),
            }
        };
        let collect_runs = |scene: &Scene, range: Range<usize>, first: u32, device: &wgpu::Device| {
            let mut runs = Vec::new();
            for_each_surface_run(&scene.surfaces, range, first, device, |_, _, instances| {
                runs.push(instances);
            });
            runs
        };

        let missing = gpui::LayerTexture::new(());

        let mut tex_a_scene = Scene::default();
        tex_a_scene.insert_primitive(solid_quad(0., 0., 8., 16., gpui::red()));
        tex_a_scene.insert_primitive(solid_quad(8., 0., 8., 16., gpui::yellow()));
        tex_a_scene.finish();

        for (mut renderer, _) in upload_modes()? {
            let (tex_a, view_a) = WgpuRendererCore::create_path_intermediate(
                &renderer.core.resources.device,
                renderer.core.target_format,
                16,
                16,
            );
            renderer.core.render_frame(
                &tex_a_scene,
                &view_a,
                Some(&tex_a),
                device_size(16, 16),
                false,
                wgpu::Color::TRANSPARENT,
            )?;
            let source_a = gpui::LayerTexture::new(WgpuLayer {
                sampling: None,
                texture: Rc::new(tex_a),
                view: view_a,
                region: [0., 0., 16., 16.],
                device: renderer.core.resources.device.clone(),
                binding: Default::default(),
                errors: renderer.context.errors().clone(),
            });
            // Edge strip + main projected ink sampling distinct regions of the same Rc binding.
            let mut strip_layer = source_a.get::<WgpuLayer>().cloned().unwrap();
            strip_layer.region = [0., 0., 8., 16.];
            let strip_a = gpui::LayerTexture::new(strip_layer);
            let ink_a = WgpuLayer::project_ink(
                source_a.clone(),
                [8., 0., 8., 16.],
                [0., 0., 0.],
            );
            assert!(Rc::ptr_eq(
                &strip_a.get::<WgpuLayer>().unwrap().binding,
                &ink_a.get::<WgpuLayer>().unwrap().binding,
            ));

            let (tex_b, view_b) = WgpuRendererCore::create_path_intermediate(
                &renderer.core.resources.device,
                renderer.core.target_format,
                16,
                16,
            );
            renderer.core.render_frame(
                &Scene::default(),
                &view_b,
                Some(&tex_b),
                device_size(16, 16),
                false,
                wgpu::Color::BLUE,
            )?;
            let source_b = gpui::LayerTexture::new(WgpuLayer {
                sampling: None,
                texture: Rc::new(tex_b),
                view: view_b,
                region: [0., 0., 16., 16.],
                device: renderer.core.resources.device.clone(),
                binding: Default::default(),
                errors: renderer.context.errors().clone(),
            });

            // 1) Same layer texture, distinct regions + overlapping painter's order in one merged draw.
            let mut merged = Scene::default();
            merged.insert_primitive(solid_quad(0., 0., 4., 4., gpui::blue()));
            merged.insert_primitive(surface(8., 0., 8., 16., 64., 16., strip_a.clone()));
            merged.insert_primitive(surface(16., 0., 8., 16., 64., 16., ink_a.clone()));
            merged.insert_primitive(surface(28., 0., 12., 16., 64., 16., strip_a.clone()));
            merged.insert_primitive(surface(34., 0., 12., 16., 64., 16., ink_a.clone()));
            merged.insert_primitive(surface(48., 0., 8., 16., 64., 16., ink_a.clone()));
            merged.insert_primitive(surface(52., 0., 8., 16., 64., 16., strip_a.clone()));
            merged.finish();
            assert!(merged.batches().any(|b| matches!(b, PrimitiveBatch::Surfaces(r) if r == (0..6))));
            assert_eq!(
                collect_runs(&merged, 0..6, 5, &renderer.core.resources.device),
                [5..11]
            );
            let frame = renderer.render_scene_to_image(&merged, device_size(64, 16))?;
            assert_pixel(&frame, 2, 2, BLUE);
            assert_pixel(&frame, 12, 8, RED);
            assert_pixel(&frame, 20, 8, YELLOW);
            assert_pixel(&frame, 30, 8, RED);
            assert_pixel(&frame, 37, 8, YELLOW);
            assert_pixel(&frame, 43, 8, YELLOW);
            assert_pixel(&frame, 50, 8, YELLOW);
            assert_pixel(&frame, 54, 8, RED);
            assert_pixel(&frame, 58, 8, RED);

            // 2) Interruption by another texture breaks the run and preserves z-order (A, B, A, A).
            // Overlapping bounds keep strictly increasing draw orders [0, 1, 2, 3].
            let mut interrupted = Scene::default();
            interrupted.insert_primitive(surface(0., 0., 24., 16., 48., 16., strip_a.clone()));
            interrupted.insert_primitive(surface(6., 0., 12., 16., 48., 16., source_b.clone()));
            interrupted.insert_primitive(surface(12., 0., 12., 16., 48., 16., ink_a.clone()));
            interrupted.insert_primitive(surface(20., 0., 12., 16., 48., 16., strip_a.clone()));
            interrupted.finish();
            assert!(interrupted.batches().any(|b| matches!(b, PrimitiveBatch::Surfaces(r) if r == (0..4))));
            assert_eq!(
                collect_runs(&interrupted, 0..4, 3, &renderer.core.resources.device),
                [3..4, 4..5, 5..7]
            );
            let frame = renderer.render_scene_to_image(&interrupted, device_size(48, 16))?;
            assert_pixel(&frame, 3, 8, RED);
            assert_pixel(&frame, 9, 8, BLUE);
            assert_pixel(&frame, 15, 8, YELLOW);
            assert_pixel(&frame, 22, 8, RED);
            assert_pixel(&frame, 28, 8, RED);

            // Headless renderers share a device. Isolate the lost callback
            // state so only this layer simulates a discarded device.
            let mut lost = source_b.get::<WgpuLayer>().unwrap().clone();
            lost.errors = Arc::new(DeviceErrorState::default());
            lost.errors.simulate_lost();
            let lost_layer = gpui::LayerTexture::new(lost);
            let mut gaps = Scene::default();
            gaps.insert_primitive(surface(0., 0., 8., 16., 64., 16., strip_a.clone()));
            gaps.insert_primitive(surface(8., 0., 8., 16., 64., 16., missing.clone()));
            gaps.insert_primitive(surface(16., 0., 8., 16., 64., 16., ink_a.clone()));
            gaps.insert_primitive(surface(24., 0., 8., 16., 64., 16., lost_layer.clone()));
            gaps.insert_primitive(surface(32., 0., 8., 16., 64., 16., strip_a.clone()));
            gaps.insert_primitive(surface(40., 0., 8., 16., 64., 16., ink_a.clone()));
            gaps.finish();
            assert!(gaps.batches().any(|b| matches!(b, PrimitiveBatch::Surfaces(r) if r == (0..6))));
            assert_eq!(
                collect_runs(&gaps, 0..6, 10, &renderer.core.resources.device),
                [10..11, 12..13, 14..16]
            );
            assert_eq!(
                collect_runs(&gaps, 2..6, 10, &renderer.core.resources.device),
                [12..13, 14..16]
            );
            let frame = renderer.render_scene_to_image(&gaps, device_size(64, 16))?;
            assert_pixel(&frame, 4, 8, RED);
            assert_pixel(&frame, 12, 8, BLACK);
            assert_pixel(&frame, 20, 8, YELLOW);
            assert_pixel(&frame, 28, 8, BLACK);
            assert_pixel(&frame, 36, 8, RED);
            assert_pixel(&frame, 44, 8, YELLOW);

            // Adjacent normal and linear-light surfaces sharing one Rc binding must stay separate runs.
            let mut mixed_mode = Scene::default();
            mixed_mode.insert_primitive(surface(0., 0., 8., 16., 16., 16., strip_a.clone()));
            mixed_mode.insert_primitive(surface(8., 0., 8., 16., 16., 16., strip_a.clone().with_linear_light(true)));
            mixed_mode.finish();
            assert_eq!(
                collect_runs(&mixed_mode, 0..2, 0, &renderer.core.resources.device),
                [0..1, 1..2]
            );
        }
        Ok(())
    }

    /// Magnifying a solid opaque polychrome atlas tile must not bleed adjacent
    /// transparent or contrasting atlas texels into any pixel within bounds
    /// (e.g., the stretched launch wall's dark right/bottom edge).
    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    #[test]
    fn magnified_polychrome_sprite_does_not_bleed_adjacent_atlas_texels() -> anyhow::Result<()> {
        use gpui::{AtlasKey, ImageId, PlatformAtlas, RenderImageParams};

        const FILL_RGBA: [u8; 4] = [240, 180, 60, 255];
        // WgpuAtlas::get_or_insert_with uploads BGRA bytes (RenderImage order).
        const FILL_BGRA: [u8; 4] = [60, 180, 240, 255];
        const CONTRAST_BGRA: [u8; 4] = [240, 40, 20, 255];
        const TARGET_W: u32 = 48;
        const TARGET_H: u32 = 32;

        let mut renderer = WgpuHeadlessRenderer::new()?;
        let atlas = renderer.core.atlas.clone();
        let bounds = solid_quad(0., 0., TARGET_W as f32, TARGET_H as f32, gpui::black()).bounds;
        let target_size = device_size(TARGET_W as i32, TARGET_H as i32);

        let render_tile = |renderer: &mut WgpuHeadlessRenderer,
                           tile: gpui::AtlasTile,
                           bounds: Bounds<gpui::ScaledPixels>|
         -> anyhow::Result<image::RgbaImage> {
            let mut scene = Scene::default();
            scene.insert_primitive(PolychromeSprite {
                order: 0,
                pad: 0,
                tile,
                grayscale: false.into(),
                opacity: 1.,
                bounds,
                content_mask: ContentMask { bounds },
                corner_radii: Corners::all(0.0.into()),
            });
            scene.finish();
            renderer.render_scene_to_image(&scene, target_size)
        };

        let assert_all_fill = |frame: &image::RgbaImage, case: &str| {
            for y in 0..TARGET_H {
                for x in 0..TARGET_W {
                    let actual = frame.get_pixel(x, y).0;
                    assert!(
                        actual
                            .iter()
                            .zip(FILL_RGBA)
                            .all(|(a, e)| a.abs_diff(e) <= 3),
                        "{case}: pixel ({x}, {y}) was {actual:?}, expected {FILL_RGBA:?}"
                    );
                }
            }
        };

        // 1) Standalone 4x4 opaque tile on a fresh atlas page: adjacent right/bottom
        // texels are untouched transparent (0, 0, 0, 0), matching the stretched wall case.
        let standalone = atlas
            .get_or_insert_with(
                AtlasKey::Image(RenderImageParams {
                    image_id: ImageId(1),
                    frame_index: 0,
                }),
                &mut || {
                    Ok(Some((
                        device_size(4, 4),
                        std::borrow::Cow::Owned(FILL_BGRA.repeat(16)),
                    )))
                },
            )?
            .expect("standalone polychrome tile allocated");
        let transparent_neighbors = render_tile(&mut renderer, standalone, bounds)?;
        assert_all_fill(&transparent_neighbors, "transparent right/bottom neighbors");

        // 2) Interior 4x4 region surrounded on all four sides by opaque contrasting texels,
        // exercising left, top, right, and bottom edge clamping regardless of atlas packing.
        let mut surrounded_bytes = Vec::with_capacity(12 * 12 * 4);
        for y in 0..12 {
            for x in 0..12 {
                let pixel = if (4..8).contains(&x) && (4..8).contains(&y) {
                    FILL_BGRA
                } else {
                    CONTRAST_BGRA
                };
                surrounded_bytes.extend_from_slice(&pixel);
            }
        }
        let mut interior_tile = atlas
            .get_or_insert_with(
                AtlasKey::Image(RenderImageParams {
                    image_id: ImageId(2),
                    frame_index: 0,
                }),
                &mut || {
                    Ok(Some((
                        device_size(12, 12),
                        std::borrow::Cow::Owned(surrounded_bytes.clone()),
                    )))
                },
            )?
            .expect("surrounded polychrome tile allocated");
        interior_tile.bounds = Bounds {
            origin: Point {
                x: DevicePixels(interior_tile.bounds.origin.x.0 + 4),
                y: DevicePixels(interior_tile.bounds.origin.y.0 + 4),
            },
            size: device_size(4, 4),
        };
        let contrasting_neighbors = render_tile(&mut renderer, interior_tile, bounds)?;
        assert_all_fill(&contrasting_neighbors, "contrasting four-side neighbors");

        // At 3x, the first fully covered pixels still sample outside the
        // tile without clamping. Skip the partially covered far edges.
        let fractional = solid_quad(0.75, 0.75, 12., 12., gpui::black()).bounds;
        let frame = render_tile(&mut renderer, interior_tile, fractional)?;
        for y in 1..12 {
            for x in 1..12 {
                assert_eq!(frame.get_pixel(x, y).0, FILL_RGBA, "pixel ({x}, {y})");
            }
        }

        // Opaque red beside invisible blue must interpolate as red alone.
        let edge = atlas
            .get_or_insert_with(
                AtlasKey::Image(RenderImageParams {
                    image_id: ImageId(3),
                    frame_index: 0,
                }),
                &mut || {
                    Ok(Some((
                        device_size(2, 1),
                        std::borrow::Cow::Owned(vec![0, 0, 255, 255, 255, 0, 0, 0]),
                    )))
                },
            )?
            .expect("transparent edge allocated");
        let frame = render_tile(&mut renderer, edge, bounds)?;
        for x in 0..TARGET_W {
            let [red, green, blue, _] = frame.get_pixel(x, 16).0;
            let expected = ((1.5 - (x as f32 + 0.5) / 24.).clamp(0., 1.) * 255.).round() as u8;
            assert_eq!((green, blue), (0, 0), "column {x}");
            assert!(red.abs_diff(expected) <= 1, "column {x}: {red} vs {expected}");
        }

        Ok(())
    }
}
