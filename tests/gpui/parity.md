# GPUI frontend parity

3D model panes, hand gestures, and voice commands used during hand gestures are private-only features outside the public v0.0.16 and GPUI port scope.

## Current scope, 2026-12-22

Use the [scenario maps and run results](../e2e/coverage.md#frontend-comparison-2026-12-22) to check a workflow. The December 4 inventory below describes an earlier build. GPUI now has browser failure actions, floating corner resizing, crossing dividers, checkpoint arguments and server selection, graph wire cutting, remote setup and custom panels.

Both frontends keep **Multi-Monitor** with independent subtabs. Monitor Extension was deliberately removed from both. GPUI uses Lua worlds in place of Godot world packs. The GPUI command line accepts the first fuzzy match on Enter. The shared command-line scenario still expects an exact match.

### Chromium replay targets, 2026-12-22

Run `python3 tests/gpui/tab_layout.py --case chromium --case browser-tab-close --case browser-strip-close` with the release app, server and Chromium host. Each case uses a fresh server.

- The split produced 79.25 pt per Chromium tab. At widths below 100 pt, the inactive tab intentionally has no close button. The replay expands its browser pane before hovering and clicking the inactive ×. The product's narrow-tab behavior stays the same.
- The workspace replay uses the rendered tab bounds and the dock splitter position. It waits for the Sessions header to settle before clicking the leading icon clear of the New Session button.

## macOS comparison, 2026-12-21

The release builds ran against a disposable local server. The default and
custom agent shortcuts visited the same panes in both apps in this order
`t1 → t3 → t2 → t1 → t2 → t3 → t1`.

### Session departure on Metal

The macOS release replay in `fly_away_order.py` passed in Flat 2D and Flat 3D.
The table gives the 99th percentile of the largest channel difference
between the live frame and the first captured frame, on a 0–255 scale.

| World | Status cards | Prompt |
| --- | ---: | ---: |
| Flat 2D | 1 | 2 |
| Flat 3D | 1 | 1 |

Metal draws the sampled outline behind the cards. Capturing that outline
separately lets the cards keep their normal blend mode. The blur comparison
changed 33,083 outline pixels and none of the 1,317 sampled wire pixels.
This offscreen test measures rendering only.

### Default-fit captures

Pixels differing by more than 8/255 in any composited RGB channel are
counted once. Both windows reported 2 device pixels per point. These are
logical-resolution counts.

| Layout | 800 × 800 | 1280 × 800 |
| --- | ---: | ---: |
| Single | 4,234 | 4,680 |
| Horizontal | 6,109 | 6,516 |
| Vertical | 6,075 | 6,630 |

The narrow captures differ along the dock and status edges and in text.
The standard fixture now checks window content and capture bounds as well
as PNG size. An earlier run scaled small windows into 1280 × 800 images
and was discarded.

Run `tests/gpui/flat_comparison.py --scene single --evidence <new-directory>`
with `--narrow` for the first column. Use `horizontal` and `vertical` for
the splits. Set `GRAFFITTY_TEST_GPUI` and `GRAFFITTY_TEST_SERVER` for
release binaries outside the default build directory.

## Compared with the Godot 0.0.16 worktree, 2026-12-14

| Workflow | GPUI behavior |
| --- | --- |
| Sessions panel | View and Sessions both list Sessions Panel with a checkmark when open in the active window. The command palette lists the toggle once. A pane or tab transfer checks the source server, session and layout before it sends the move. Touch tab drags use the Sessions row hover and release handlers. Dropping a pane on its source session separates a partial tab locally. Physical touch transfers remain unverified. |
| Command line | Enter accepts the first fuzzy match when the user has not selected another row. |
| Checkpoint save | Local captures include sessions without windows. The receipt shows the session, tab and pane counts and the saved file path. Local restores reopen panes with their saved shells. |
| Desktop windows | macOS Quit offers app-wide confirmation. Window placement checks display identities and usable bounds even when the display count stays the same. A physical display swap still needs verification. |

## Historical desktop 2D inventory recorded 2026-12-04

Start with moving a pane between tabs. GPUI can reorder tiles within one tab and move a whole tab between windows. Godot also lets a user hold a pane over another tab or session, see the destination, and drop the pane there with its connected group.

This inventory describes the December 4 worktree. Entries below may have shipped since that review. The review covered the shared keyboard action registry, Godot's workspace menus, pane and graph pointer handlers, documented everyday workflows, and GPUI's renderers and native smoke harness. Dynamically supplied mods and commands can introduce additional behaviors. Physical-device and visual checks are listed separately below.

## Workspace and graph

| Surface | Open work | Reference |
| --- | --- | --- |
| Pane header | The five desktop icons and double-click fit now have GPUI entry points. Desktop hover and compact Close visibility are implemented. Match Godot's compact title projection, waiting/blocked badge, filetree-open tint, localized tooltips and touch hold for reverse splits. | Godot `PaneHeader.gd`, `mods/pane-header/main.js`; GPUI `pane_header.rs` |
| Drag between containers | Hover-switch the destination tab/session, drop onto the tab bar to create a tab, and preserve the connected browser/filetree group. GPUI previews the destination tile and retains it through server acknowledgement. The pane-drop smoke test exercises one incoming pane within a tab. | `WorkspacePane.gd`, `TerminalApplication.gd`; `pane_drag.rs` |
| Resize and stash | Shared corners that resize both tiled axes, all four floating edges and corners, and dropping an outside pane into a floating Main area to create its first tile. GPUI exposes divider drags and one floating resize corner. | `WorkspaceView.gd`; `main.rs`, `pane_drag.rs` |
| Main and Overview | Configurable floating-pane collisions, multi-client Main sizing handoff verification, and the full typing-after-pan return rules. GPUI shows a soft blue glow around Main and the focused pane when the view is panned or zoomed away from Main fit. | `WorkspaceView.gd`; `framing.rs`, `adaptive.rs` |
| Graph | Multiple-node selection, fit selection/connected group, grouped moves, cut-through-wires gesture, wire/reroute context menus and edit undo/redo. GPUI implements wire creation, reconnect, waypoint drag/delete and the queue inspector. | Godot `GraphWorkspaceTools.gd`; GPUI `graph/diagram.rs`, `graph/history.rs` |

## Sessions, files and panels

| Surface | Open work | Reference |
| --- | --- | --- |
| Remote access | Server chooser, saved server order, credentials/SSH setup, remote access settings, return to this computer and browsing multiple peers from one window. The GPUI entry point attaches to one descriptor or starts an isolated server. | Godot `scenes/remote/`, `session/LiveSessionMenu.gd`; GPUI `main.rs` |
| Sessions and checkpoints | Rename/end session from the UI, save checkpoints, browse and restore manual/automatic checkpoints. Saving a display arrangement exists as a separate operation. | `LiveSessionMenu.gd`, `Checkpoints.gd`; `commands.rs`, `placement.rs` |
| Files and terminal links | Remote file drops, remote clipboard attachments, and terminal hyperlink/file-link context actions. Local file drop and temporary screenshot staging have code paths. Local image paste forwards Ctrl+V to the terminal program. | `HyperlinkContextMenu.gd`, E2E IN-09; `attachments.rs`, `commands.rs`, `pointer.rs` |
| Browser chrome | GPUI exposes tab selection, back/forward, reload, new tab, address editing and a page context menu. Each page has a close button when space permits. The last page opens the pane-close confirmation. The stopped/crashed browser restart, reload and close overlay remains open. | Godot `ChromiumTabStrip.gd`, `WorkspacePane.gd`; GPUI `browser.rs`, `browser_menu.rs` |
| Mods | Agents, Sessions, the status line and pane strips now use the shared JavaScript runtime. Arbitrary panel registration, the other built-in presenters, and the full mod action/overlay API remain open. | Godot `scenes/mods/EmbeddedMod.gd`, `project/mods/`; GPUI `dock.rs`, `status.rs`, `pane_header.rs` |
| Panels and menus | Configured/application menus, arbitrary mod panel opening, diagnostic Messages window, agent sound switch, next/previous-agent navigation, and panel-specific font controls under the pointer. | `TerminalHost.gd`, `DiagnosticPanel.gd`; `palette.rs`, `commands.rs`, `dock.rs` |

## Settings and command coverage

| Surface | Open work | Reference |
| --- | --- | --- |
| Settings dialogs | Input, selection, bell, terminal appearance, fonts, session defaults, effects, remote access and runtime language selection. Reading configuration and localizing labels are already implemented. | Godot `TerminalHost.gd::_workspace_menu_entries`; GPUI `commands.rs::configuration` |
| Navigation and presentation | Navigation algorithm chooser, cursor trail styles, tab/session transition choices, effect profile controls, shader-level ripple parity, and fit-to-window/follow-server controls. | `WorkspaceNavigator.gd`, `TerminalHost.gd`; `commands.rs`, `framing.rs` |
| Command line | Discover configured menu commands, qualify sessions across servers, jump to targets in other windows, resolve positional pane addresses such as `2.1` and `@7.1`, and complete checkpoint arguments. GPUI has a fixed command list plus pane, session and panel candidates. | `CommandLineModel.gd`; `palette.rs` |
| Keyboard dispatch | See the dispatcher and configured-action paths below. | `crates/client-config/src/bindings.rs`; `frontends/gpui/src/commands.rs` |

The dispatcher handles CloseWindow, CloseSession, NextAgent, PreviousAgent, StatusLine, Messages, Info and SendLiteral in `frontends/gpui/src/commands.rs`. Configured OpenPanel and SetEffectsProfile entries carry their arguments through `frontends/gpui/src/palette.rs`. The mod action ToggleEffect takes an effect name in `frontends/gpui/src/mod_panel.rs`. These paths establish dispatch coverage. Shortcut behavior for every configured argument still needs an end-to-end check.

## Verification gaps

| Target | Evidence still needed |
| --- | --- |
| Visual parity | At 1280 × 800, single panes and both split layouts pass at default fit, 0.79×, and 1.25×. All 18 logical and native captures have zero pixels above 8/255. At 800 × 800 default fit, all three layouts still exceed the threshold. See the narrow-window recount below. |
| Desktop platforms | Run this revision's native Windows build/UI suite and Linux input checks. Physically disconnect a monitor and confirm both window relocation and continued terminal input. |
| Chromium | Run browser-specific coverage for input, menus, tab operations, stream rendering, clipboard and recovery. The default desktop smoke run covers terminal and graph interactions. |
| Mobile and attachments | Physical phone keyboard/composition, microphone-to-transcript delivery, and OS-originated file and image drops need end-to-end evidence. |

### Graph editing, 2026-12-21

Run `python3 tests/gpui/tab_layout.py --case graph` with a macOS release
build. Metal and wgpu passed on separate private servers. The replay moves
a waypoint clear of the sockets, reconnects the wire twice, and clicks
Remove in the in-app waypoint menu. It types into the separate Queue
Inspector window and checks the resulting limit and deadlines on the server.
The runner also requires the reverse drag and mute cycle to complete.

### Chromium and workspace input, 2026-12-21

Set `GRAFFITTY_CHROMIUM_HOST` to the host executable and run
`python3 tests/gpui/tab_layout.py --case chromium`. Both macOS Metal and wgpu
passed the graph checks, moved focus from Chromium to a shell and back,
navigated two browser pages, closed a pane, returned to the original
session, restored the right dock and reordered workspace tabs.
The shell receives typing after its first focused paint. Dock checks run
after each slide. The tab drag lands in the trailing quarter of the second tab.

### Browser tab close, 2026-12-21

On macOS, set `GRAFFITTY_CHROMIUM_HOST` to the Chromium host executable.
Run both cases on separate private servers with
`python3 tests/gpui/tab_layout.py --case browser-tab-close --case browser-strip-close`.
The default suite skips Chromium. Each case requires its own success message.

1. Run a release build with `--smoke-test --test-browser-tab-close` and repeat with `--plugin=flat-3d`. The macOS wgpu fixture waits for the painted close button, hovers it, then sends a native click to the test window. Both runs closed the inactive page, kept the selected page and cancelled the last-page confirmation.
2. Run `--smoke-test --test-browser-strip-close --touch-controls` with a Chromium host. The replay clicks the painted × on a live page, then dispatches a touch drag below the strip to check both timer intervals and the final page order. A second finger cancels the next drag. The replay waits for a fresh selection update and verifies that the order stayed unchanged.
3. Run `godot --headless --path frontends/godot/project --script tests/tab_close_mode_smoke.gd` with the rebuilt extension. Both strips passed the close-margin and timer checks. The Chromium viewport stayed at 552 points while the old tab collapsed.

Physical touch remains unverified.

### Default-fit visual baseline

A pixel counts once when any composited RGB channel differs by more than 8/255 between Godot and GPUI. Each standard frame contains 1,024,000 pixels. Each narrow frame contains 640,000. The narrow fixture verifies the content size, capture region and PNG dimensions for both renderers.

| Fixture scene | 1280 × 800 above threshold | 800 × 800 above threshold |
| --- | ---: | ---: |
| `single` | 6,395 (0.625%) | 6,936 (1.084%) |
| `horizontal` | 9,931 (0.970%) | 10,805 (1.688%) |
| `vertical` | 10,175 (0.994%) | 10,827 (1.692%) |

Reproduce the narrow baseline with `flat_comparison.py --narrow --scene <scene> --evidence <new-directory>`.

### Narrow-window recount after the pane and terminal painter changes

The default-fit captures used live text, fixed 0% CPU and 7 MiB readings,
and the pointer at (400,400). Both windows reported 800 × 800 points and
a 2× backing scale. Counts use the full composited RGB frames.

| Layout | 800 × 800 pixels above 8/255 | 1600 × 1600 pixels above 8/255 |
|---|---:|---:|
| Single pane | 1,267 | 5,076 |
| Horizontal split | 2,048 | 8,844 |
| Vertical split | 2,050 | 8,916 |

All three logical frames peak at 177/255 at (763,777) in the status strip:
Godot displays RGB (177,149,221) and GPUI (38,39,44). The native peak is
196/255 in each layout. The bottom 36 points contain 433 logical and 952
native outliers in each capture.

### Full-layout zoom comparison

All six comparisons used 1280 × 800 windows. Godot and GPUI each measured the requested effective zoom on both axes within 0.0001. The window center at (640, 400) mapped to workspace coordinates (666, 403) in each capture, within 0.001 workspace units. Counts use the same composited RGB threshold as the default-fit runs.

| Fixture scene | 0.79× above threshold | 1.25× above threshold |
| --- | ---: | ---: |
| `single` | 17,359 (1.695%) | 2,805 (0.274%) |
| `horizontal` | 20,197 (1.972%) | 4,008 (0.391%) |
| `vertical` | 15,268 (1.491%) | 5,948 (0.581%) |

Run `flat_comparison.py --zoom <0.79-or-1.25> --scene <scene> --evidence <new-directory>` to reproduce a comparison.

### Horizontal split after header zoom compensation

At 0.79× the right pane’s GPUI title ink starts at (652, 129) and spans 63 × 16 px. Godot’s starts at (653, 129) and spans 65 × 15 px. The same 160 × 100 crop at (640, 100) fell from 2,551 to 2,488 pixels above 8/255.

| 1280 × 800 horizontal split | Before | After |
| --- | ---: | ---: |
| 0.79× | 20,197 | 21,137 |
| Default fit | 9,931 | 9,931 |
| 1.25× | 4,008 | 4,008 |

At 0.79× the two header action regions together gained 939 pixels above threshold. GPUI shows the actions in this capture while Godot hides them.

### Desktop header action visibility

At 0.79× each full-width horizontal pane revealed Filetree, Chromium, Split Right, Split Down and Close on native mouse entry. All five disappeared on exit. A mouse down in each hidden Close slot reached the title drag handler. The final 1280 × 800 comparison used the idle frame captured before pointer injection. The original baseline did not log a cursor coordinate.

| Pixels above 8/255 | Before | After |
| --- | ---: | ---: |
| Left action region | 1,498 | 8 |
| Right action region | 1,802 | 326 |
| Full frame | 21,137 | 12,661 |

The two action regions account for 2,966 of the 8,476 fewer pixels above threshold. Run `flat_comparison.py --scene horizontal --zoom 0.79 --header-hover --evidence <new-directory>` for the captures and click checks.

### Parked-pointer repeatability at 0.79×

Two independent 1280 × 800 horizontal-split runs recorded (800, 400) in window points for Godot and GPUI, before and after all four screenshots. Both cameras passed the zoom and center checks.

| Pixels above 8/255 | Run 1 | Run 2 |
| --- | ---: | ---: |
| Full frame | 18,082 | 12,658 |
| Left / right header action regions | 8 / 326 | 8 / 326 |
| Rows 600–699 | 6,698 | 1,287 |
| Densest 160 × 100 crop, origin (642, 66) | 2,862 | 2,854 |

The earlier 12,661-pixel count did not repeat exactly. The lower pane borders account for 5,411 of the 5,424-pixel difference between runs. In that band, GPUI changed by more than 8/255 within x=154–1125, y=671–686. Godot had zero pixels above that threshold between runs across the entire frame. The densest crop in both runs spans the right pane’s status strip, title and first terminal line, with 2,842 of the same pixels above threshold in both.

Reproduce with two fresh evidence directories using `--scene horizontal --zoom 0.79 --park-pointer`.

### Lower-border startup variation

The zoom fixture now establishes its 1280 × 800 content size and waits for the reference Main area and any outstanding sizing acknowledgement before leaving default fit. Previously, GPUI could offer a 723-point Main height while its launch window was temporarily 801 points tall. Zoom then released sizing authority before the capture helper set the final 800-point height. Godot had supplied a 722-point Main height.

At x=800, a blue-minus-red difference of at least 20/255 selects the eight-pixel blue border in all four original captures. Both Godot references and the 722-point GPUI run span y=678–685 inclusive, with peak RGB (155, 200, 250) at y=683. The 723-point GPUI run spans y=679–686 and peaks at y=684 with the same color.

Three consecutive GPUI Metal drawables per launch had identical pixels throughout the lower band. In the shorter Main area, the logical pane rectangles were (60, 50, 602, 706) and (670, 50, 602, 706). Their projected window rectangles were (161.26, 121.13, 475.58, 557.74) and (643.16, 121.13, 475.58, 557.74). The taller Main area increased both logical heights to 707 and both projected heights to 558.53. All rectangles use x, y, width, height.

| Fresh launch after correction | Rows 600–699 above 8/255 | Full frame above 8/255 |
| --- | ---: | ---: |
| 1 | 1,287 | 12,658 |
| 2 | 1,287 | 12,669 |
| 3 | 1,287 | 12,658 |

All three launches used the 722-point Main height. Both apps recorded the pointer at (800, 400) before and after capture. The remaining threshold-mask variation was confined to x=188–196, y=100–111 in the left pane’s status strip. Add `--border-frames` to the parked-pointer comparison to save three consecutive drawables and per-frame pane geometry.

### Right-pane crop after the startup fix

All three corrected captures had the same 2,854 pixels above 8/255 in the 160 × 100 crop at (642, 66). The earlier 2,842 counted pixels common to two pre-fix runs. Bounds below use window coordinates and include both endpoints.

| Region | x | y | Pixels above 8/255 |
| --- | --- | --- | ---: |
| Visible status strip and antialiased edge | 642–697 | 66–118 | 846 |
| Header title | 648–729 | 124–148 | 821 |
| First terminal line | 648–778 | 150–165 | 824 |
| Remaining crop pixels | Outside those rectangles | Within crop | 363 |

Both strips display `.2 (t2)`, `0%`, and `7M`. Straight-edge scans at y=74 and x=686 give the same core bounds, x=643–694 and y=55–117, using a channel difference above 12 from adjacent background. The first label's ink differs at the same position. At luminance ≥160, Godot spans x=650–680, y=62–71 (89 pixels), and GPUI spans x=650–680, y=61–71 (71 pixels). The CPU icon has the same bright-ink bounds in both, but 179 pixels above the RGB difference threshold occur in its slice of the crop. The observations establish a difference in painted coverage; they do not isolate a font, icon, or sampling-stage change.

### Strip label before and after viewport filtering

The right-pane label `.2 (t2)` uses Open Sans SemiBold at 12 logical points in both renderers. Godot's text paragraph starts at y=3 inside the card with a 13-point ascent, giving a 16-point baseline. GPUI previously centered the same face within a 15.6-point line, yielding a 15.4553-point card-relative baseline. The strip now uses the font ascent and descent to place the baseline at 16 points. The displayed label's first bright row (luminance ≥160) moved from y=61 to y=62, matching Godot. GPUI's last bright row is y=72, one below Godot's.

Godot's workspace source sampled 2.53165 pixels per logical card point; its viewport reported font oversampling of 2.8. GPUI rasterized glyph masks at 2 pixels per point directly for the Retina drawable. The fixture integrates the Godot source alpha and GPUI glyph masks onto the same 78 × 36 half-point grid, preserving each card origin. Coverage still differs after correcting placement.

| Samples differing by more than 8/255 | Before | After |
| --- | ---: | ---: |
| Source label coverage, on the common grid | 613 | 574 |
| Displayed full label, x=647–685 and y=58–75 | 277 | 268 |
| Status-strip region, same `7M` reading | 846 | 816 |
| Full right-pane crop, same `7M` reading | 2,854 | 2,824 |

The separate pre-change glyph trace displayed `6M` and counted 849 strip pixels and 2,857 crop pixels; its label counts matched the `7M` run. The isolated `128M` and `1024M` card edges each stayed within 1/255. Reproduce the label trace with `--scene horizontal --zoom 0.79 --park-pointer --strip-label` and the edge control with `--strip-edge filtered`.

### Strip label raster-density experiment

At 0.79× with the right strip fixed at `0%` and `7M`, 2.532× produced the closest displayed label of the three tested densities. The 2.8× font-oversampling trial produced the closest source coverage. Each trial changed only the traced GPUI glyph masks' raster density and sampled them onto the same 2× drawable. The font, 12-point size, 16-point baseline, and six painted glyph origins were identical across trials. All three Godot crop images were pixel-identical.

| GPUI label raster density | Source samples above 8/255 (of 2,808) | Displayed label pixels above 8/255 | Strip region | Full 160 × 100 crop |
| --- | ---: | ---: | ---: | ---: |
| Native 2× | 574 | 268 | 816 | 2,824 |
| Workspace density 2.5316455× | 567 | 253 | 806 | 2,814 |
| Font oversampling 2.8× | 551 | 257 | 810 | 2,818 |

The source samples are area averages on the same card-relative half-point grid. The measurements isolate glyph density within GPUI’s existing rendering path. They leave the additional Godot viewport filtering stages untested. Use `--label-density native`, `source`, or `font` with the parked `--strip-label` fixture. The density override is scoped to the debug experiment.

### Two-stage strip label sampling

At 0.79×, GPUI displayed the saved Godot workspace label with a maximum RGB difference of 2/255. The control used the saved workspace alpha to recover glyph coverage over the card. An independent fresh Godot capture had identical coverage in the label region.

The combined experiment bilinearly sampled the six original GPUI 2.8× glyph masks at workspace texel centers (2.5316455 pixels per card point). It used the saved subpixel origins, fractional card offset, 16-point baseline, and fixed `7M` reading. Both inputs passed through GPUI's workspace-to-world and world-to-window filter and were captured from the displayed window.

| Input to the final filter | Workspace texels above 8/255 | Common 2× grid above 8/255 | Displayed label pixels above 8/255 | Full crop above 8/255 |
| --- | ---: | ---: | ---: | ---: |
| Saved Godot workspace coverage | 0 | 0 | 0 | 2,667 |
| GPUI 2.8× glyphs sampled onto the 2.532× workspace | 677 | 539 | 182 | 2,778 |

The combined display count improves by 71 pixels over the best single-density run (253) and by 86 over native GPUI (268). The full crop improves by 46 from 2,824. Differences are already present in the workspace glyph coverage. The replay and glyph substitution are fixture-only. Use `--workspace-label control` or `combined` with `--saved-label <font-density-evidence>` on the parked strip-label fixture.

### Native masks and workspace placement at 0.79×

The frozen horizontal split at `7M` matches the displayed Godot label within 1/255 when the fixture uses FreeType light hinting and places the baseline relative to the integer workspace crop origin. The experimental workspace and displayed-label counts both reached zero above 8/255.

| Input and placement | Workspace texels above 8/255 | Displayed label pixels above 8/255 | Full crop above 8/255 |
| --- | ---: | ---: | ---: |
| Original CoreGraphics two-stage experiment | 677 | 182 | 2,778 |
| Saved Godot glyphs, fractional card origin | 667 | 207 | 2,776 |
| Independently rasterized FreeType glyphs, same fractional origin | 667 | 207 | 2,776 |
| Same FreeType glyphs, integer workspace y-origin | 0 | 0 | 2,667 |

1. **Native glyph.** Splitting the original 677 texels at rounded advance boundaries gave 27, 159, 0, 107, 104, 158 and 122 in string order. The first `2` (glyph 21) begins 9.28125 card points from the left, on the 16-point baseline. Its Godot ink is 17 × 25 native samples with top-left bearing (+1, −25) and summed 8-bit coverage of 45,138. CoreGraphics ink is 18 × 26, with top-left bearing (+0.596, −25.8) from its fractional pen and coverage of 49,814. After rounding the bearings onto one native grid, 148 samples differ above 8/255. FreeType light hinting on the bundled Open Sans SemiBold at 33.5625 pixels reproduced the saved Godot masks byte for byte. The native draw uses nearest filtering at one output pixel per strike texel (34 ppem).
2. **Shared-mask replay.** Godot drew the saved masks as linear-filtered sprites and the GPUI fixture independently sampled the same masks onto its 2.5316455× input surface. At the measured fractional card origin (0, 0.911392 workspace texels), the resulting workspace surfaces agreed within 2/255. Both replays put the first numeral’s nonzero rows at 19–41. The live Godot workspace had rows 18–40.
3. **Placement control.** Removing only the 0.911392-texel vertical offset during glyph placement reproduced the live label. The final workspace filter still used the measured fractional card phase. This establishes the effective placement for this crop. Other zooms and the engine rule that sets the live origin remain unverified.

Use the parked horizontal `--strip-label` fixture with `--workspace-label native-replay`, `freetype`, or `freetype-aligned` and the same `--saved-label` font-density evidence directory. Include `--with freetype-py` in the `uv run` command for the independent raster runs. These are fixture substitutions. The production renderer measured 268 displayed label pixels above threshold.

### Production strip-label placement across zooms

The macOS GPUI strip now uses the embedded Open Sans face with FreeType light hinting for the pane label. On the 1280 × 800 Retina horizontal split, the frozen `7M` label had zero workspace texels and zero displayed pixels above 8/255 at all three zooms. The table uses the first numeral in `.2 (t2)`. Pen coordinates and first ink rows are measured from the top-left of the saved workspace crop.

| Zoom | Unsnapped card y fraction (texels) | Projected glyph pen (x, y) | First ink row, predicted / live | Workspace above 8 (peak /255) | Display above 8, before → after (new peak /255) |
| --- | ---: | --- | --- | --- | --- |
| 0.79× | 0.911392 | (23.497, 40.506) | 18 / 18 | 0 (2) | 268 → 0 (1) |
| 0.73× | 0.383575 | (20.071, 33.877) | 15 / 15 | 0 (2) | 280 → 0 (2) |
| 0.67× | 0.238831 | (20.779, 35.321) | 15 / 15 | 0 (2) | 281 → 0 (1) |

Godot rounds the strip Control’s local translation to the nearest sheet unit before submitting its canvas item. GPUI projects that snapped origin through the workspace transform, adds the glyph’s shaped pen and its signed FreeType bearing, and samples the mask at workspace texel centers. Font oversampling comes from the allocated viewport size and logical canvas extent. At these zooms the workspace raster uses 2, 1.5 and 1.5 texels per sheet unit respectively.

Reproduce with `--scene horizontal --strip-label --park-pointer --zoom 0.73`, substituting each zoom above. The fixture freezes the strip reading and records the production workspace mask. An independent replay of Godot’s saved glyphs checks the predicted first row against live Godot. Display counts use a label region positioned relative to the card at each zoom.

### Production status-strip recount at 0.79×

The original strip region fell from 816 to 659 pixels above 8/255. The 160 × 100 crop fell from 2,824 to 2,667. Both captures held the right pane at `7M` with the pointer at (800, 400). Counts use the maximum RGB-channel difference after compositing on #20242c. Window bounds below are inclusive.

| Part of the original strip region | Window x | Window y | Before | Production |
| --- | --- | --- | ---: | ---: |
| Pane label within the crop | 647–685 | 66–75 | 157 | 0 |
| CPU text `0%` | 669–691 | 77–95 | 145 | 145 |
| Memory text `7M` | 669–691 | 97–113 | 150 | 150 |
| Remaining card area, including icons | Rest of 642–697 | Within 66–118 | 364 | 364 |
| **Total** | **642–697** | **66–118** | **816** | **659** |

Of the remaining 364, the CPU icon accounts for 189 and the memory icon for 167 (x=647–666, same y ranges as their text). Eight fall outside those icon and text regions. Extending the measurement upward to y=54 includes the whole card and gives 927 → 659. The historical crop starts at y=66 and excludes 111 pre-change label differences.

A fresh isolated `--strip-edge filtered` run measured a peak of 1/255 at both `128M` and `1024M` across the outer two physical pixels of each card.

### Production CPU and memory text at 0.79×

Routing the two metric values through the pane label’s FreeType light-hinted workspace renderer removed all 295 above-threshold pixels from their text regions. Both rows retained their authored 12-point size, weight 400 and left alignment. Both renderers resolved the font to Open Sans SemiBold. Godot’s card-relative glyph x-origins were 28.000 and 34.859375 points in both rows. The previous GPUI direct CoreGraphics path measured 28.000 and 34.8613, on matching baselines of 36 points for CPU and 56 for memory. Its 2× masks were drawn directly to the window. The corrected path positions and filters the glyphs on the workspace surface before display.

| Region | Before | Corrected pixels above 8/255 |
| --- | ---: | ---: |
| Pane label | 0 | 0 |
| CPU text `0%` | 145 | 0 |
| Memory text `7M` | 150 | 0 |
| Original strip region | 659 | 364 |
| Full 160 × 100 crop | 2,667 | 2,372 |

The pre-change diagnostic capture reproduced the saved card pixel for pixel in both renderers. The final capture confirmed the same zoom and center with the pointer parked at (800, 400). The region boundaries match the preceding recount.

### CPU and memory icon rendering at 0.79×

Preserving the SVG stroke color and filtering the metric icons on the workspace surface reduced the strip count from 364 to 27 pixels above 8/255. The frozen horizontal split used `0%`, `7M` and the same pointer position (800, 400).

| Display region | Original | Stroke color only | Stroke color and workspace filter |
| --- | ---: | ---: | ---: |
| CPU icon | 189 | 182 | 5 |
| Memory icon | 167 | 161 | 14 |
| Pane label, CPU text, memory text | 0 each | 0 each | 0 each |
| Outside the icons in the strip | 8 | 8 | 8 |
| **Original strip region** | **364** | **351** | **27** |

Both renderers resolve the shared `assets/icons/cpu.svg` and `ram.svg`, authored with a #c8d2df stroke and modulated by white. The 16 × 16-point slots start at (6, 23) and (6, 43) relative to the card. The original GPUI SVG path kept the rasterized alpha, replaced its RGB with white and sampled directly into the window. It produced no intermediate workspace pixels. Godot retained the RGB and drew a 64 × 64 raster onto its 2.5316455× workspace. Replaying Godot’s 64 × 64 raster at the snapped origin reproduced both live workspace coverage masks within 3/255. A 32 × 32 raster exceeded 8/255 at 586 CPU texels and 696 memory texels.

The corrected GPUI workspace masks still differ above 8/255 at 374 CPU texels (peak 26) and 381 memory texels (peak 64). After viewport filtering, five CPU pixels remain in x=650–663, y=80–87; fourteen memory pixels remain in x=649–655, y=105–112. Their displayed peaks are 14 and 24 respectively. The eight other pixels repeat at the card’s bottom corners over the blue pane border: x=642 at y=114–115, x=643 at y=115–116, (644, 117), and x=694 at y=114–116. Their peak is 17/255.

### Native icon textures and RGBA replay at 0.79×

Both production icons reached zero workspace coverage texels and zero displayed pixels above 8/255. The eight remaining strip pixels were the same eight bottom-corner pixels recorded above. The pane label and both metric values also stayed at zero.

| Memory icon native texture | Godot | Original GPUI |
| --- | ---: | ---: |
| Dimensions | 64 × 64 | 64 × 64 |
| Nonzero ink bounds (inclusive) | (4, 8)–(59, 59) | (4, 8)–(59, 59) |
| Integrated alpha (fully covered texel equivalents) | 1,186.23 | 1,104.76 |
| Partially covered texels | 740 | 760 |
| Alpha at (11, 50), out of 255 | 255 | 127 |

The native memory masks differed above 8/255 at 760 texels. CPU differed at 688, with matching ink bounds (4, 4)–(59, 59) and peak alpha difference 29/255. The slot and camera were fixed across the controls. Each cell below shows workspace coverage texels / displayed pixels above 8/255.

| Input to GPUI | CPU | Memory | Bottom corners |
| --- | ---: | ---: | ---: |
| Original GPUI texture | 374 / 5 | 381 / 14 | 8 |
| Saved Godot alpha with uniform stroke RGB | 0 / 26 | 0 / 28 | 8 |
| Saved Godot RGBA, sampled at the recorded origin | 0 / 0 | 0 / 0 | 8 |
| Production RGBA atlas | 0 / 0 | 0 / 0 | 8 |

The alpha-only replay isolated the coverage difference but brightened the partially transparent edges. Godot’s PNG has transparent black texels next to colored stroke texels. Sampling straight RGB in linear light and alpha separately, then premultiplying on the workspace grid, reproduced those edges. The production atlas contains both static SVGs rasterized by Godot at 32, 64, 128 and 256 pixels. Regenerate it from the repository root with `godot --headless --script frontends/gpui/assets/metric_icons.gd`. Add `--replay-icon-textures` to the parked 0.79× strip-label comparison to substitute fresh Godot textures for the atlas.

### Bottom-corner layer controls at 0.79×

The whole right-hand `7M` card (window x=642–697, y=54–118) went from eight displayed pixels above 8/255 to zero, with a peak of 2/255. All eight former outliers are now within 1/255. Godot’s projected card origin stayed at (643.160, 55.130), its extent stayed 52 × 63 points, and both cameras and pointer positions matched in each layer control.

| Window point | Border alone | Card alone before | Overlap before | Overlap after |
| --- | ---: | ---: | ---: | ---: |
| (642, 114) | 1 | 8 | 12 | 1 |
| (694, 114) | 1 | 6 | 10 | 1 |
| (642, 115) | 0 | 6 | 12 | 0 |
| (643, 115) | 0 | 5 | 12 | 1 |
| (694, 115) | 0 | 6 | 14 | 0 |
| (643, 116) | 0 | 7 | 17 | 1 |
| (694, 116) | 0 | 4 | 10 | 1 |
| (644, 117) | 0 | 4 | 9 | 1 |

Entries are maximum absolute RGB channel differences on the 0–255 scale. At (643, 116), for example, the border alone was (155, 200, 250) in both renderers. The isolated card read (57, 60, 66) in Godot and (50, 53, 60) in GPUI. With both layers visible the same point read (141, 182, 228) and (130, 168, 211). After correction GPUI read (140, 182, 227).

The first difference appeared in the card’s workspace coverage. The background painter received layout-rounded x=643.0 and floored its offset from pane x=643.16, producing a −1-texel offset. The strip contents were already snapped in sheet coordinates. At texel (0, 153) of the saved workspace crop Godot’s card alpha was 107/255. The old GPUI coverage calculation gave 128/255 and the corrected calculation gives 105/255. Godot’s combined source color there was (40, 87, 148), over an isolated border of (68, 150, 254). The background and border-occlusion calculations now use the same sheet-snapped card position.

The separate `--strip-edge filtered` controls peaked at 1/255 for both `128M` and `1024M`. Reproduce the eight-point measurements with `--corner-layer border`, `card` or `both` on the parked horizontal 0.79× strip-label fixture. Each run writes the two RGB samples per point to `corner-samples.json`.

### First terminal line after grid-origin correction

The right pane’s `Flat 2D fixture` line fell from 824 to 661 pixels above 8/255 at 0.79×. The original 160 × 100 crop at (642, 66) fell from 2,008 to 1,845. The whole `7M` card stayed at zero above threshold, with peak 2/255.

| Window-space measurement | Godot | GPUI before | GPUI after |
| --- | --- | --- | --- |
| First cell origin | (652.64, 151.15) | (653.50, 151.00) | (652.64, 151.15) |
| First glyph baseline y | 164.58 | 164.43 | 164.58 |
| Displayed F bounds, inclusive | (653, 155)–(658, 164) | (655, 155)–(659, 163) | (653, 155)–(658, 163) |

Both renderers used the server’s 10 × 22-point cell, a 17-point baseline, and insets of 12 points left and 38 top. GPUI positioned the grid from its layout-rounded child bounds inside the pane border. The renderer now paints from the fractional projected cell origin used for pointer and IME coordinates. The terminal clip accounts for the pane border separately.

The parked horizontal `--strip-label --zoom 0.79` fixture checks both projected cell coordinates and the baseline within 0.01 window point. It counts composited RGB differences in x=648–778, y=150–165, and measures the first F at luminance ≥160. With that ink cutoff the saved pre-change frame begins at y=155 in both renderers. GPUI’s corrected F still ends one row above Godot’s.

### First terminal glyph at native density

The first `F` now has matching inclusive ink bounds in the parked 0.79× horizontal fixture, (653, 155)–(658, 164) at luminance ≥160. Two fresh captures reproduced the regional counts below. Both renderers reported the pointer at (800, 400).

| Region, maximum RGB channel difference >8/255 | Before | After |
| --- | ---: | ---: |
| First F, x=652–659 and y=150–165 | 37 | 0 |
| First terminal line | 661 | 108 |
| 160 × 100 crop at (642, 66) | 1,845 | 1,292 |
| Whole `7M` status strip | 0 | 0 |

| Luminance across x=653–658 | Godot | GPUI before | GPUI after |
| --- | --- | --- | --- |
| y=163 | 166, 221, 117, 55, 48, 48 | 159, 182, 92, 47, 47, 47 | 165, 220, 115, 54, 47, 47 |
| y=164 | 143, 187, 102, 53, 47, 47 | 120, 134, 75, 46, 46, 46 | 141, 186, 100, 51, 46, 46 |

The first difference was at rasterization. Godot painted the 16-point F at a 32-pixel strike on the terminal surface. Its mask measured 14 × 23 with a top-left bearing of (+3, −23) from the baseline. GPUI originally rasterized at 25.28 pixels and produced a 12 × 18 mask with bearing (+2, −18). The last row had coverage in both displayed frames.

At the matching strike all 322 alpha bytes agreed. Replaying Godot’s saved F through GPUI at the verified pen on the window backing still gave luminance 122 at (654, 164). GPUI had resampled the glyph onto the Retina drawable before the terminal viewport filter. It now paints the clipped terminal at the sheet density and samples it on the window-aligned world grid. A Metal readback of the corrected terminal surface matched all 322 reference alpha bytes. The displayed pixel reached 186 against Godot’s 187, and the whole strip retained its 2/255 peak.

### First terminal line after fixed-width glyph placement

The parked 0.79× horizontal fixture now has zero pixels above 8/255 on `Flat 2D fixture`, down from 108. The line peaks at 3/255. The 160 × 100 crop fell from 1,292 to 1,184. The first-F regression region stayed at zero and the whole `7M` card peaked at 2/255.

| Region assigned by displayed pixel center | Before | After |
| --- | ---: | ---: |
| First cell, `F` | 2 | 0 |
| Second cell, `l` | 49 | 0 |
| Third cell, `a` | 57 | 0 |
| Each subsequent cell, including both spaces | 0 | 0 |
| Leading and trailing gaps | 0 | 0 |
| **Full line region** | **108** | **0** |

The partition uses the projected x-origin 652.64 and pitch 7.9. The two pixels assigned to the first cell were at x=660, y=155–156, on the filtered left edge of the neighboring `l`. The first-F regression region ends at x=659.

The third-cell baseline starts 40 native texels right of the first pen. Relative to that anchor, Godot’s `a` painted x=2–16 and y=−18 through −1. GPUI’s occupied x=0–14 over the same rows. Shifting GPUI’s coverage two texels right matched Godot’s 8-bit alpha at every sample in the 20 × 44 cell. The neighboring `l` matched after a one-texel shift.

GPUI’s fixed-width shaping kept natural glyph positions within one point of the requested grid. Fixed-width ASCII runs now place each shaped glyph at its source character’s cell. The capture reports all 15 cell counts and both outer gaps in `first_line_cells_with_outer_gaps`, and checks their sum against the independent line total.

### Right-pane header title at 0.79×

The displayed bounds of `Fixture` now match at luminance ≥160, x=653–717 and y=129–143 inclusive. The original title region (x=648–729, y=124–148) fell from 821 to 619 pixels above 8/255. Its peak channel difference fell from 215 to 62.

| Parked horizontal fixture | Title | Full crop | Remainder outside title, line and strip |
| --- | ---: | ---: | ---: |
| Original rendering | 821 | 1,184 | 363 |
| Matching font face and weight | 757 | 1,120 | 363 |
| Matching face, title inset, paragraph ascent and white ink | 619 | 982 | 363 |

Godot’s pane-header mod draws the title with the theme fallback, Open Sans SemiBold (600), at 20 points. The paragraph has a 22-point ascent and fills the 28-point title height. The first F pen projects from workspace (1808.00, 477.70) to window (651.06, 143.92). GPUI originally selected SF Bold (700) and placed the pen at (650.50, 144.74), in color #E4E7ED. Switching the face alone moved the baseline to 144.94 and reduced the title’s peak difference to 132.

GPUI now uses the bundled Open Sans SemiBold face for title fitting and painting, with white ink and Godot’s pane-relative (10, 1) title inset. The GPUI pen measured (651.00, 144.00) before rasterization. The terminal line and whole `7M` strip both stayed at zero pixels over threshold, with peaks of 3/255 and 2/255. The remaining 619 title pixels include differences inside the matched ink bounds. This comparison did not isolate their rasterization or viewport-filter contributions.

### Right-pane header title after workspace rasterization

The parked 0.79× horizontal fixture has zero title pixels above 8/255, down from 619. The title peaks at 4/255. The full crop fell from 982 to 363. The terminal line and whole `7M` strip stayed at zero above threshold, with respective peaks of 3/255 and 2/255.

| First F, native alpha | Godot | Original GPUI | Corrected GPUI |
| --- | ---: | ---: | ---: |
| Strike for 20-point face | 56 px | 40 px | 56 px |
| Ink mask | 23 × 40 | 17 × 29 | 23 × 40 |
| Top-left bearing from pen, native texels | (+5, −40) | (+3, −29) | (+5, −40) |
| Sum of 8-bit coverage | 110,275 | 62,511 | 110,275 |

Godot’s first pen was at window (651.06, 143.92), or workspace (1808.00, 477.6962). Original GPUI used window (651.00, 144.00), exactly (1302, 288) on its Retina backing. Godot reported 2.8× font oversampling and sampled the glyph on a workspace grid of 2.5316455 texels per displayed point. GPUI now uses the same light-hinted strike and workspace placement. All 920 bytes of the first F mask matched with the bearings applied.

For the downstream control, the fixture captured the linear workspace with the title visible and hidden, recovered white-ink alpha, and fed it to GPUI’s viewport filter at the recorded workspace coordinates. The replay had zero title pixels above 8/255 and peaked at 4/255 against Godot. GPUI’s independently generated title matched that replay within 1/255 per displayed channel. Use `--replay-title` with the parked `--scene horizontal --zoom 0.79 --strip-label` comparison to reproduce the control. The single-pane typing-zoom check also passed, with displayed title heights of 16, 35, 43 and 16 pixels.

### Straight top edge of the focused pane at 0.79×

Rows 121 and 122 of the right-pane crop now have zero pixels above 8/255, down from 154 and 156 respectively. The 160 × 100 crop at (642, 66) fell from 363 to 4. The four remaining pixels are on the curved upper-left edge at (646, 123), (645, 124), (646, 124) and (643, 128). Their peak difference is 14/255.

| Display row at x=800 | Godot RGB | Original GPUI RGB | Corrected GPUI RGB |
| --- | --- | --- | --- |
| 119 | 139, 177, 220 | 140, 179, 221 | 139, 177, 220 |
| 120 | 134, 170, 212 | 131, 166, 206 | 133, 171, 211 |
| 121 | 84, 104, 128 | 59, 69, 82 | 84, 104, 128 |
| 122 | 47, 51, 60 | 41, 44, 51 | 47, 51, 61 |
| 123 | 43, 46, 54 | 43, 47, 55 | 43, 46, 54 |

At workspace column 2186 the panel begins at texel row 420, projecting to window y=121.13. Godot’s top stroke is disabled on this outer tiled edge. Row 419 contains only the blue shadow, with premultiplied linear RGBA (0.22351, 0.48804, 0.82617, 0.82617). Row 420 contains only pane fill (0.01804, 0.02141, 0.02917, 0.84961). Hiding the panel style cleared row 420 while preserving row 419. GPUI originally filtered the indicator first and painted a separate pane background over the resulting edge. With that background hidden, window pixel (800, 121) brightened to (100, 120, 145).

GPUI now samples the focused panel’s fill, stroke and indicator transmission on the same workspace grid. The corrected prefilter calculation agreed with the Godot readback within 0.00049 per linear RGBA component across 24 texels. The title, first terminal line and whole `7M` strip retained zero pixels above threshold. Add `--pane-edge-profile` to the parked 0.79× horizontal strip-label comparison to capture both source profiles and the per-row counts.

### Curved upper-left pane edge at 0.79×

Two corrected horizontal captures have zero pixels above 8/255 across the 160 × 100 crop, down from four. The crop peak fell from 14/255 to 5/255. Both straight-edge rows, the title, the first terminal line and the whole status strip retained zero pixels above threshold.

| Display pixel | Godot RGB | GPUI before | GPUI after |
| --- | --- | --- | --- |
| (646, 123), tied worst | 108, 137, 171 | 101, 127, 157 | 108, 137, 170 |
| (647, 123), adjacent passing pixel | 67, 80, 97 | 63, 73, 90 | 67, 79, 98 |
| (645, 124) | 112, 142, 176 | 104, 131, 162 | 113, 143, 176 |
| (646, 124) | 64, 75, 91 | 58, 67, 81 | 64, 75, 91 |
| (643, 128) | 102, 128, 159 | 96, 120, 149 | 102, 129, 159 |

At (646, 123), the largest tap across both bilinear filters gives workspace texel (1797, 426) a weight of 0.295. Godot’s white-fill/black-stroke control measures 0.254 fill and 0.746 stroke there. GPUI previously gave it full fill. The corrected values are 0.256 and 0.744. Both shadow samples are transparent. At texel (1795, 426), weight 0.171, Godot’s underlying premultiplied linear shadow is (0.229, 0.499, 0.846, 0.846), versus GPUI’s (0.229, 0.500, 0.848, 0.848). Godot leaves the shadow exposed there; GPUI originally painted 0.448 stroke coverage over it.

At the adjacent passing pixel (647, 123), the largest tap instead lands on (1799, 426), with weight 0.427. Both renderers give that texel full fill and zero shadow. The mixed texel at (1797, 426) contributes only 0.059 at this pixel.

GPUI had treated the left stroke and the unstroked top as a uniform circular inset. Its curved fill and stroke now follow Godot’s eight segments per quarter circle, with separate insets for the two adjacent sides and a feather width derived from viewport oversampling. The parked `--pane-edge-profile` fixture saves the combined, exposed-shadow and white-fill/black-stroke workspace samples, plus GPUI’s coverage values.

### Bottom-right status-line crop at 0.79×

The workspace prefix keycap accounts for 563 of the 816 pixels above 8/255 (69.0%) in the crop x=1120–1279, y=700–799. Both corrected captures produced the same partition.

| Visible element | Columns containing above-threshold pixels | Count |
| --- | --- | ---: |
| Workspace prefix keycap | 1180–1213 | 563 |
| Adaptive zoom icon | 1236–1255 | 220 |
| Rounded right end of the status line | 1263–1271 | 33 |

Both renderers display the same `⌃A` chord. The visible keycap, including its outline, is 29 × 19 pixels in both. Godot spans (1180, 769)–(1208, 787), and GPUI spans (1184, 768)–(1212, 786). The adaptive zoom icon is 15 × 15 in both and also starts four pixels farther right in GPUI, at (1240, 770) versus Godot’s (1236, 770). Bounds are inclusive and use a maximum channel difference above 8/255 from each renderer’s own adjacent bar background at (1160, 777). These are painted bounds; the captures do not establish the layout or hit rectangles.

### Status-line control placement

Matching the dock content margins reduced the bottom-right crop from 816 to 278 pixels above 8/255. Both captures used a 1280 × 800 horizontal split at 0.79× with the pointer parked at (800, 400).

| Region | Before | After |
| --- | ---: | ---: |
| Prefix keycap | 563 | 118 |
| Adaptive zoom icon | 220 | 127 |
| Rounded right edge | 33 | 33 |
| Full crop | 816 | 278 |
| Full frame | 3,859 | 3,129 |

The bar’s exclusive right edge was x=1272 in both renderers. Godot inset the mod content by 4 px to x=1268. GPUI originally laid it out to x=1272. The shared status-line script then applied 10 px of trailing padding in both. The prefix and zoom hit slots moved from x=1179 and 1234 to Godot’s x=1175 and 1230. Their sizes are 39 × 22 and 28 × 22 respectively.

Both slots began at y=767 before and after. GPUI originally centered their children within a 29 px mod layout. Matching Godot’s 24 px inner layout moved the 17 px keycap box from 2 to 3 px below its slot top after layout rounding. The outer painted bar retains its extra pixel toward the workspace. Both renderers now paint the keycap at (1180, 769)–(1208, 787) and the zoom icon at (1236, 770)–(1250, 784), inclusive. The earlier right-pane crop still has zero pixels above threshold.

### Adaptive zoom icon at 0.79×

The corrected 2× status-line icon has 52 displayed pixels above 8/255, down from 127. The 160 × 100 bottom-right crop fell from 278 to 203. Both windows measured 1280 × 800 with the pointer at (800, 400).

| Region | Original GPUI | Godot texture replayed directly | Corrected GPUI |
| --- | ---: | ---: | ---: |
| Adaptive zoom icon | 127 | 131 | 52 |
| Prefix keycap | 118 | 118 | 118 |
| Rounded right edge | 33 | 33 | 33 |
| Full crop | 278 | 282 | 203 |

Both paths use the same white-stroke `mods/icons/zoom-in.svg` and active tint `#c6a0f6`. Godot rasterizes a 32 × 32 RGBA texture. GPUI originally rasterized at 64 × 64 and retained only alpha. On a 32 × 32 grid, both engines' native masks occupy x=2–29 and y=2–29 inclusive, but 124 alpha samples differ above 8/255 (peak 46). Box-averaging the production 64 × 64 mask onto that grid leaves 86 samples above threshold.

Godot samples the texture into its 1280 × 800 root before Retina presentation. The icon slot starts at (1236, 770) and spans 16 × 16 root pixels. Averaging the four straight RGBA texels at each pixel center, tinting, and blending over the adjacent root background predicts every measured root RGB channel within 1/255. Directly painting the saved texture at the same slot in GPUI left 131 displayed differences. The 2× status-line painter now uses a generated icon that includes the root sampling step and filters the premultiplied result for presentation. The mod still supplies the live tint. Regenerate the asset from the repo root with `godot --headless --script frontends/gpui/assets/status_zoom_icon.gd`.

The displayed peak fell from 42/255 to 23/255. Pixel (1244, 782) reaches that peak. The full frame has 3,045 pixels above threshold and the earlier right-pane crop still has zero. The macOS fixture explicitly presents the settled camera before capture when the window's display link is paused.

### Adaptive zoom icon on the Retina backing

Repeating each root pixel in a 2 × 2 block removed all 52 above-threshold pixels in the adaptive zoom icon. The 0.79× horizontal fixture has 151 pixels above 8/255 in the bottom-right crop, including 118 in the prefix keycap and 33 at the rounded edge.

Pixel (1244, 782) corresponds to root texel (8, 12) in the icon slot. Godot’s saved root has opaque RGB (198, 160, 246) there. Its immediate vertical neighbors both have premultiplied RGBA (45, 42, 55, 248). The GPUI asset generator blended those neighbors into the backing. The original GPUI Metal drawable contained (158, 130, 197), (160, 131, 198), (159, 130, 198), and (154, 126, 191) at physical x=2488–2489, y=1564–1565, in row order. Godot’s physical window capture repeats a single RGB value across each 2 × 2 block throughout the 32 × 32 icon.

| GPUI input and sampling | Physical window RGB at (2488, 1564) | Displayed RGB at (1244, 782) | Icon pixels above 8/255 | Crop pixels above 8/255 |
| --- | --- | --- | ---: | ---: |
| Original production, bilinear | 154, 131, 192 | 141, 120, 176 | 52 | 203 |
| Saved composited Godot root, bilinear | 154, 131, 194 | 142, 121, 178 | 46 | 197 |
| Same root, nearest | 192, 161, 240 | 159, 134, 198 | 0 | 151 |
| Corrected production, nearest | 192, 161, 240 | 159, 134, 198 | 0 | 151 |

The replay includes the bar background and preserves the saved root alpha through resampling. With nearest sampling, all four GPUI drawable texels equal the opaque Godot root texel. All four physical window pixels then match Godot’s (192, 161, 240). The final 1280 × 800 Godot capture reads (160, 135, 199), within 1/255 of corrected GPUI at that point. Across the icon region the displayed peak fell from 23/255 to 7/255.

### Prefix keycap text on the Retina backing

Correcting the keycap text slot and glyph placement reduced the displayed keycap count from 118 to 89 pixels above 8/255 at 0.79×. The 160 × 100 bottom-right crop fell from 151 to 122. The pointer was parked at (800, 400).

| Keycap component | Before | After |
| --- | ---: | ---: |
| `⌃A` glyphs | 80 | 51 |
| Keycap outline | 38 | 38 |
| Interior background | 0 | 0 |
| **Keycap total** | **118** | **89** |

A transparent-text control preserved the chord, hit slots, outline, and bar. The 80 original glyph differences changed when ink was hidden. The other 38 lay on the outline, including its antialiased corners. The separate status-bar rounded edge contributed 33 pixels in both captures, and the adaptive zoom icon contributed zero.

At (1197, 775) on the left stroke of the A, Godot’s logical root contained RGBA (126, 133, 146, 254), versus (33, 34, 40, 247) with the glyphs hidden. Its four physical window pixels were all RGB (128, 133, 146). GPUI’s original Metal readback showed only the bar background (33, 34, 40) across those four pixels. The displayed RGB was (110, 114, 126) in Godot and (38, 39, 45) in GPUI, a peak channel difference of 81.

Godot shaped the 11-point chord with Lucida Grande Regular glyph 946 and Open Sans SemiBold glyph 36, with advances of 8.75 and 7.265625 points. GPUI originally measured with the system UI font. Matching the faces alone left GPUI with a 15-point text slot starting at y=771. Rounding ascent and descent separately reproduces Godot’s 16-point slot starting at y=770 and its baseline at y=782. GPUI now uses those metrics for the prefix and paints the bundled glyph on the logical root grid. The corrected displayed RGB at (1197, 775) is (92, 96, 105), reducing its difference to 21. The largest remaining glyph difference is 24/255 at (1190, 774) on the control symbol.

### Prefix glyph masks at the 782-point baseline

Both prefix glyphs now have zero displayed pixels above 8/255 in the 0.79× horizontal fixture on macOS Retina. The bottom-right crop fell from 122 to 71 in two corrected captures with the pointer at (800, 400).

| Region | Before | After |
| --- | ---: | ---: |
| Lucida Grande control symbol | 21 | 0 |
| Open Sans SemiBold A | 30 | 0 |
| Keycap outline | 38 | 38 |
| Adaptive zoom icon | 0 | 0 |
| Status bar rounded edge | 33 | 33 |

The control symbol (glyph 946) starts at pen (1186, 782) with zero fractional offset. Godot’s 1× mask is 7 × 4 with bearing (+1, −8) from that pen. GPUI used a 14 × 8 native mask with backing-pixel bearing (+2, −16). At (1190, 774), Godot’s logical mask coverage is 175/255. The four original GPUI backing samples are 228, 134, 255 and 255 in row order. The final displayed RGB changed from (106, 111, 122) to (83, 86, 95), against Godot’s (86, 90, 98).

The A (glyph 36) already used FreeType at 1×. GPUI rounded its shaped x=1194.744 to 1195 and drew an 8 × 8 mask with bearing (0, −8). Godot’s preceding advance is 8.75 points. Applying a 48/64-pixel horizontal shift to the outline produces a 9 × 8 mask anchored at x=1194 with the same bearing. At the measured origins, the two light-hinted FreeType masks reproduce the saved composited Godot root RGB for each glyph exactly.

Replaying the saved composited patch, including the bar under the glyphs, through GPUI’s Retina image painter brought all 51 original mismatches within 6/255. Production now resolves the system fallback face for logical-grid rasterization and retains the quarter-pixel pen phase when loading each glyph. The outline and the bar edge account for all 71 remaining crop pixels.

### Prefix keycap outline on the Retina backing

The corrected outline has zero pixels above 8/255 across its matched 29 × 19 displayed bounds. The bottom-right crop fell from 71 to 33. Both glyphs and the adaptive zoom icon retained zero. All remaining differences in the crop lie on the rounded right edge of the status bar.

| Outline region | Before | After |
| --- | ---: | ---: |
| Upper-left corner | 14 | 0 |
| Upper-right corner | 7 | 0 |
| Lower-left corner | 10 | 0 |
| Lower-right corner | 7 | 0 |
| Straight sides | 0 | 0 |

The 27 × 17 logical border starts at (1181, 770). The corner regions include the antialiasing fringe at the ends of the straight runs. At the worst pixel, (1182, 784), Godot’s root RGBA was (78, 82, 92, 250). Its stroke RGB was (139, 147, 161) over background (33, 34, 40), giving 42.6% modeled coverage. GPUI’s four original Metal backing samples were (37, 38, 44), (33, 34, 40), (66, 69, 77) and (33, 34, 40). Their red-channel coverage averaged 8.7%. A straight top-edge sample at (1195, 770) had the same full stroke RGB in both renderers.

Replaying the saved composited, glyph-free logical outline below the live glyphs, with each pixel repeated 2 × 2, removed all 38 differences. The production painter now evaluates the one-point stroke on the logical grid. It uses the shared eight-segment quarter-circle geometry and the inset reference ring used by Godot’s StyleBoxFlat. The modeled composite matched the saved glyph-free logical keycap within 1/255. At (1182, 784), the displayed GPUI RGB changed from (52, 54, 61) to (78, 82, 91), against Godot’s (82, 85, 94). The maximum channel difference there fell from 33/255 to 4/255.

### Status bar rounded edge at 0.79×

The last 33 pixels above 8/255 in the bottom-right 160 × 100 crop disappeared after matching the bar’s corner geometry and raster grid. The complete prefix keycap and the adaptive zoom icon each retained zero. The crop peak is 8/255 and the right-edge peak is 7/255.

| Displayed pixel | Godot RGB | Original GPUI RGB | Corrected GPUI RGB | Before → after peak difference |
| --- | --- | --- | --- | --- |
| (1269, 764), tied worst | 66, 69, 77 | 36, 38, 43 | 66, 69, 77 | 34 → 0 |
| (1270, 765), tied worst | 66, 69, 77 | 36, 38, 43 | 66, 69, 77 | 34 → 0 |
| (1271, 765), adjacent passing pixel | 65, 68, 76 | 57, 60, 68 | 65, 68, 76 | 8 → 0 |

The Godot dock surface occupied (60, 764)–(1272, 792), with exclusive right and bottom bounds, an 8-point radius, eight segments per quarter circle, and fill RGBA (32, 33, 38, 204). The inner panel was transparent. Both (1270, 765) and (1271, 765) had zero fill coverage on the logical grid. The combined root and the isolated background at each read premultiplied RGBA (36, 40, 48, 217). The fully covered interior at (1260, 770) read (33, 34, 40, 247).

At the worst pixel Godot repeated the exposed backdrop across all four physical samples, each RGB (65, 68, 76). GPUI’s original Metal readback had three fully filled samples of (33, 34, 40, 255) and one partially filled sample of (35, 38, 45, 255). At the adjacent passing pixel, three GPUI samples showed the backdrop and one was partially filled. The coverage difference was already present in the backing.

The 2× macOS painter now samples the 28-point-high bar on the logical grid, using the same segmented corner geometry as the keycap. The straight top fringe extends to the corner tangents. The bar keeps its configured fill and opacity, and each logical sample covers a 2 × 2 backing block. The matched captures used a 1280 × 800 window with the pointer parked at (800, 400).

### Top-left controls at 0.79×

Both corrected horizontal captures had 671 pixels above 8/255 in the 160 × 100 crop at (31, 8). The active tab label accounted for 544 (81.1%). The dropdown chevron accounted for 67, the tab’s curved left edge for 27, the vertical divider at x=107 for 20, and the top edge of the dark control below the tab strip for 13. All 13 lower-edge pixels were on y=49.

Both renderers displayed `1: Fixture` on the same RGB (65, 68, 76) background. Counting ink where any channel differed from the background by more than 8, the inclusive Godot bounds were (128, 19)–(190, 31), 63 × 13 pixels. GPUI’s were (129, 17)–(187, 28), 59 × 12 pixels. Both captures gave the same bounds and counts.

### Active tab label at 0.79×

The original 160 × 100 crop at (31, 8) fell from 671 to 515 pixels above 8/255. The active tab label accounted for the entire reduction, from 544 to 388. Measuring through x=329, before the Close button, confirmed that the original crop included the full label in both baseline captures.

| Renderer and change | Face at 14 points | First pen (x, baseline y) | Inclusive displayed ink bounds | Full label / original-crop label / original crop above 8 |
| --- | --- | --- | --- | --- |
| Godot reference | Open Sans SemiBold, 600 | 127, 30 | (128, 19)–(190, 31) | — |
| Original GPUI | macOS system UI, regular 400 | 129, 28.117 | (129, 17)–(187, 28) | 544 / 544 / 671 |
| GPUI with matching face | Open Sans SemiBold, 600 | 129, 28.257 | (130, 17)–(191, 28) | 589 / 583 / 710 |
| GPUI with matching face and tab geometry | Open Sans SemiBold, 600 | 127, 30.257 | (128, 19)–(189, 30) | 388 / 388 / 515 |

Godot’s button occupied (117, 8) with size 240 × 34. Its left inset was 10, its top and bottom insets were 5, and its font ascent/descent were 15/5. Centering that 20-point line gives baseline y=30. GPUI now fits and paints the caption with the same face and places it in the 34-point tab slot with the same wide-tab left inset. The first ink pixel matches. The displayed label is still one pixel narrower and one pixel shorter. The full frame had 2,656 pixels above threshold, down from 2,810.

### Active tab baseline and final glyph at 0.79×

The corrected label reached x=190 and y=31. In the original crop at (31, 8), 216 label pixels and 343 total pixels exceeded 8/255. Both counts fell by 172. Ink bounds below include the foreground and any outline more than 8/255 from the local background.

| GPUI capture | Full ink bounds, inclusive | Label above 8 | Original crop above 8 |
| --- | --- | ---: | ---: |
| Original, baseline 30.257 | (128, 19)–(189, 30) | 388 | 515 |
| Baseline 30.000 only | (128, 19)–(189, 30) | 381 | 508 |
| Logical-grid fill at 30.000, original tint | (128, 18)–(189, 30) | 338 | 465 |
| Logical-grid fill with pressed white and rounded black stroke | (127, 18)–(190, 31) | 216 | 343 |
| Godot reference | (128, 19)–(190, 31) | — | — |

The final `e` was glyph 72. Godot shaped its pen at x=182.015625 and GPUI at x=182.02246. Both selected zero horizontal phase on their respective mask grids. Godot’s fill had an 8 × 8 logical mask, bearing (0, −8), with summed alpha 7,436. GPUI’s original CoreGraphics mask had 14 × 17 backing samples at 2×, bearing (+1, −16) in backing pixels and summed alpha 33,266. Its new 1× light-hinted mask matched all 64 Godot alpha samples exactly.

The original Godot rightmost above-threshold sample was (190, 28). Its logical root pixel was exposed background, premultiplied RGBA (36, 40, 48, 217). The displayed pixel was RGB (56, 60, 67) against (65, 68, 76). Removing only the outline changed that displayed sample to (62, 66, 73), within threshold. A different bright fringe at (190, 25) then exceeded threshold, and the label bottom moved from y=31 to y=30. The edge reflects presentation of neighboring glyph and outline coverage.

GPUI now centers the rounded font metrics on a whole-point baseline for fitted monochrome Retina tab captions, draws the logical outline, then paints the glyphs. The pressed tab uses white. Godot’s two-unit outline corresponds to a half-point FreeType stroke radius with rounded joins and black at 80% opacity. Corrected GPUI still has above-threshold coverage one row higher and one column farther left than Godot.

### Active tab fill and outline at 0.79×

The Metal monochrome glyph pipeline now uses source-over destination alpha. The full active tab label matches within 1/255 and the original crop at (31, 8) falls from 343 to 127 pixels above 8/255. Both renderers’ inclusive ink bounds are (128, 19)–(190, 31).

| Capture at baseline y=30 | Godot bounds | GPUI bounds | Label above 8/255 | Original crop above 8/255 |
| --- | --- | --- | ---: | ---: |
| Fill alone, before correction | (127, 18)–(190, 30) | (127, 18)–(189, 30) | 118 | 245 |
| Fill and outline, before correction | (128, 19)–(190, 31) | (127, 18)–(190, 31) | 216 | 343 |
| Fill and outline, corrected | (128, 19)–(190, 31) | (128, 19)–(190, 31) | 0 | 127 |

In the fill-only control, both renderers reached their left edge at (127, 22) on the numeral and their top edge at (151, 18) and (152, 18) on the dotted i. With the outline restored, GPUI’s logical stroke mask for the numeral had coverage 11/255 at (127, 21), and the i had 99/255 at (151, 18). Both samples had zero fill. Applying those strokes at their recorded positions with black at 80% opacity reproduced Godot’s premultiplied RGB. The first difference in the Metal readback was alpha.

| Logical sample | Godot premultiplied RGBA | GPUI backing before | GPUI backing after |
| --- | --- | --- | --- |
| (127, 21), numeral outline | 35, 39, 46, 218 | 35, 39, 46, 226 | 35, 39, 46, 218 |
| (151, 18), dotted i outline | 25, 28, 33, 229 | 25, 28, 33, 255 | 25, 28, 33, 229 |
| (180, 14), adjacent backdrop | 36, 40, 48, 217 | 36, 40, 48, 217 | 36, 40, 48, 217 |

GPUI was adding glyph alpha to the existing destination alpha and clamping at 255. Weighting destination alpha by one minus source alpha gives the correct contribution from the translucent backdrop when macOS presents the window. The correction applies to monochrome sprites and preserves their RGB blend and glyph placement.

### All-tabs chevron at 0.79×

The GPUI dropdown now displays the white rounded path used by Godot’s All Tabs button. In the parked-pointer horizontal fixture, the chevron went from 67 pixels above 8/255 to zero. The original 160 × 100 crop went from 127 to 64. The active tab label stayed at zero, with peak difference 1/255.

Godot centers a 16-point icon in a 28-point button at (81, 11). GPUI previously painted a text glyph whose displayed ink spanned (96, 22)–(102, 27). Both renderers now span (89, 21)–(100, 28), inclusive. At (94, 26), the Godot icon mask has full coverage. The original GPUI Metal backing contained only the opaque bar color, RGBA (32, 36, 44, 255), across all four Retina samples. After the change, both windows displayed RGB (250, 251, 251) at that point.

### Active tab opening at 0.79×

The curved left edge fell from 27 pixels above 8/255 to zero, with a peak difference of 3/255. The original 160 × 100 crop fell from 64 to 37. The chevron and active label both stayed at zero above threshold. Both windows recorded the pointer at (800, 400) before and after capture.

GPUI now samples the 12-point circular top corners and 10-point outward-curving feet on the logical grid. Partially covered frame pixels use source-over blending. At y=10 and x=120 through 123, the Godot root alpha values were 255, 240, 219 and 217. All four Retina samples at each point matched its reference alpha in three successive GPUI Metal frames. Both displayed windows also matched in RGB at all four points.

### Tab viewport clip edge at 0.79×

The viewport clip starts at x=107 in the parked-pointer fixture. Both renderers evaluate the active-tab distance gradient before applying the clip. Previously a fragment inside the viewport could sample an unrelated value outside it, producing a vertical line beside the All Tabs button.

In both 1280 × 800 window captures, column 107 matches its left neighbor from y=0 through y=39. The rounded foot of the active tab remains visible at the bottom of the strip.

### Dock panel top fringe at 0.79×

The dock panel’s straight top fringe spans x=16…43 at y=49, between the two corner tangents. In the parked-pointer capture, all 28 pixels now agree within 1/255. Previously all 28 exceeded 8/255. Thirteen lie inside the original crop, whose count fell from 17 to four.

The 2× macOS painter derives the fringe from each docked translucent panel’s measured bounds and rounded radius when backdrop blur is enabled. It writes opaque alpha while preserving the underlying premultiplied RGB. All four backing samples at (42, 49) read RGBA (36, 40, 48, 255) in three successive Metal frames, matching the Godot root. The dark interior begins at y=50.

### Native window controls at 0.79×

The original 160 × 100 logical crop now has zero pixels above 8/255, down from four. The macOS main window starts borderless, sets sRGB, and applies its requested titlebar style before GPUI attaches the content view. AppKit generated the same 44 × 44, 8-bit sRGB minimize-button source as Godot, byte for byte. The displayed native pixel at (73, 50) matched RGB (167, 93, 33).

The three controls retained their 14 × 14-point frames. Compared with the previous GPUI capture, every RGBA pixel outside the three native control artwork bounds was identical at both 1280 × 800 and 2560 × 1600. Against Godot, the corresponding native-resolution crop still had ten pixels above threshold, all below the controls.

### Dock panel corners on the Retina backing at 0.79×

The original 160 × 100 logical crop now has zero pixels above 8/255 at both capture resolutions. The native 320 × 200 crop previously had ten. The peak RGB difference is now 2/255 at each resolution.

The status surface and docked panels share a logical-pixel coverage calculation. For a translucent panel with blur enabled, GPUI samples the window backdrop at the panel’s configured radius and mixes the panel tint using its opacity and corner coverage. Godot reported coverage of 0.5804 and panel opacity of 0.8 at (50, 53). All four corresponding Retina samples read premultiplied RGBA (34, 37, 43, 252) in three consecutive GPUI Metal frames, matching the Godot root pixel.

### Compact Sessions content inset at 0.79×

The side-docked Sessions panel retains its 44 × 367 frame at (8, 425). A four-point vertical inset places its 44 × 359 script view at (8, 429) and its 16 × 16 Apple icon at (22, 434), matching Godot. Compact horizontal rows use a two-point vertical inset. Both use the full content width.

In the 160 × 100 region starting at (0, 431), the count above 8/255 fell from 629 to 168. The numeral now spans y=462…473 in both windows. GPUI ink spans x=27…32 and Godot ink spans x=26…32, using a threshold of 8/255 above the same-row background.

### Blurred dock panel left edge

The parked-pointer comparison at 0.79× found zero pixels above 8/255 on
column `x=7` across both panels, down from 702. The peak difference on that
column was 2/255. The Sessions crop at `(0,431)`, size 160 × 100, went from
168 to 70 pixels above threshold. All 98 corrected pixels were on the edge.

At logical `y=500`, all four Retina samples per point gave the following
premultiplied RGBA in the GPUI backing.

| Logical x | RGBA |
| --- | --- |
| 6 | (36, 40, 48, 217) |
| 7 | (36, 40, 48, 255) |
| 8 | (33, 34, 40, 247) |

### Compact Sessions numeral at 0.79×

The compact row requests 14-point text at the inherited weight of 400. Godot
selects its theme fallback, Open Sans SemiBold (600). Its measured text slot
starts at x=26 and the shaped numeral has zero x offset and an 8-point
advance. GPUI originally painted SF Regular (`.SFNS-Regular`, 400) with the glyph pen at
x=27. The inclusive ink bounds are x=26…32 for Godot and x=27…32 for GPUI.
Both cover y=462…473. The numeral accounts for 46 pixels above 8/255, with
a peak of 72/255 at (29,466). The trace establishes the face and pen
differences; their individual contributions have not been measured.

The macOS compact Sessions panel now measures and paints with the bundled
Open Sans SemiBold while retaining the 14-point, weight-400 request. GPUI
shaped glyph 20 with an advance of 8.004883 points (Godot 8.0), and the
parked-pointer trace placed its pen at x=26. The existing bundled-font
measurer rounds the layout width up to 9 points. No pen offset was added.

The numeral count above 8/255 fell from 46 to 41 and the Sessions crop from
70 to 65. At (29,466), the maximum channel difference fell from 72 to 7/255.
The new peak was 76/255 at (27,464). GPUI ink spanned x=26…31 and y=462…472,
one pixel short of Godot on the right and bottom at the same ink threshold.

At (27,464), the settled glyph-20 masks give the following measurements.
Bearings are relative to the raster pen, with positive y downward.

| Renderer | Baseline y (points) | Bitmap and top-left bearing (mask pixels) | Source coordinates | Alpha /255, in row order |
| --- | ---: | --- | --- | --- |
| Godot, 1× logical atlas | 473 | 7 × 12, (0, −11) | (1,2) | 28 on all four Retina samples |
| GPUI, 2× CoreGraphics | 472.53116 | 9 × 20, (+2, −20) | x=0…1, y=3…4 | 41, 215 / 236, 255 |

Reconstructing the native red channel from each mask over the selected row
reproduced every sample inside its bitmap exactly. Moving the GPUI bitmap
down one physical row puts its raster pen at Godot’s baseline. The same block
then reads 0, 13 / 41, 215. The vertical offset contributes to the error, and
matching its raster pen still leaves different coverage within the block.

Compact Sessions text on macOS now uses the same logical-grid glyph painter
as the prefix keycap. The settled numeral pen is (26,473). GPUI stores the
5 × 10 ink mask at bearing (+1,−10). Adding the reference atlas’s single
transparent border gives a byte-identical 7 × 12 mask at (0,−11). At reference
mask coordinate (1,2), alpha is 28/255 and all four native display samples
at logical (27,464) are RGB (68,70,75) in both renderers.

The numeral region fell from 41 pixels above 8/255 to zero, with a peak
RGB difference of zero at 1×. The Sessions crop fell from 65 to 24.

### Compact Sessions Apple icon at 0.79×

The 16-point icon starts at (22,434) in both windows. Native (53,877) is
device-local (9,9), the lower-right sample of logical (4,4). Replaying
the shared SVG through each rasterizer gave the following source alpha
values, listed from the top row to the bottom row.

| Renderer | Source raster | Source texels (inclusive) | Alpha /255 | Filtered alpha /255 | Native displayed RGB |
| --- | --- | --- | --- | ---: | --- |
| Godot | 32 × 32 RGBA | x and y 8…9 | 0, 0 / 130, 213 | 85.75 | (49,51,57) |
| GPUI | 64 × 64 alpha | x and y 18…19 | 159, 239 / 255, 255 | 227 | (129,135,148) |

Godot filters straight RGB and alpha separately at the logical pixel center.
The upper two texels are transparent black and the lower two are white,
giving 50% white before tinting. All four physical samples repeat the result.
GPUI linearly samples its alpha-only atlas at each physical pixel center and
applies the full tint. Using the same measured backdrop and solid ink, these
sampling rules reproduce every native RGB channel of the 32 × 32 displayed
icon within 1/255 in each renderer.

The compact macOS Sessions painter now uses a generated 32 × 32 RGBA
raster of the shared Apple SVG. The generator averages straight RGBA over
each 2 × 2 block, rounds to the nearest byte and repeats the result for
Retina presentation. GPUI applies the live tint. Its Metal image pipeline
uses source-over destination alpha when compositing over the translucent dock.

At icon-local (4,4), the filtered source is 50% white with alpha 85.75/255.
All four native samples displayed RGB (49,51,57) in both windows. The icon
fell from 24 to zero pixels above 8/255 at 1× and from 137 to zero at 2×,
with a peak difference of 1/255 at both resolutions. The Sessions numeral
matched exactly at both resolutions. The full Sessions crop had zero pixels
above threshold at 1× and 12 at 2×, all outside the icon.

### Selected Sessions row corner at 0.79×

Logical (51,475) lies inside the lower-right curve of the selected row.
Godot’s logical root stores RGBA (41,43,49,252). The native capture displays
RGB (44,45,51) at all four corresponding physical pixels. Two GPUI Metal
readbacks agreed on the following premultiplied RGBA values before composition.

| Physical pixel | GPUI backing RGBA | GPUI displayed RGB |
| --- | --- | --- |
| (102,950) | (48,50,56,255) | (48,50,55) |
| (103,950) | (38,40,46,255) | (38,40,45) |
| (102,951) | (48,50,56,255) | (48,50,55) |
| (103,951) | (34,35,41,255) | (34,35,40) |

The native coverage variation and the destination alpha difference are
already present in the backing. Godot paints the rounded row into the
logical root with StyleBoxFlat. GPUI paints a rounded background on the
Retina grid. The full crop has zero differences above 8/255 at 1× and 12
at 2×, three at each corner.

The macOS Retina compact panel now samples the authored rounded row fill at
logical pixel centers and composites the covered tint with source-over alpha.
Across the full Sessions crop, the native count above 8/255 fell from 12 to
zero. The logical count remained zero. Peak displayed RGB difference was
1/255 at both resolutions.

At (51,475), both Metal readbacks gave premultiplied RGBA (41,43,49,251)
on all four samples, versus (41,43,49,252) in the Godot root. The displayed
GPUI block was RGB (44,46,51), versus (44,45,51) for Godot. On the straight
panel interior at (50,481), beneath the row’s lower edge, GPUI backing alpha
was 247 versus Godot’s 248. Two fixture variations of the backdrop blur
left the row sample at alpha 251. The production change is confined to
logical-grid painting and source-over blending of the row fill.

### Status-line session name at 0.79×

Logical (119,778) lies within the final `n` of the 13-point session name
`main` in both windows (mod hit key `session/1/0`). The displayed RGB was
(205,205,208) in Godot and (18,19,24) in GPUI. The sibling Apple icon
occupies the same (74,771), 14 × 14 slot in both.

| Global logical bounds | Godot | GPUI |
| --- | --- | --- |
| Session group, origin and size | (74,769), 73 × 18 | (74,770), 69 × 16 |
| Session name, origin and size | (94,769), 32 × 18 | (94,770), 29 × 16 |
| Name ink, inclusive x and y | 94…125, 772…783 | 94…122, 773…783 |
| Following session ID, origin and size | (132,769), 15 × 18 | (129,770), 14 × 16 |

Ink bounds use a channel more than 8/255 brighter than the same-row bar
background. Both layouts leave six points between the name and ID. The
three-point name-width difference carries through to the ID’s start.

The 13-point `main` run starts at x=94 in both renderers. Godot’s
theme-fallback paragraph resolves all four glyphs to Open Sans SemiBold
(weight 600), with baseline y=783. GPUI’s CoreText run resolves all four to
SF Regular (`.SFNS-Regular`, weight 400). The settled glyph paint calls
give baseline y=783.3631.

| Cumulative advance from x=94 (points) | Godot | GPUI |
| --- | ---: | ---: |
| m | 12.40625 | 11.23535 |
| ma | 19.95313 | 18.33203 |
| mai | 23.57813 | 21.46777 |
| main | 31.84375 | 28.97705 |

The first glyph already contributes 1.17090 points of the final 2.86670-point
width difference. The respective layout slots are 32 and 29 points wide.

The status-line name now has an explicit element ID. On macOS, GPUI uses
the bundled Open Sans SemiBold for its measurement and painting. A fitting
single-line name uses the logical-grid painter. Overflowing names use the
normal truncating text element with the same font family.

In the parked-pointer fixture, the settled `main` slot was (94,769), 32 × 18,
with baseline y=783. The unchanged six-point gap put `$1` at x=132 in both
windows. The name went from 273 to zero pixels above 8/255 (peak 8/255).
At (119,778), GPUI displayed RGB (204,204,208) and Godot (205,205,208).
The 160 × 100 crop starting at (0,685) went from 460 to 154 above threshold.

### Status-line session ID at 0.79×

Godot shapes `$1` at 13 points in Open Sans SemiBold (600). In the measured
15-point slot the glyph pens are (132,783) and (139.4375,783), with total
advance 14.875 points. GPUI shapes the same string in SF Regular
(`.SFNS-Regular`, 400). The first advance is 8.112305 points, so the
unwrapped second pen would start at x=140.112305.

The GPUI run is 14.066406 points wide in a 14-point slot. The paint trace
records a wrap before glyph 1: the settled dollar pen is (132,783.3631)
and the numeral pen is (132,800.2631), one 16.9-point line lower. The
session-group clip ends at y=787, leaving the numeral outside the visible
strip. The ID region contains 120 pixels above 8/255, including three at
x=131 just outside the text slot. At (143,775) the displayed RGB values
are (152,154,162) for Godot and (33,34,39) for GPUI.

The status-line ID now has a stable `session-id` element key and shares
the name’s 13-point Open Sans SemiBold measurement and logical-grid painter
on macOS. The parked-pointer fixture places the ID slot at (132,769),
15 × 18. GPUI supplies glyph pens (132,783) and (139.4331,783), versus
(132,783) and (139.4375,783) in Godot.

The ID region fell from 120 to zero displayed pixels above 8/255 at 1×,
with a peak difference of 7/255. At (143,775), GPUI displays (151,153,162)
and Godot (152,154,162). The full status crop fell from 154 to 34, and
the name still passes with a peak of 8/255. The status-line mod test
checks the ID text key with both a named and an unnamed session.

### Status-line Apple icon at 0.79×

The 14-point icon starts at (74,771). Logical (85,775) maps to icon-local
(11,4). Godot’s 28 × 28 RGBA texture has alpha 41, 0 / 244, 54 at source
x=22…23, y=8…9. Three texels are white and one is transparent black.
Filtering straight RGB and alpha separately gives 75% white and alpha
84.75/255 before tinting. All four native samples display RGB (66,68,73).

| Physical pixel | GPUI filtered alpha /255 from its 56 × 56 mask | GPUI displayed RGB |
| --- | ---: | --- |
| (170,1550) | 39.75 | (53,54,60) |
| (171,1550) | 0 | (33,34,39) |
| (170,1551) | 243 | (156,158,167) |
| (171,1551) | 55.75 | (61,62,68) |

Using each window’s measured background and their shared solid icon RGB
(162,164,173), the respective sampling rules reproduce all 784 native pixels
within 1/255 per channel. The icon has 22 logical and 122 native pixels
above 8/255, with peaks of 19 and 94/255 respectively.

The 14-point status-line Apple icon now uses a separate cached variant baked
from the shared SVG at 28 × 28. The generator averages straight RGBA once
per logical pixel, repeats it across the Retina block, and GPUI applies the
live tint. The 16-point Sessions variant retains its 32 × 32 source.

In the parked-pointer fixture, baking the icon alone gave (62,64,69) on
all four samples at logical (85,775). Drawing the status surface with its
configured dock backdrop blur preserved the translucent backing, giving
(66,68,73) on all four samples in both apps. The icon went from 22 logical
and 122 native pixels above 8/255 to zero at both resolutions, with peak
1/255. The 160 × 100 status crop retained 12 logical and 48 native pixels
above threshold outside the icon. The right-hand status controls still passed.

### Status strip left fringe at 0.79×

At y=778 the Godot root stores premultiplied RGBA (36,40,48,217),
(36,40,48,255), and (33,34,40,247) across x=58…60. Only the center
alpha differed in GPUI, at 217. The blurred status surface now uses
the dock’s alpha-only fringe between its corner tangents. Two corrected
Metal frames matched all three reference values in every Retina sample.

Exactly 48 native display pixels changed, covering logical x=59,
y=772…783. At (59,778) both native captures display RGB (37,40,47).
The 160 × 100 crop at (0,685) fell from 12 to zero pixels above 8/255 at
1× (peak 2/255) and from 48 to zero at 2× (peak 1/255).

### New-tab plus at 0.79×

The parked-pointer logical capture separates 259 pixels above 8/255 in the
160 × 100 crop at (280,0) into 129 on the new-tab plus and 130 on the
tab-close cross. At (378,25), Godot displays RGB (254,254,254) and GPUI
displays (28,31,38), the plus region’s peak difference of 226/255.

| Logical measurement | Godot | GPUI |
| --- | --- | --- |
| Button origin and size | (364,11), 28 × 28 | (360,5), 29 × 32 |
| Button center | (378,25) | (374.5,21) |
| Visible ink, inclusive | x=371…384, y=18…31 | x=368…379, y=17…28 |
| Center of occupied pixel area | (378,25) | (374,23) |

Ink includes pixels with any channel more than 8/255 brighter than the
same-row backdrop. Godot centers a stroked 16-point vector icon in the
button. GPUI centers the button in the tab bar and draws a 20-point text
glyph inside it.

The GPUI new-tab action now follows the tab viewport with a four-point
margin. Its 28 × 28 hit area is vertically centered in the tab row, and
its 16-point image comes from the same round-capped path as Godot’s.
Both hit areas measured (364,11), centered at (378,25). Logical ink
spanned x=371…384 and y=18…31 in both captures.

The plus fell from 129 pixels above 8/255 to zero. Its displayed RGB
matched exactly at 1× and native 2×. The 160 × 100 crop at (280,0)
went from 259 to 130 pixels above threshold, all on the tab-close cross.

### Active tab close control at 0.79×

The live workspace tab had no valid `icon_factory`. Its resolved 16 × 16
DPITexture matched the default `M4 4l8 8M12 4l-8 8` icon byte for byte.
It uses a two-point white stroke with round caps. The texture’s nontransparent
area is (3,3), 10 × 10. GPUI painted the 18-point SF Regular multiplication
sign (glyph 1466) from pen (331,31.865).

| Logical measurement | Godot | GPUI |
| --- | --- | --- |
| Button origin and size | (329,13), 24 × 24 | (328,10.5), 17 × 29 |
| Button center | (341,25) | (336.5,25) |
| Visible ink, inclusive | x=335…346, y=19…30 | x=332…341, y=22…30 |

Ink bounds use the same-row background and an 8/255 brightness threshold.
At (340,25), Godot displayed (255,255,255) and GPUI (61,64,72).
The close control accounted for all 130 logical and 407 native pixels above
8/255 in the 160 × 100 crop at (280,0).

The corrected 24 × 24 GPUI target centers vertically and sits four points
inside the tab’s right edge. A compact desktop close that overlays the ordinal
centers horizontally. The close uses the same icon painter as the new-tab
button. In the parked-pointer capture, both renderers display white at
(340,25). The crop has zero pixels above 8/255 at both scales, with a peak
difference of 1/255 at each. The full logical frame has 116 pixels above
threshold outside the crop.

### Hollow terminal cursors at 0.79×

Both strips belong to the left stroke of the hollow cursor at column 0, row 1.
Emitting DECTCEM reset after the fixture shell’s first CRLF removed all 92
outliers in the two cursor regions. The full logical count fell from 116 to 24.
With cursors hidden, the left region peaked at 2/255 and the right at 1/255.

| Pane | Projected pane origin | Godot visible cursor bounds | GPUI visible cursor bounds |
| --- | --- | --- | --- |
| Left | (161.26,121.13) | x=169…179, y=167…186 | x=170…179, y=167…186 |
| Right | (643.16,121.13) | x=652…661, y=167…186 | x=652…661, y=167…186 |

Bounds are inclusive logical pixels changed by more than 8/255 between
cursor-visible and cursor-hidden captures of the same renderer. Both cursor
cells start at pane-local (12,60) before projection. Godot builds a hollow
cursor from four filled rectangles and GPUI draws a quad outline. The hide
control identifies the shared element but does not distinguish source stroke
coverage from clipping or filtering at the left terminal boundary.

At pane-local y=71 (window row 177), both terminal textures have identical
midstroke coverage in both panes. Godot source row 82 and GPUI source row 68
each contain two opaque white texels on each stroke. Relative to the cell’s
left edge, source alpha at x=−1,0,1 is 0,255,255 and at x=18,19,20 it is
255,255,0. The following samples use displayed red-channel values in x order.

| Pane and stroke | Logical x | Godot | GPUI |
| --- | --- | --- | --- |
| Left pane, left stroke | 169…171 | 71,152,145 | 38,73,115 |
| Left pane, right stroke | 177…179 | 142,146,78 | 140,145,77 |
| Right pane, left stroke | 651…653 | 48,121,175 | 37,96,174 |
| Right pane, right stroke | 659…661 | 121,182,68 | 117,180,68 |

GPUI’s filtered output started at window x=171 and 652.5. In a fixture-only
control, extending the output three points to the left and allowing it through
the enclosing terminal clip removed all 57 and 35 cursor-region outliers.
Regional peaks fell to 3/255 and 5/255. The full logical count fell from 116
to 24. This tests the combined clip and output extent, without changing the
cursor painter or establishing the minimum required filter margin.

The production macOS output now starts at the first logical pixel whose
world and terminal bilinear taps can reach the first source texel. At 0.79×,
left-pane pixel center 170.5 samples world centers 170.0 and 170.8. Only
170.8 contributes, sampling source x=−0.348 relative to the first texel
center. In the right pane, pixel center 652.5 samples 652.4 and 653.2;
only 653.2 contributes, at source x=0.918. Moving one logical pixel farther
left in either pane misses the ink entirely. The resulting output starts at
170 and 652, with the pane and window clips still applied.

The 0.79× full logical frame fell from 116 to 24 pixels above 8/255.
Default fit fell from 118 to 51. Its only changed logical pixels were within
x=678…684, y=108…134 in the right pane, including the capture’s reduction
fringe. At 1.25× the before/after GPUI RGB frames matched exactly at 1× and
native 2×, with 831 logical differences against Godot in both runs.

### Inactive left-pane frame at 0.79×

Changing only the inactive panel’s stroke from black to white isolated its
coverage. Godot’s values below are the red-channel differences in the four
RGBA16F workspace texels nearest the window pixel center, scaled to 255.
GPUI draws this inactive border directly to its Metal drawable. Its values
are the red-channel differences in the four native backing samples. Each
matrix is ordered top row first. The two matrices use different sample grids.

| Logical pixel | Godot workspace | GPUI Retina | Normal displayed peak |
| --- | --- | --- | --- |
| (636,128) | 255,0 / 255,82 | 255,119 / 255,173 | 13/255 |
| (637,128) | 0,0 / 0,0 | 0,0 / 0,0 | 3/255 |
| (636,671) | 255,82 / 255,0 | 255,173 / 255,119 | 13/255 |

Applying the world and root bilinear weights to the full Godot tap footprint
gives a modeled stroke contribution of 143.4/255 at both failing points and
zero at the passing neighbor. GPUI’s four physical samples average 200.5/255
at each failing point. This is a stroke-only measurement. The normal displayed
RGB also includes the pane fill and underlying artwork. The selected-pane
workspace painter is gated on focus, so the inactive left pane uses the
generic rounded quad. The color probes were temporary.

The macOS overview now paints each pane’s frame once on the workspace grid,
using its projected bounds, radius and enabled borders. In the parked-pointer
0.79× fixture, both right-corner samples now display GPUI (67,76,90) against
Godot (69,79,94). At the adjacent (637,128), GPUI displays (95,114,138)
against (95,114,137). The full 1280 × 800 logical frame fell from 24 pixels
above 8/255 to zero, with a peak difference of 5/255.

### Horizontal split at 1.25× after inactive-frame filtering

Both cameras reported 1.25× and the pointer stayed at (800,400). The 1280 × 800
logical count fell from 831 to 830 pixels above 8/255. The unique peak of
94/255 is at (669,60), on the lower-right corner of the right terminal’s
hollow cursor. Godot displays (231,231,232) and GPUI (137,138,139).
At native 2560 × 1600 the count fell from 5,784 to 3,248. All four pixels
in x=1340…1341, y=118…119 reach the native peak of 95/255, with Godot
(139,140,141) and GPUI (44,47,55). Column x=645 accounts for 730 logical
outliers, separate from the cursor peak.

At 1.25×, the two root pixel centers map to the following source coordinates.
Coordinates use texel boundaries at integers. The Godot trace includes the
terminal picture’s cropped UV region (width fraction 0.960133). Its source
maps one-to-one into the workspace texture. GPUI uses a full-drawable Metal
input with an identity input map at this scale.

| Logical pixel | Godot source | GPUI source | Modeled filtered alpha, Godot / GPUI |
| --- | --- | --- | --- |
| (670,59) | (51,126.5) | (1341,119) | 22.7% / 0% |
| (669,60) | (49,128.5) | (1339,121) | 95.0% / 58.2% |

Alpha uses the two bilinear stages and the measured source texels. In GPUI
source coordinates the Godot right stroke occupies columns 1342…1344. The
GPUI stroke occupies 1343…1344. Away from that stroke, Godot source rows
127…129 are opaque, beginning at y=119.5 in the GPUI coordinate system.
GPUI row 119 is clear, row 120 reads premultiplied RGBA (64,64,64,128),
row 121 is opaque white and row 122 is clear. The first missing contribution
is in the source outline. Match the four filled strokes and their raster
placement before adjusting the viewport filter. The separate x=645 strip
was outside this probe.

The hollow-cursor painter now uses four nonoverlapping fills. The macOS
viewport retains the terminal-local texel origin when its density matches the
drawable but its origin is fractional. At 1.25× the captured right stroke
covers columns 1342…1344 in drawable coordinates. Replaying the measured
alpha through the two bilinear stages gives 22.67% at (670,59) against
Godot’s 22.66%, and 95.00% in both renderers at (669,60).

In the cursor region [650,680) × [42,65), the parked-pointer logical count
fell from 90 to 3 pixels above 8/255, and the native count from 288 to 12.
All three logical outliers are on row 42, at x=660,671,672. The full logical
frame fell from 830 to 743. At 0.79× both cursor regions and the full frame
again passed at logical and native resolution, with zero pixels above 8/255.

At logical x=671, the root samples world columns 838 and 839 with weights
0.125 and 0.875. The two terminal textures yield cursor alpha 0.100 and
1.000 at those columns on each of the following world rows.

| World row | Godot source rows | GPUI source rows | Source row weights |
| --- | --- | --- | --- |
| 52 | 91,92 | 1,2 | 1.00,0.00 |
| 53 | 92,93 | 2,3 | 0.40,0.60 |
| 54 | 94,95 | 4,5 | 0.80,0.20 |

Weights are rounded. Godot’s world row 52 was identical with the cursor
visible and hidden: linear RGBA (0.0181,0.0214,0.0293,0.8496) at both
columns. GPUI’s intermediate Metal texture retained cursor alpha 0.1001
and 1.000 there. Godot’s first cursor-bearing world row was 53. Logical
row 42 weights world rows 52 and 53 by 0.375 and 0.625, giving effective
cursor coverage 55.47% in Godot versus 88.75% in GPUI. Logical row 43
weights world rows 53 and 54 by 0.125 and 0.875, giving 88.75% in both.
The discrepancy starts at the workspace foreground clip in the world pass,
before the final root sample. The readbacks were fixture-only.

The corrected world pass clips the foreground at the workspace’s top edge
before root filtering. In the 1.25× fixture, Metal readback gave zero ink
alpha at both taps on world row 52. Rows 53 and 54 retained 0.1001 and
1.000. The resulting cursor coverage at (671,42) and (671,43) was 55.47%
and 88.75%. The pane fill shares that clip, so the first logical row blends
the visible foreground with the backdrop. Native RGB at those points was
(209,209,209) and (242,243,242), within 1/255 of Godot in each case.

The cursor region fell from 3 logical and 12 native outliers to zero at
both resolutions (peaks 4/255 and 5/255). The full 1.25× frame retained
740 logical outliers outside that region. The full 0.79× frame passed at
both resolutions with peaks of 5/255 logical and 6/255 native.

### Selected pane’s left edge at 1.25×

At y=400 the one-point left border of the selected right pane starts at
window x=645 in both renderers (GPUI 644.99994). Isolated white/black border
readbacks give the following comparison. Both final filters sample the
1.25-texel-per-point world grid. The vertical taps are world rows 500/501
with weights 0.875/0.125; the straight edge is constant down those rows.

| Logical x | World columns and weights | Godot filtered stroke | GPUI filtered stroke | Native RGB, Godot / GPUI |
| --- | --- | ---: | ---: | --- |
| 644 | 805/806, 0.875/0.125 | 0.110 | 0.103 | (140,179,223) / (140,179,223) |
| 645 | 806/807, 0.625/0.375 | 0.832 | 0.850 | (67,79,98) / (74,89,112) |
| 646 | 807/808, 0.375/0.625 | 0.281 | 0.337 | (49,53,63) / (50,55,65) |

The input grids diverge before that final filter. Godot’s allocated workspace
has 2.5 texels per sheet point (2 per window point); GPUI’s frame grid uses
2 per sheet point (1.6 per window point). Starting at Godot workspace column
1435, stroke coverage is 0.981, 1.000, 0.500, 0.000; the corresponding fill
is 0, 0, 0.500, 1.000. GPUI’s first three pane-local texels have stroke
1,1,0 and fill 0,0,1. World column 806 therefore samples the exterior
shadow and first border texel with weights 0.10/0.90 in Godot and 0.18/0.82
in GPUI. The exterior shadow alpha at those taps is 0.831 and 0.826,
respectively. The brighter GPUI sample includes more of that blue shadow.
The horizontal run at row 42 was outside this trace.

The macOS frame and exterior shadow now use the allocated workspace’s origin
and per-axis texel densities. The 1.25× capture measured 2.5 texels per
sheet point on both axes. World column 806 sampled workspace columns 1434
and 1435 with weights 0.09985 and 0.90015; column 1437 had equal fill and
stroke coverage. At (645,400), both native captures display (67,79,98).

On column x=645 the logical count above 8/255 fell from 730 to one, at
y=42. The full logical frame fell from 740 to 11, all on y=42 from x=635
through 645. The 0.79× full frame retained zero outliers at logical and
native resolution, with respective peaks of 5/255 and 6/255.

At (645,42), world columns 806 and 807 carry 62.5% and 37.5%
of the horizontal weight. Rows 52 and 53 carry 37.5% and 62.5% of the
vertical weight. With the frame alone, shadow alone, both visible or both
hidden, Godot’s row 52 has the same premultiplied linear RGBA at both taps:
(0.01805,0.02138,0.02927,0.84961). At row 53, column 806, frame-only blue
is 0.07593, shadow-only blue is 0.11121, and combined blue is 0.15784.
At column 807, shadow alone equals backdrop and frame-only equals combined.

GPUI’s pane painter rejects row 52 and admits row 53. Its indicator grid
admits both rows: shadow alpha before compensation is 0.08299 at column 806
and zero at 807 on each. The compensation for shadow behind the pane also
uses the unclipped grid to estimate how much light the pane transmits, while
the pane itself is clipped. A correction must clip the shadow together with
its occluders before filtering and count the clipped row as fully transmitting
when reconstructing the subsequent pane blend. This trace did not change the
production painter.

The pane and its exterior shadow now share the workspace clip. Transmission
is one minus filtered opacity, so a clipped tap contributes no shadow and
transmits the full backdrop. At world column 806 the measured shadow alpha
is zero on row 52 and 0.082989 on row 53. Native RGB at logical (645,42)
matches Godot exactly at (68,78,94).

The parked horizontal split at 1.25× fell from 11 logical and 48 native
pixels above 8/255 to zero at both resolutions. The full-frame peaks are
4/255 logical and 6/255 native. At 0.79× the corresponding counts remain
zero, with peaks of 5/255 and 6/255.

At default fit, the fresh horizontal-split capture reproduces the earlier
51 logical pixels above 8/255. The pointer stayed at (800,400) in both
windows. The 1280 × 800 frame peaks at 15/255 at (655,51) and (654,754).
The native 2560 × 1600 frame has 386 pixels above threshold and peaks at
28/255. At one such pixel, (1321,112), Godot displays RGB (63,68,80)
and GPUI displays (40,44,52).

At default fit the rounded pane introduces the Retina variation at logical
(660,56) and its mirror (660,749). Godot emits no selection-shadow commands.
Before filtering, the four workspace alphas at the top are 0.667, 0, 1, 0 in
row-major order. The bottom reverses the rows. Clearing the pane border
zeros all eight source texels. After filtering, Godot repeats RGB (63,68,80)
at the top and (63,69,80) at the bottom across each native block.

GPUI paints the fill and border directly at default fit. With the border
clear, the top block still has three colors. At native (1321,112) and
(1321,1499), clearing the border changes RGB from (40,44,52) to (47,51,58).
Clearing the fill as well gives uniform backdrop RGB (65,68,76) throughout
both blocks, matching Godot's border-clear control. The default-fit pane
needs the workspace sampling path for both its fill and its enabled borders.

macOS now filters each pane's fill and enabled borders at default fit through
the same workspace painter used during navigation. The parked horizontal
split fell from 51 logical and 386 native pixels above 8/255 to zero at both
resolutions, with peaks of 6/255. All four native samples at logical (660,56)
match Godot's RGB (63,68,80). At (660,749) GPUI repeats (63,68,80) and
Godot repeats (63,69,80). The parked 0.79× fixture with frozen strip readings
and the 1.25× fixture both retain zero outliers. Their logical/native peaks
are 5/6 and 4/6 respectively, in units of 1/255.

The default-fit vertical split also has zero full-frame pixels above 8/255
at 1280 × 800 and native 2560 × 1600, with a peak of 6/255 at each resolution.
Both captures used the parked pointer at (800,400) and fixed 0% CPU and 7 MiB
strip readings. The upper pane ends at y=399 (exclusive) and the lower pane
starts at y=407. Across the divider and its facing edges, logical crop
[59,1273) × [397,409), the peaks are 2/255 logical and 3/255 native.

The parked vertical split at 0.79× also passes at both resolutions with fixed
0% CPU and 7 MiB readings. Full-frame logical/native peaks are 6/255 and
7/255. Across the divider and facing edges, [160,1120) × [394,406), the
peaks are 4/255 and 6/255.

At 1.25× the same fixture has 1,600 logical and 6,236 native pixels above
8/255, with peaks of 87/255 and 123/255. The divider band [0,1280) ×
[393,407) contains 1,238 logical and 4,944 native outliers, peaking at
42/255 and 60/255. All native divider outliers fall on physical rows
810–811, corresponding to logical y=405 at the top of the lower pane.

### Vertical split at 1.25×, lower pane top edge

At x=640 both workspace grids place the top edge at raster y=937.5
(Godot 937.4999). Isolated black/white pane and transparent-pane controls
show the first divergent sample at row 937, centered on the edge. Row 936
has about 0.812 shadow alpha in both. Row 937 has zero stroke and shadow in
Godot. GPUI gives it 0.500 stroke and 0.850 underlying shadow, transmitting
0.425 shadow after the border. Row 938 has full stroke in both. On rows
939/940 Godot transitions from 0.981 to 0.019 stroke while GPUI goes from
1 to 0. The world and root sample positions agree.

| Logical y | World rows (weights) | Filtered stroke, Godot / GPUI | Transmitted shadow, Godot / GPUI |
|---|---|---|---|
| 404 | 505/506 (0.875/0.125) | 0.050 / 0.087 | 0.704 / 0.736 |
| 405 | 506/507 (0.625/0.375) | 0.618 / 0.812 | 0 / 0.159 |
| 406 | 507/508 (0.375/0.625) | 0.373 / 0.375 | 0 / 0 |

World row 506 samples workspace rows 937/938 at 0.60/0.40, and world row
507 samples row 939. Thus row 937 supplies 37.5% of the final sample at
y=405. Godot values above come from workspace readbacks; GPUI values come
from the production coverage and shadow calculations in the same fixture.

A fixture-only GPUI control cleared the border and exterior shadow at texel
centers exactly on the straight top edge. At x=640, workspace row 936
retained 0.8122 shadow (Godot 0.8120), row 937 became transparent in both,
and row 938 retained full stroke (Godot 0.9995). All four Retina samples at
logical (640,405) changed to RGB (62,67,80), one green level below Godot.
Divider outliers fell from 1,238 logical and 4,944 native to zero, with
peaks of 2/255 and 3/255. The full frame retained 362 logical and 1,292
native outliers outside the divider. The production painter was restored.

The production frame and exterior-shadow painters now share the enabled
straight-top-border test in pane-local coordinates. In the parked 1.25×
vertical split, the divider has zero outliers and peaks at 2/255 logical
and 3/255 native. Native (1280,810) displays (62,67,80) against Godot's
(62,68,80). The full frame has 362 logical and 1,292 native outliers, all
within logical [0,84) × [458,475). Moving the fixture's terminal text
down one terminal row clears that region at both resolutions, with a peak
of 1/255. The text rasterization and projection remain to be distinguished.

### Vertical split at 1.25×, final terminal glyph

Logical (76,464) falls in cell 14 (zero-based), the final e of the fixture
line. Godot's primary face hash matches the bundled JetBrains Mono Nerd
Font Regular, whose cmap maps U+0065 to glyph 73. GPUI draws glyph 73.
Godot's pen and baseline in the cropped terminal texture are (290,62.461).
They project to (145,947.5) on the Retina grid; GPUI reports
(144.99988,947.49994). GPUI floors its source pen to (144,947) and paints
an 18 × 23 mask at (147,924). Fitting that mask to the Godot terminal
readback places it near (293,39.5) in Godot source units, about (148,924.5)
on the Retina grid. This is a coverage fit, not an independent Godot atlas
dump. The first measured divergence is in terminal texture coverage.

| Logical x at y=464 | Terminal alpha at mapped center, Godot / GPUI | After world and root filters, Godot / GPUI | Native displayed RGB, Godot / GPUI |
|---|---|---|---|
| 75 | 254 / 215 | 241 / 209 | (249,249,249) / (234,234,234) |
| 76 | 148 / 12 | 156 / 18 | (207,207,208) / (84,86,89) |
| 77 | 24 / 0 | 40 / 0 | (120,121,123) / (44,47,55) |

Alpha is rounded to 8-bit units. Center samples bilinearly evaluate the two
unfiltered terminal readbacks. The filtered column instead uses Godot's
isolated world ink and GPUI's Metal source taps. At x=76 both use world
columns 95/96 and rows 580/581 with 0.875/0.125 weights on each axis.
The camera and final filter preserve a difference already in the source.
Only the diagnostic build recorded glyph and texture probes.

A saved-mask replay separates horizontal pen rounding from vertical phase.
A fresh Godot atlas for glyph 73 at the 40-pixel strike has the same 414
ink bytes as GPUI's 18 × 23 mask after trimming the transparent gutter.
Flooring the pen in the allocated terminal texture to (290,62) places the
ink at (293,39). At logical x=75…77, y=464 this gives source alpha
255,102,0 versus Godot's 254,148,24. Keeping the 52.5-texel terminal-local
baseline and transforming the glyph quad with the allocated y-scale
797/797.5 gives 254,148,24. The reconstructed e is within one alpha level
of the Godot terminal readback throughout its footprint.

The parked vertical 1.25× fixture replayed the visible line from GPUI's
saved glyph masks with that placement and the original terminal background.
The text region fell from 362 logical and 1,292 native pixels above 8/255
to zero at both resolutions. Both full frames also passed, peaking at
5/255 logical and 6/255 native. At physical (152,928) the replay displays
(206,206,207) against Godot's (207,207,208). This isolates glyph placement
in a fixture; production terminal text still uses the original pen.

The live terminal now preserves the fractional glyph pen with its mask
bearing, includes a transparent texel around the atlas ink for bilinear
sampling, and projects through the allocated workspace grid. Coincident
terminal and workspace grids share a single lookup for an undeformed sheet.
Metal readback from the settled lower pane at 1.25× gives source alpha
254.00, 148.25 and 24.00 at logical x=75…77, y=464. The parked live frame
has zero outliers at both resolutions, including the full text region.
At physical (152,928), GPUI displays (206,206,207) against (207,207,208).

| Vertical split with live text | Logical peak | Native peak | Pixels above 8/255, logical / native |
|---|---:|---:|---:|
| Default fit | 6/255 | 6/255 | 0 / 0 |
| 0.79× | 6/255 | 7/255 | 0 / 0 |
| 1.25× | 5/255 | 6/255 | 0 / 0 |

The matched horizontal 0.79× and 1.25× regression captures also retained
zero outliers at both resolutions.

### Single pane, horizontal split and vertical split at 1280 × 800

All 18 full-frame comparisons pass at 8/255. Each table entry gives the peak
RGB channel difference in units of 1/255, logical / native Retina. The
single-pane captures used live terminal text, a pointer parked at (800,400)
and fixed strip readings of 0% CPU and 7 MiB.

| Layout | Default fit | 0.79× | 1.25× |
|---|---:|---:|---:|
| Single pane | 6 / 6 | 5 / 6 | 1 / 1 |
| Horizontal split | 6 / 6 | 5 / 6 | 4 / 6 |
| Vertical split | 6 / 6 | 6 / 7 | 5 / 6 |

Godot's acceptance scenarios are indexed in [E2E coverage](../e2e/coverage.md). Workspace expectations are in [Tabs and panes](../../docs/everyday-use/workspaces.md). The executable GPUI regression checks are in [smoke.rs](../../frontends/gpui/src/smoke.rs).
