# Retained presentation

Retain drawing state so transitions can outlive terminals and source worlds.
A retained view redraws commands at a new density rather than permanently
flattening terminal text into a screenshot.

## Retained transition state

| Transition | Source | Arrival |
| --- | --- | --- |
| Push/Pull | Live workspace view; freeze on interruption | Live workspace view |
| Fly away | Frozen glyph state | Live zooming terminal texture |
| Fly away and in | Frozen glyph state | Frozen glyph state |

Normal live content resumes at landing. Hidden panes then stop rendering/streaming.

Tab switches leave Main View's outline out of both tabs' pieces, including
interrupted ones; the settled tab draws it again. Selection glows still travel.
Session switches keep both.

### Live Push/Pull

Push/Pull draws each tab through a `LiveWorkspaceView`: a viewport that
shares the workspace canvas's `World2D` and draws its own items every frame.
Terminals, pages, headers, status strips and the arriving graph stay live.
Nothing is copied, so focus, scroll and hit testing stay with the real widgets.

- Canvas visibility layers pick the tab: `ARRIVING_LAYER` and `DEPARTING_LAYER`
  (`WorkspaceView.begin_live_switch`). Main View's outline is on
  `MAIN_OUTLINE_LAYER`, which neither view draws.
- The departing tab's panes stay hidden to input. Their canvas items, and
  every shown descendant's, keep drawing for the departing view only; the
  canvas itself skips that layer. Their headers hold their layout.
- Arriving titles and status strips stay laid out in flight. A camera flight
  still holds them.
- The departing graph keeps its route at the switch: the overlay routes only
  the shown tab.
- An interrupted switch freezes its views at their last drawn frame.
  The next switch takes over the panes.
- Session switches keep the retained snapshots below.

### Prepare and release

1. Hold subscriptions/rendering while departing layers move.
2. Prepare the destination's full geometry, including outside the camera crop.
3. Wait for acknowledged layout, matching grid, and painted frames; no fixed quiet delay.
4. At landing, restore normal cropping and keep assembled imagery until repaint/GPU draw completes.
5. Release holds with their moving layers.

Layout and acknowledgement may arrive in either order. Continue once topology
reaches the acknowledged revision. A snapshot is not ready while repaint is pending.

### Native drawing state

`Terminal.capture_render_state()` retains glyph runs, font references, colors,
selection, cursor, IME, decoration, scroll transforms, and actual image references.
`TerminalRenderSnapshot.create_view(density)` creates a renderer without a shell
or input. Live and retained views share paint operations.

`RetainedViewport.gd` serves CellShatter/TabTransition2D and copied chrome.
Same-frame layers share immutable state and raster targets. Growing projections
request quarter-density steps; logical metrics/UVs stay fixed. Pixel budgets
still apply. Retiring layers stop growing and shrink when a new frame needs
room, so an interrupted tab switch never draws its arrival at a starved raster.
Stable targets do no extra rendering; sources may be destroyed.

### Image capture audit

| Area | Current use | Follow-up |
| --- | --- | --- |
| Push/Pull tab transitions | Live workspace views of the canvas for both tabs; last frame on interrupted retirement | Live rendering, subscriptions and held panes end with the moving layer. |
| Scatter terminal transitions | Native drawing state with independent ownership and adaptive raster density | Implemented; `CellShatter.build_cells()` also uses semantic cell occupancy instead of reading pixels. |
| Pane headers, frames, borders, monitor and graph decorations | Session switches: copied UI/drawing state in retained viewports. Push/Pull: drawn live | Implemented; resized targets redraw the copied state. |
| `TabDragPreview.retain_presentation()` | Independent scene nodes, terminal drawing commands, camera/lens state and copied UI | Implemented; viewport samplers are rebound to retained targets, and the preview owns them until handoff or cancellation. |
| `ChromiumPanel._retire_panel()` | Twelve normalized toolbar slices sample one retained control view | Implemented; no window readback or image crop, and resizing redraws native toolbar text. |
| `ChromiumSurface3D._retire_surface()` | Each outgoing surface owns a retained toolbar view | Implemented; its raster density follows projected size and its targets are freed with the outgoing surface. |
| Scenery idle rendering and `Main._capture_frozen_frame()` | Reuses a rendered 3D background while its scene/camera is unchanged | Intentional render cache; the scene remains available for the next redraw. |

### Preview ownership

`RetainedPresentation.gd` copies presentation nodes without session/input scripts.
Immutable meshes/fonts/media are shared; mutable materials, instance buffers,
viewport bindings, and explicit drawing commands are copied.
Retain off-axis camera convention and DOF overrides, not just ordinary properties.
The preview owns its copied 3D world until handoff; the one-tab header stays above
it and the destination reuses the native window.

Browser/video frames, inline images, wallpapers, icon raster caches, and blur
buffers remain pixel assets/render outputs. They are distinct from retained text/UI commands.
