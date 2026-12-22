gpui-pre 0.3.12 (a Zed GPUI snapshot) from crates.io, patched for Graffitty.
The other GPUI crates are vendored next to it and patched in the root
`Cargo.toml` (`[patch.crates-io]`):

| Crate | Directory | Graffitty changes |
| --- | --- | --- |
| gpui-pre | `fork/gpui` | this file |
| gpui-pre-apple | `fork/gpui-apple` | Metal composites, backdrop blur (copied again after other draws), linear-light paths, layer filters, FreeType grid masks |
| gpui-pre-linux | `fork/gpui-linux` | X11 and Wayland forward layer filters and cached filters to wgpu while the device is available |
| gpui-pre-windows | `fork/gpui-windows` | Graffitty defaults to wgpu using DX12 and DirectComposition. Use `--no-default-features` on the frontend to compare with DirectX 11. |
| gpui-pre-macos | `fork/gpui-macos` | popup menus, `move_to`, sRGB windows, quit request, momentum scroll phases |
| gpui-pre-wgpu | `fork/gpui-wgpu` | `content_origin` (scene clear of Android's system bars); present-mode check on surface replace; filtered layers whose `LayerCommands` crop, or run the filter's own passes (`device`, `queue`, `texture`, `layer`); `BlurredBackdrop` quads sample a mipmapped copy of the target (`wgpu_backdrop.rs`; the surface takes `COPY_SRC` from the first one) and `OpaqueAlpha` quads write alpha only |
| gpui-mobile | `fork/gpui-mobile` | Graffitty's mobile screen and Android activity glue (`src/screen/`, `src/android/graffitty.rs`) |

## Core changes

- **Magnified images** keep at least one source texel for a visible crop.
  The wgpu and Metal shaders clamp sampling to the outer texel centers of that crop
  so neighboring atlas images cannot bleed into stretched artwork.
  Both backends premultiply color tiles before filtering to prevent dark
  fringes along transparent edges. Monochrome and subpixel masks are unchanged.
- **Compositing:** `QuadComposite` on `Background` (source-over, linear
  light; backdrop blur and opaque alpha on Metal and wgpu). `Window::paint_filtered_layer` /
  `paint_filtered_snapshot` hand a group of draws to a platform filter as a
  `LayerTexture` (painting the offscreen layer at full opacity and applying
  `element_opacity` once on composite); the original scene is the fallback.
- **Terminal text:** embedded glyph masks on the content's raster grid
  (`grid_glyph_mask`, `with_glyph_mask_density`), `GlyphTreatment`
  (outline, embolden), `MonochromeSprite.sampling`, ASCII force-width.
- **Touch:** `TouchEvent` reaches mouse listeners before any recognizer; a
  listener that stops propagation owns the contact (`Window::cancel_touch`).
  `TouchPhase` adds the trackpad phases `Unphased` and `Momentum*`.
- **Mobile hooks:** `TextInputKind`, `Haptic`, soft-keyboard visibility,
  `MOBILE_BACK_KEY`, `FixedUiScale`, `Window::set_safe_area_color`
  (`PlatformWindow::set_safe_area_color`; gpui-mobile's iOS window paints
  its views, so rotation and keyboard resizes show it instead of black).
- **Frames:** `request_animation_frame` outside a view refreshes the whole
  window instead of panicking (event listeners off macOS).
- **Desktop:** popup native menus, `move_window_to`, checkable menu items,
  extra `OsAction`s, `on_request_quit`, `ScrollHandle` overscroll and wheel hook.
- **Text scale:** the `UiTextScale` global multiplies every text element's
  font size (Linux desktop text scaling); explicit `shape_line` calls,
  such as terminal cells, keep their size.

gpui-mobile is by Balamurali Pandranki (GPL-3.0-or-later OR
AGPL-3.0-or-later OR Apache-2.0), used here under Apache-2.0 (same terms as
`LICENSE-APACHE`). Build guide: `docs/developers/build-and-run/gpui-mobile.md`.
