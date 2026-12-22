//! A GPUI child with a GPU paint pass. The child still owns layout and input.
//! The window owns the device, clipping, opacity and composition order.
use gpui::*;
use std::panic::Location;

pub(crate) struct GpuCanvas<P> {
    child: AnyElement,
    pass: P,
    overlay: bool,
}

impl<P: Pass> GpuCanvas<P> {
    pub fn new(child: impl IntoElement, pass: P) -> Self {
        Self {
            child: child.into_any_element(),
            pass,
            overlay: false,
        }
    }

    /// A workspace layer fills its parent without affecting sibling layout.
    pub fn overlay(child: impl IntoElement, pass: P) -> AnyElement {
        Self {
            overlay: true,
            ..Self::new(child, pass)
        }
        .into_any_element()
    }
}

pub(crate) trait Pass: 'static {
    fn prepaint(
        &self,
        _bounds: Bounds<Pixels>,
        child: &mut AnyElement,
        w: &mut Window,
        cx: &mut App,
    ) {
        child.prepaint(w, cx);
    }

    fn paint(&self, frame: Frame, child: &mut AnyElement, w: &mut Window, cx: &mut App);
}

impl<P: Pass> IntoElement for GpuCanvas<P> {
    type Element = Self;
    fn into_element(self) -> Self {
        self
    }
}

impl<P: Pass> Element for GpuCanvas<P> {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }
    fn source_location(&self) -> Option<&'static Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        w: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let child = self.child.request_layout(w, cx);
        if !self.overlay {
            return (child, ());
        }
        let mut style = Style::default();
        style.position = Position::Absolute;
        style.inset.left = px(0.).into();
        style.inset.top = px(0.).into();
        style.size.width = relative(1.).into();
        style.size.height = relative(1.).into();
        (w.request_layout(style, [child], cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        w: &mut Window,
        cx: &mut App,
    ) {
        self.pass.prepaint(bounds, &mut self.child, w, cx);
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        w: &mut Window,
        cx: &mut App,
    ) {
        self.pass.paint(
            Frame {
                bounds,
                backing: w.scale_factor(),
            },
            &mut self.child,
            w,
            cx,
        );
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Frame {
    pub bounds: Bounds<Pixels>,
    pub backing: f32,
}

impl Frame {
    /// Preserve fractional origins while sampling the full window texture.
    pub fn region(self) -> [f32; 4] {
        let Bounds { origin, size } = self.bounds;
        [origin.x, origin.y, size.width, size.height].map(|v| f32::from(v) * self.backing)
    }

    pub fn extent(self) -> [u32; 2] {
        let [_, _, w, h] = self.region();
        [w, h].map(|v| v.round().max(1.) as u32)
    }

    /// If the platform declines the pass, GPUI replays the original child.
    pub fn filter(
        self,
        child: &mut AnyElement,
        w: &mut Window,
        cx: &mut App,
        filter: impl FnMut(&LayerTexture, &mut dyn std::any::Any) -> Option<LayerTexture>,
    ) {
        w.paint_filtered_layer(self.bounds, None, |_, w| child.paint(w, cx), filter);
    }
}

#[cfg(native_metal)]
pub(crate) use crate::objc2_bridge::layer_filter as backend;

#[cfg(not(native_metal))]
pub(crate) fn backend(
    mut draw: impl FnMut(&LayerTexture, &gpui_wgpu::LayerCommands) -> Option<LayerTexture>,
) -> impl FnMut(&LayerTexture, &mut dyn std::any::Any) -> Option<LayerTexture> {
    move |source, commands| draw(source, commands.downcast_ref()?)
}

/// Draw procedural content without capturing the workspace underneath it.
/// Return false when the caller should paint its normal fallback.
#[cfg(native_metal)]
pub(crate) fn generate(
    w: &mut Window,
    bounds: Bounds<Pixels>,
    mut draw: impl FnMut(&metal::TextureRef, &metal::CommandBufferRef) -> Option<LayerTexture>,
) -> bool {
    let mut painted = false;
    w.paint_filtered_layer(
        bounds,
        None,
        |_, _| {},
        backend(|source, commands| {
            let layer = draw(source, commands)?;
            painted = true;
            Some(layer)
        }),
    );
    painted
}

#[cfg(wgpu_renderer)]
pub(crate) fn generate(
    w: &mut Window,
    bounds: Bounds<Pixels>,
    mut draw: impl FnMut(&gpui_wgpu::LayerCommands) -> Option<LayerTexture>,
) -> bool {
    w.paint_cached_layer(
        bounds,
        &LayerTexture::new(()),
        backend(|_, commands| draw(commands)),
    )
}

#[cfg(test)]
mod tests {
    use super::Frame;
    use gpui::{Bounds, point, px, size};
    #[test]
    fn only_the_output_allocation_is_rounded() {
        let frame = Frame {
            bounds: Bounds::new(point(px(-1.25), px(3.125)), size(px(10.25), px(20.75))),
            backing: 2.,
        };
        assert_eq!(frame.region(), [-2.5, 6.25, 20.5, 41.5]);
        assert_eq!(frame.extent(), [21, 42]);
        let mut shifted = frame;
        shifted.bounds.origin.x += px(0.3);
        assert_eq!(shifted.extent(), frame.extent());
    }
}
