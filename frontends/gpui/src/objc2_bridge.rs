//! Moves Apple objects between gpui's objc2 types and the `metal` /
//! `core-video` crate types the frontend's effects and Chromium video use.
//!
//! Both sides wrap the same Objective-C / CoreFoundation pointer, so each
//! conversion only moves the pointer and keeps the reference count balanced:
//!
//! - Borrowed in: a filter's `TextureRef` / `CommandBufferRef` borrow gpui's
//!   objects for the call. No retain, no release.
//! - Owned out: a filter's `metal::Texture` hands its +1 reference to a
//!   `Retained`, which releases it when gpui drops the `LayerTexture`.
//! - Video frames: gpui gets its own +1 reference; the frontend keeps its own.

use core_foundation::base::TCFType;
use gpui::LayerTexture;
use metal::foreign_types::{ForeignType, ForeignTypeRef};
use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2_core_foundation::CFRetained;
use objc2_metal::{MTLCommandBuffer, MTLTexture};
use std::any::Any;
use std::ptr::NonNull;

type GpuiTexture = Retained<ProtocolObject<dyn MTLTexture>>;
type GpuiCommands = Retained<ProtocolObject<dyn MTLCommandBuffer>>;

/// Adapts a `metal`-crate filter to `Window::paint_filtered_layer` /
/// `paint_filtered_snapshot`. A layer that is not a Metal texture paints
/// unfiltered.
pub(crate) fn filter(
    mut filter: impl FnMut(&metal::TextureRef, &metal::CommandBufferRef) -> Option<metal::Texture>,
) -> impl FnMut(&LayerTexture, &mut dyn Any) -> Option<LayerTexture> {
    layer_filter(move |source, commands| filter(source, commands).map(layer))
}

/// Borrow a second Metal texture for a multi-input pass.
pub(crate) fn texture(layer: &LayerTexture) -> Option<&metal::TextureRef> {
    let source = layer.get::<GpuiTexture>()?;
    // SAFETY: The retained texture lives for the lifetime of the borrowed layer.
    Some(unsafe { metal::TextureRef::from_ptr(Retained::as_ptr(source).cast_mut().cast()) })
}

/// Keep the same LayerTexture identity when a renderer pools its output.
pub(crate) fn layer_filter(
    mut filter: impl FnMut(&metal::TextureRef, &metal::CommandBufferRef) -> Option<LayerTexture>,
) -> impl FnMut(&LayerTexture, &mut dyn Any) -> Option<LayerTexture> {
    move |source, commands| {
        let source = texture(source)?;
        let commands = commands.downcast_ref::<GpuiCommands>()?;
        // SAFETY: GPUI retains the command buffer throughout this call.
        let commands = unsafe {
            metal::CommandBufferRef::from_ptr(Retained::as_ptr(commands).cast_mut().cast())
        };
        filter(source, commands)
    }
}

/// Like [`layer_filter`], also passing whether `source` holds sRGB-encoded
/// premultiplied linear RGB (`source.is_linear_light()`) and propagating that
/// tag to the returned layer.
#[allow(dead_code)] // Wired by flat_world.rs metal_pass integration.
pub(crate) fn linear_layer_filter(
    mut filter: impl FnMut(&metal::TextureRef, &metal::CommandBufferRef, bool) -> Option<LayerTexture>,
) -> impl FnMut(&LayerTexture, &mut dyn Any) -> Option<LayerTexture> {
    move |source, commands| {
        let linear = source.is_linear_light();
        let source = texture(source)?;
        let commands = commands.downcast_ref::<GpuiCommands>()?;
        // SAFETY: GPUI retains the command buffer throughout this call.
        let commands = unsafe {
            metal::CommandBufferRef::from_ptr(Retained::as_ptr(commands).cast_mut().cast())
        };
        filter(source, commands, linear).map(|layer| layer.with_linear_light(linear))
    }
}

/// Hands a texture to gpui to composite.
pub(crate) fn layer(texture: metal::Texture) -> LayerTexture {
    // SAFETY: `into_ptr` gives up `texture`'s +1 reference without releasing
    // it, and `Retained::from_raw` takes over that same reference. The pointer
    // is a non-null MTLTexture.
    let texture: GpuiTexture = unsafe { Retained::from_raw(texture.into_ptr().cast()) }
        .expect("a metal::Texture is never null");
    LayerTexture::new(texture)
}

/// A gpui-owned reference to a video frame.
pub(crate) fn pixel_buffer(
    frame: &core_video::pixel_buffer::CVPixelBuffer,
) -> CFRetained<objc2_core_video::CVPixelBuffer> {
    let pointer =
        NonNull::new(frame.as_concrete_TypeRef().cast()).expect("a CVPixelBuffer is never null");
    // SAFETY: The pointer is a live CVPixelBuffer that `frame` keeps alive;
    // `retain` adds the reference the returned `CFRetained` releases.
    unsafe { CFRetained::retain(pointer) }
}
