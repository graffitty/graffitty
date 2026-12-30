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

- `Window::is_control_click()` identifies macOS Control-left presses without changing mouse event structs. The macOS adapter reports a right button through motion and release, including drag replay and lost releases. Context menus still receive an ordinary right click.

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
- **Page input:** `ElementInputHandler::raises_keyboard(false)` takes text
  without opening the phone's on-screen keyboard by itself, as web pages do.
- **Swapped roots:** `Window::replace_root` builds a new root view and
  `Window::show_root` puts back one that already exists.
- **Root views:** `with_window` and `update_in` find a window's root view in
  its own window, even after another window read it while drawing. Upstream
  uses the window that drew it last.
- **Redraws:** `Window::redraw_only_on_request` lets a window read an entity
  while drawing without redrawing at each of its changes.
- **Frame limit:** `RequestFrameOptions::presentation_can_wait`. An inactive
  window holds such a presentation until its frame limit allows it. macOS
  sets it for display-link and Metal frames; mobile never does.
- **Windowless tests:** the `e2e` feature (never in a release) adds painted
  element names, a drawn-frame counter and offscreen capture. In
  `fork/gpui-macos` windows render through wgpu and are never shown.
  A 60 Hz timer drives their frames, so tests run while the display sleeps.
  In `fork/gpui-windows` the app starts only on a window station that Windows
  never displays, and skips links, file panels, notifications and saved logins.
  `Window::compose` enters text as an input method does.
- **Glyph memory:** `PlatformAtlas::trim` drops glyphs and icons between frames
  once they pass 64 MB, or four times what one frame needs. The window then
  repaints fully. `TextSystem` caps its glyph bounds too.
- **Zoomed text:** `fork/gpui-wgpu` sharpens retained text that is drawn
  larger than its raster (`shaders.wgsl`, `shaders_webgl.wgsl`).
- **Sleeping displays:** `fork/gpui-macos` lists the connected displays while
  all of them sleep.
- **Desktop:** popup native menus, `move_window_to`, checkable menu items,
  extra `OsAction`s, `on_request_quit`, `cancel_quit`, `ScrollHandle` overscroll and wheel hook.
- **Pointers:** `CursorStyle` adds `Wait`, `Progress`, `Help` and `Move`.
  Windows, X11 and Wayland show the system's own. macOS has no public cursor
  for them, so `fork/gpui-macos/src/drawn_cursors.rs` draws still ones.
- **Eyedropper:** `App::pick_screen_color` and `can_pick_screen_color`:
  `NSColorSampler` on macOS, the Screenshot portal's `PickColor` on Linux and
  a magnifier over a still picture of the screen on Windows
  (`fork/gpui-windows/src/color_sampler.rs`). Mobile has none.
- **Text scale:** the `UiTextScale` global multiplies every text element's
  font size (Linux desktop text scaling); explicit `shape_line` calls,
  such as terminal cells, keep their size.

gpui-mobile is by Balamurali Pandranki (GPL-3.0-or-later OR
AGPL-3.0-or-later OR Apache-2.0), used here under Apache-2.0 (same terms as
`LICENSE-APACHE`). Build guide: `docs/developers/build-and-run/gpui-mobile.md`.
