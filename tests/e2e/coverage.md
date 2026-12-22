# Coverage, execution, and reporting

These specifications are broader than implemented automation. Keep pass/fail/blocker
records per scenario; do not mark the entire requirements set done from a build.

## Frontend comparison, 2026-12-22

The 223 shared scenarios still use Godot adapters. Each map records the
closest GPUI check and the evidence still needed. Run
`python3 tests/gpui/test_parity.py` to check for missing or duplicate cases.

| Map | Shared cases |
| --- | ---: |
| [Desktop](../gpui/parity-desktop.md) | 59 |
| [Mobile](../gpui/parity-mobile.md) | 102 |
| [Services](../gpui/parity-services.md) | 37 |
| [Rendering](../gpui/parity-rendering.md) | 25 |

**macOS arm64, 0.0.16**

- GPUI release unit tests passed 2,221 cases with nine ignored. Three of the nine passed separately, covering checkpoint import, the windowless checkpoint machine and Godot command rows.
- After removing Monitor Extension, 54 Godot checks passed across nine filters covering camera, layout, attention and resource monitoring. One assertion initially expected English tooltip text on a French interface. The translated assertion passed on rerun. Multi-Monitor remains in the menu.
- The signed package passed all 11 session-window phases with both original shells alive. The nested Chromium host timed out during shutdown before the owner-close fix. It now exits within 15 seconds while the control socket stays connected.
- The initial GPUI tab-layout run passed 15 of 19. In floating test windows, `detach-tab` and `chromium-encoded` passed on rerun. The other two stalled on a workspace tab click, a Sessions header click or the inactive Chromium close button.
- After the replay changes, **all 19 Mac cases passed in one run** with the wgpu release binary and floating test windows. All seven focused checks also passed on fresh servers. These included three full Chromium runs, two Flat 2D inactive-tab closes, one Flat 3D inactive-tab close and one simulated touch-strip close. See [measured tab widths and commands](../gpui/parity.md#chromium-replay-targets-2026-12-22).
- The follow-up release test run passed 2,224 tests, including the new Keychain cache checks. Nine tests were ignored. The cache tests use substitute credentials. They do not establish how often macOS prompts across launches.

Physical monitor disconnects, native Windows and Linux input, phone keyboards
and physical touch workflows still need platform-specific evidence.

## DI-07 — Chromium split readability (2026-12-22)

Partial check on an unfolded Galaxy Z Fold7 (Android 17, macOS host,
release test builds 63 and 64 based on 3b080cd7). With the keyboard hidden,
the same 282.5-point split changed from 1280×2465 CSS pixels to 282×542.
The documentation reflowed to a single column. A separate floating pane
kept its 1280 CSS pixel width. Build 64 used automatic reflow before
[DI-07](displays.md#di-07-chromium-text-in-a-main-view-split) gained the
explicit Fit to Pane option.

Build 67 on the same device, using injected Android touches (partial,
not a manual E2E pass). A simulated camera pinch on Auto raised the decoder
crop from 746×1440 to 1120×2160 while the CSS viewport stayed 1280×2465.
The reverse pinch restored the original split. The higher tier remained
within the downshift margin. A manual 2160p request and reset to Auto
also changed decoder height without reflow. Android reported the keyboard
hidden after dismissal via both the toolbar and the page. Off-screen
bandwidth, real finger gestures and cross-device behavior remain unverified.

## Input and transition regression checks (2026-12-22)

- On macOS the Flat 3D GPU readback test passed with a synthetic wall.
  It sampled both edges during adaptive typing zoom. The live terminal,
  outline and wire checks in [controls](controls.md#flat-3d-typing-and-session-arrival)
  remain open.
- The session transition unit tests passed for delayed grid repaints,
  two matching geometry samples, empty destinations, cuts and timeout.
  Compare the landing frame with the first live frame on each platform.
- The shared pane physics tests passed for 360×150 and 360×240 horizontal
  neighbors, aligned columns and coincident panes. The short pane drifted
  1.14 pixels vertically before the fix. The live window check remains open.

- Android native instrumentation passed on SM-G780F and SM-F966N.
  The disposable activity exercised the production Java InputConnection,
  including empty commits and replacing streamed Hangul with Latin text.
  It did not exercise keyboard taps, the Rust adapter or a remote terminal.
- On macOS, 16 hardware-key tests and six extracted iOS scratch and focus
  tests passed. These checks exercise pure Rust logic without UIKit.
- The GPUI and world renderer suites passed 1,602 and 86 tests respectively,
  with 12 ignored in total. The keyboard-open Main View fit and first-frame
  color continuity still need frame capture on a physical device.

## Korean composition and desktop launch (2026-12-21)

- Android 13 on a physical SM-G780F, using Samsung Keyboard's Korean
  10-key layout and ADB taps in the production Java terminal editor
  mounted in a test activity, emitted 입력 twice without duplicate ㄹ.
  This did not exercise the Android Rust adapter or a remote session.
- On the iOS 26.3 simulator, XCTest key presses at the US positions
  `aks` produced 만 in Settings search and ㅁㅏㄴ at the terminal host
  before the fix. Korean 10-key taps for 많 produced 만많. The host was
  an isolated server with a raw terminal capturing received bytes.
  After the fix, simulated hardware keys produced 만, 입력 and 한글.
  Apple Korean 10-key taps produced 입력, 많 and 계속 진행하시오.
  Physical iPad input is unverified.
- On the same Android phone, Samsung 10-key through the release native
  client in a separate test package sent 진, DEL, 진 during 진행.
  The composing text went from 진ㅅ to 짆 before 진히. After retaining
  the preceding syllable, the server received 계속 진행하시오 입력 많
  exactly, without DEL. ADB drove the Samsung keyboard. This was a
  separate test package, not the Fold 6 or a Play Store install.
- The tester Apple Silicon ZIP opened a visible workspace in isolation.
  The Dock reopen decision passed a Rust unit test. Neither this launch
  nor the unit test covers upgrading an active 0.0.15 installation.

## Android launch artwork (2026-12-21)

With the single native bitmap in an attached window, an SM-G780F on Android
13 showed the centered logo in the first recorded wall frame in all ten
cold starts (five portrait, five landscape). Compared the first transition
against the wall with and without the logo. The isolated APK used the new
release library, Java and resources. No Play install, resize, interrupted
launch or Android 15+ result is implied.

### Earlier two-layer cover

On an SM-G780F running Android 13, the first recorded wall frame also showed
the centered logo in four cold starts (one portrait, three landscape). The
server list appeared after the cover in all four recordings. The isolated
test APK used the working tree's Java and resources over the build 46 native
library. This checks the [cold-start artwork](controls.md#android-launch-artwork)
only. Resume, interrupted launch, Android 15+ insets and the next Play bundle
remain unverified.

## macOS port checks (2026-12-21)

Both Metal and wgpu passed these macOS checks with an isolated server.

- The editor IME, session environment and split environment replays passed
  at default and 1.5× UI scale. The scroll speed replay measured 10, 40 and
  0 lines at multipliers 1, 4 and 0.
- The simulated touch tab reorder passed 12 consecutive runs per renderer.
  Physical touch still needs device coverage.
- The two-window replay interrupted a session transition with a tab switch.
  The other window kept its tab and its own departing layers. Switching
  sessions during Push/Pull captured no departing layer on either renderer.
- Last Session passed three consecutive runs per renderer, including shell
  input after the return and theme delivery after a rejected switch.
- Palette history preserved Hangul commits and cleared on reopening. The
  expanded pane kept focus and dimensions across a session round trip.
  Advanced Fonts kept the pending request until its reply.
- In Flat 2D and Flat 3D, `fly_away_order.py` found no changed wire pixels
  when toggling blur (1,317 sampled per Metal run and 1,429 per wgpu run).

On both renderers, `--test-touch-expand` tapped Expand and Restore with
simulated touch, then sent two rapid expansion commands before the first
reply. Both tiles were visible after the replies. In `--test-expansion-session`,
three commands during a pending focus edit expanded the intended tile.
The expansion survived a session round trip.

Both renderers also passed `tests/gpui/partial_attachment.py`. With one
missing file, the remote PTY received the valid file's uploaded path, then
the queued paste and typed input in order. The uploaded bytes matched.

`tests/gpui/tab_layout.py` runs each macOS case against a fresh server.
Both renderers passed split and fit, pane drop, cancelled session hover,
session join and per-tab physics. The split replay applied a synthetic
pinch and pan after the camera settled. Native clicks on the painted split
button and pane title exercised the 30% overview fallback and returned to
Main through intermediate camera positions. The join replay dragged onto the rendered Sessions row
through GPUI events and waited for the preview before dropping on the
canvas. This does not exercise physical AppKit button state. The wgpu
join and physics cases passed three consecutive runs.

With `GRAFFITTY_CHROMIUM_HOST` set, both renderers passed
`tab_layout.py --case browser-strip-close --case browser-tab-close`.
The touch-controls replay clicked the selected page’s painted × and confirmed
that the page disappeared. Simulated touch then moved a surviving page
below the strip, held the width through the first timer and swapped the
first two pages on release. The next idle timer released the width. Both renderers
also passed a second-finger cancellation check with a fresh Chromium
selection update. The desktop replay closed an inactive page, preserved
the selection and cancelled the last-page close. Physical touch dragging
remains unverified.

The following macOS replays used an isolated server.

- `tests/gpui/remote_display.py --reuse-only` used a fixture password in
  place of a Keychain read. Sessions signed in, received a shell echo and
  returned to the original local session in the same desktop window.
  Connect all reached two live shells in two windows including the original.
  Both cases passed three consecutive runs on macOS. SSH and verification
  codes were outside this replay.
- `tests/gpui/remote_display.py --empty-only` started with zero sessions.
  With the fixture shell missing, one rejected request left the dialog
  active. Two Enter presses sent a single retry. Escape opened Servers and
  the late refusal left the dialog closed and the server empty. With the shell
  restored, the next login created one session and echoed a unique marker.
  Both renderers also passed simulated mouse clicks on Retry and Cancel.
  Both blocked New Tab behind the dialog. Selecting the connected server
  again sent exactly one new request. Mobile sign-in still needs separate
  coverage.
- The full remote display replay passed arrangement, detach and monitor
  checks with a virtual display. Metal also passed on retry after a
  timeout waiting for a peer during arrangement. The linked Chromium
  variant passed detach and arrangement restore on both renderers.
  The monitor replay dispatched an Agents mod request for a pane in another
  window. Its peer selected the pane and committed focus. The initiating
  window retained its own tab and pane. OS activation was not asserted.
  Two later Metal runs failed display placement, once during monitor setup
  and once after restoring the arrangement. Both restored shells were ready
  but the reported display was the primary. The live-screen retest passed
  once on Metal and failed on repeat. A window trace showed the peers
  opening on the virtual display and moving to the primary during tiling.
  The saved arrangement already recorded the primary. The Displays picker
  and its arrangement replay have since been removed. Multi-Monitor placement
  remains a separate check.
  Metal also passed the refusal replay with Servers and New Tab unavailable
  behind the dialog.
- In Input Settings, Add exposed the eighth mouse binding. Reopening
  preserved the saved modifiers. Cancelling a removal kept the binding,
  and one Ctrl+Shift+Back press and release opened search once.

| Flag | Observed result |
| --- | --- |
| `--test-tab-search-input` | The candidate bounds matched the caret. Hangul composition, commit, undo and redo passed. |
| `--test-scrollbar-capture` | The scrollbar capture replay passed. |
| `--test-stash-drop` | A physics layout with nine stashed panes passed the drop replay. |
| `--test-terminal-links` | The hyperlink menu closed when its pane closed and the tab stayed open. |

- UI-08 desktop replay passed on macOS wgpu with a private server.
  Both docked and floating Sessions panels completed all 12 phases.
  Closing the floating window returned focus to the workspace and both
  original shell processes survived. The compact rail retained its width.
- The macOS wgpu Resource Monitor replay committed a 228-point column width
  after release outside the panel. Settings input passed keyboard traversal,
  draft retention and close-prompt routing. The dialog IME and two-window
  list replays also exited successfully on the isolated server.
- UI-21 also passed the server-only preview and save test, the checkpoint
  menu replay, and the failed-save return to a live terminal. Mixed-DPI
  display placement has unit coverage only.

- `tests/gpui/tab_layout.py --case chromium` passed on macOS Metal and wgpu with a
  private server and the Chromium host. The adjacent shell echoed input.
  Focus returned to Chromium for navigation, Back, Forward and tab close.
  Cancel kept the pane open and confirmation closed it. Last Session
  returned to the original shell. Agents returned on the right after
  hiding and showing the docks. The server confirmed workspace tab reorder.
  This case skips GPU stream and codec negotiation checks.
- `tests/gpui/tab_layout.py --case graph` passed on macOS Metal and wgpu with a
  private server. Read → Send → Read kept the waypoint. Removing it through
  the in-app menu kept the wire. Queue Inspector applied a 37-message limit,
  a five-minute deadline, an absolute deadline and a cleared deadline.
  Escape closed the inspector. Reverse drag, mute, unmute and disconnect
  passed. The replay does not exercise the native macOS menu.
- `tests/gpui/graph_wire_colors.py` captured the Read wire at RGB
  (142, 202, 255) in both Godot and macOS wgpu before and after selecting a
  third pane. The second capture also showed the new Send wire.
- `tests/gpui/agent_shortcuts.py` visited the same seven panes with default
  and custom shortcuts in both frontends. On macOS Metal, the remote
  monitor replay routed FocusAgent to the peer display after an interrupted
  monitor expansion. The peer took keyboard focus. The initiating window kept
  its tab and pane. OS-level activation was not asserted.
- [Six Flat 2D comparisons](../gpui/parity.md#default-fit-captures) checked
  content size and capture bounds. Visible pixel differences remain.
- `world_flight_probe.py` on macOS wgpu followed all 16 moving samples in
  Bistro at simulated 60 Hz. The last flight frame and live text had zero
  measured position drift. This measures alignment only.
- UI-21 partial coverage from `a_real_server_restores_its_own_capture`
  includes a private first window and a second attach to that same server.
  Each returned the receipt's session ID with two restored sessions per
  import and no extra sessions. This test does not draw a window.
- The Metal scatter readback kept focused ink sharp and blurred near ink.
  Device checks on Android and iOS remain open.

## macOS window and input checks (2026-12-20)

The release build ran with a disposable home and server. Each run used
`--smoke-test` and one of these flags.

| Flag | Observed result |
| --- | --- |
| `--test-mod-overlay` | Opening the dialog cleared marked Hangul and blocked new preedit. A popup kept its child window through desktop blur. Closing the source retired the overlay. |
| `--test-tab-search-input` | Candidate bounds, marked Hangul, commit, undo and redo passed with injected input. |
| `--test-about-focus` | About opened from Servers, then restored workspace focus after reopening. |
| `--test-terminal-links` | All 17 steps passed with `GRAFFITTY_TEST_ISOLATED_LINKS=1`. Closing the pane dismissed its menu and kept the tab open. |

These runs did not exercise a physical IME, the system clipboard, a real
browser launch or touch input. The pinch state tests used synthetic contacts.
Trackpad cancellation and pointer release across native windows still need
physical input checks.

## Launch and terminal rendering checks (2026-12-20)

- The slow-first-present test kept both Android artwork layers opaque
  through repeated draws before presentation. Android and iOS release test
  targets type-checked. The Android Java sources compiled to DEX with API 36.
  Cold start, background during launch and inset alignment still need device recordings.
- On macOS wgpu, `tests/gpui/exit_dim_pixels.py` checked a simulated pane
  exit at frame 8. Retained and direct text rendering agreed in Flat 2D
  and Flat 3D. Median RGB in the dimmed sample was (179, 179, 179) and
  (115, 115, 115) respectively. The live split stayed at (204, 232, 255).
  The fixture sets the exit flag. It does not reproduce a real shell closing.
- The four iOS cover state tests ran on macOS without UIKit. They covered
  delayed presentation, cancellation, repeated removal and a late resume.
- On macOS wgpu with a simulated 4 GiB budget, two local worlds passed
  both `world_tab_probe.py` and `world_flight_probe.py` with
  `--streamed-materials`. Each tab run loaded its mesh once. Each session
  flight loaded it again at frame 4 and landed with zero drift. The held
  background provides no evidence about wall attachment during camera motion.
- Android microphone recovery tests with a fake audio stream reproduced
  error `-899` on release during reconnect backoff. After the fix, Stop
  preserved all 240 queued samples. Cancel during reopen emitted zero
  samples and closed the replacement stream. Physical route changes and
  live transcription remain unverified.

## macOS desktop identity cutover (0.0.16)

On 2026-12-20, `tests/platform/macos/macos_install_script_e2e.py` passed
with `--previous-app` using an isolated copy of the signed prior GPUI app
and a locally served signed release archive. The installer kept one terminal
process, its screen and input, reopened its session, and skipped a matching
archive. The test also refused an automatic downgrade to the 0.0.15 listing.
This covers one local session. Public downloads, permission prompts and
multi-session handover remain unverified.

## Android native field coverage (IN-01, 2026-12-21)

`tests/android/test_android_ime.py` passed on a physical Galaxy S20 FE
running Android 13 (API 33). The disposable Activity mounted the production
form editor. Its keyboard method refused new focus under a modal and
accepted it under a toast. Through InputConnection, a Hangul syllable started under
a toast committed once after uncovering. Return under a toast submitted
once. A modal blocked late edits and Return, and uncovering restored the
field text. The existing privacy and terminal IME checks passed too.

This exercises the Java editor directly. Real keyboard interaction,
Rust-to-Java focus timing and full app overlay placement remain open.

## Secret field keyboard privacy (IN-01)

Android API 36 emulator passed `tests/android/test_android_ime.py`, including
`TerminalImeTest.checkFieldPrivacy`. The test uses the production form editor
in a test Activity. It checks the keyboard options after masking, revealing
and masking again, and checks ordinary text and address fields separately.
On 2026-12-21 the iPhone 17 Pro simulator passed the UIKit probe for address,
password, API key, SSH answer and ordinary text fields. The probe links the
production Rust focus functions. Each field sent one edit and one submission
under a toast and neither under a modal. The probe drives UIKit callbacks
directly and does not exercise keyboard presentation or Hangul composition. Verify keyboard behavior separately on physical devices with
[IN-01](input.md).

Run on an Apple silicon Mac with one booted iOS 17+ simulator.

```sh
probe=$(mktemp -d)/form-privacy
rustc --edition 2024 --target aarch64-apple-ios-sim --crate-type lib --emit obj -O \
  fork/gpui-mobile/src/ios/form_focus.rs -o "$probe.o"
xcrun --sdk iphonesimulator clang -fobjc-arc \
  -isysroot "$(xcrun --sdk iphonesimulator --show-sdk-path)" \
  -target arm64-apple-ios17.0-simulator -framework UIKit -framework Foundation \
  tests/ios/form_privacy_probe.m "$probe.o" -o "$probe"
xcrun simctl spawn booted "$probe"
```

## Panel menu checkmarks (UI-08 / UI-09)

[UI-08](controls.md#ui-08--persistent-sessions-window) checks that **View** and
**Sessions** toggle the same Sessions panel and show the same checkmark.
[UI-09](controls.md#ui-09--shared-list-docking-and-workspacemanager-isolation)
checks the other **View** panel entries. Record menu captures before opening,
while open and after closing. Physical-device acceptance is pending.

## Pane-header expand focus and frame-0 synchronization (UI-13 / UI-05)

2026-12-20, macOS release wgpu, before the grid correction. The
[Expand pixel probe](../gpui/expand_pixels.py) reproduced a one-frame gap
in the normal shell. In Flat 2D and Flat 3D, the active colour fell from
36.05% to 23.65% of the screen before the edge moved. Two local worlds
also showed the gap. The covered pane's median colour was unchanged.
The Flat 2D alternate-screen control kept 36.05% coverage.

After the change, all eight 42-frame runs passed (both screen modes
in each of the four worlds). On Flat 2D both 78-frame return paths
passed, including interruption during expansion. With a 45 ms gap
between cursor movement and repaint, three of four stress runs passed.
In one interrupted run the sheet showed blank rows on frame 7 and
recovered on frame 8. The probe drives animation at simulated 60 Hz
while the shell responds in real time. The 50 ms animation-time limit
does not guarantee that the repaint has reached the renderer. This
case remains open.

Build the [capture binaries](../../videos/gpui/README.md), then run each
case in a new folder. Add `--alternate-screen` for the control.
Use `--reverse collapse` or `--reverse interrupt` on Flat 2D to check
the return. Add `--repaint-delay-ms 45` to stress the handoff.

```sh
uv run --no-project --with websocket-client --with numpy --with pillow \
  python tests/gpui/expand_pixels.py --plugin flat-2d \
  --evidence "$(mktemp -d)/expand"
```

2026-12-18: GPUI `pane_header_action` no longer moves `Desktop::pane` before
the server's expanded `workspace_state` arrives (`expand_pane` targets the
tapped pane directly, `click_pane` clears stale `deferred_expansion`, and
`flush_deferred_expansion` dispatches `expand_pane` without requiring prior
focus). `expansion::advance_expansion` samples one frame timestamp so frame 0
holds `blur = 0.0` (`frosted_glass` opacity `1.0`, radius `0.0`) until
expansion progresses. Added unit regression
`expansion::tests::frame_zero_keeps_background_and_rect_unshifted_until_expansion_advances`
and focus-preservation check in `smoke.rs` (`--test-expansion-session`).
No build, test execution, launch, upload, or physical-device run was performed
in this step; compile/test verification and physical foldable acceptance remain
pending.

## Shared pane-drag edge pan (GE-04)

2026-12-18: the band, dwell and ramp moved into shared Rust
(`graffitty_scene_core::edge_pan`); Godot calls it through `SceneEdgePan`.
The acceptance steps are in [gestures.md](gestures.md#ge-04--free-workspace-navigation).

The shared Rust gesture tests, GPUI hold tests and all four Godot
`dictation_gesture_test.gd` cases passed. The headless
`tests/android/dictation_e2e.py` replay passed with a private server and
fixture audio provider. Both mobile release targets passed Rust checks.
Physical microphone and touch acceptance remain pending.

## Graph queue indicator under zoom, typing and path drawing (Godot)

2026-12-19, release worktree, uncommitted. The report was that the queue
indicator flickers, its position recomputed every frame, while zooming or
typing. Not reproduced, so there is no scene change. The new smoke
`tests/graph_queue_indicator_trace_smoke.gd`
(`test_session_effects.py --case queue-trace --no-pane-strip --shell cmd.exe`)
ran against a private release server in a rendered window: exit 0,
22 checks passed. The graph state is synthetic on the client (8-port manifests,
one connection on row 3, one queued event); the server only lets custom
nodes advertise ports. Projection, routing, camera and marker drawing are
the real ones.

Flat 2D and Flat 3D: idle, wheel, direct zoom, ±1.2% zoom jitter at the
port bank's fit threshold, and typing in Main View. Results:
- 0 hidden frames, and 0 frames with the indicator off its displayed wire.
- Relative to its socket, the indicator moves at most 1.2 px, only at the
  three real compact/spread crossings of the wheel sweep, otherwise
  ≤ 0.04 px.
- At the threshold, jitter flips the bank 0 times with 0 rebuilds (core
  `port_bank_compact` margin).
- Path drawing (frozen `still_copy`, sheet length as the wire shader
  measures it): a sent indicator's marker fraction equals its sheet
  position (margin ±0.000), and a received one waits for the whole wire
  (margin 0.008-0.030).

Cost: direct zoom rebuilds the graph geometry on 119 of 120 frames, and
typing on 40 of 120 (the snapshot's displayed sockets and pane rectangles
change). Per overlay sync, a rebuild costs 228-231/286-294 µs (Flat 2D/3D)
against 172-177/232-237 µs reused (two runs), on 2 panes, 16 ports and 1 connection. The indicator
doesn't move; not changed.

Stress (`--stress`): 6 panes with 4 ports a side and 9 overlapping edges
(shared targets, crossings, runs back), with queued markers on 5 of them (2
received). Private release server, rendered window, exit 0, 10 checks
passed. Flat 2D and Flat 3D, idle, zoom out to 0.085 and back in, then
±1.2% jitter where 2 banks spread (zoom 0.438). Results:
- Markers: 0 frames hidden or off the wire. Relative to their socket they
  move at most 6.5 px, only at the 2 compact changes of the sweep; in
  jitter, 0.1 px.
- Route identity: geometry rebuilds on 45 of 160 sweep frames (route point
  count changes in 2, at the compact changes). In jitter it rebuilds on
  every frame and the routes alternate between two shapes in step with the
  zoom (158 of 160 frames). Every point moves 0.50 px on screen, ends and
  lane alike: the routes follow the displayed port spacing, not a lane
  choice.
- Pixels: in jitter, frames two apart (same camera) differ by RMS
  0.27-0.51 of 255 (marker pulse, cursor), against about 24 between
  adjacent frames (the zoom step). No flicker at a fixed camera.
- Sync, replayed per frame with that frame's work: p95 0.93/1.24 ms
  (Flat 2D/3D) in the sweep; 1.05/1.21 ms in jitter (all rebuilds); a
  reused sync p95 0.69-0.90 ms. The harness's frames take 55-83 ms
  (capture and replay included), so frame times aren't representative.
Not reproduced, so no change. The per-frame rebuild while zoom moves the
displayed sockets is a cost (about 0.3 ms per sync here), not a visible
jump.

Pending: a real agent graph (custom nodes, live traffic), the user's exact
graph, Sessions panel use, macOS and devices.

## Floating panes pause during a dock slide (UI-14, GPUI)

Passed on macOS with the release wgpu renderer on 2026-12-22.
Run `tests/gpui/graph_dock_toggle_bench.py --settling` with the release
bench binary and a fresh evidence directory. On the 12-pane, 300-edge
graph, overlapping panes moved before Cmd+B. The six sliding frames and
the landing frame recorded zero physics steps and no displacement.
Motion resumed on frame 7 without further input. The tiled run also
passed hide and show in Main View and Overview. Manual pan takeover and
drag release during a layout wait remain separate checks.

With `--active-marker`, four settling runs and one tiled run passed on
macOS release wgpu. All 618 measured frames retained the received marker.
Each run solved one plan on the frame that seeded the marker and reused
it through warmup. The stable frames did not rebuild the plan.

## Main View side panel toggle slides once over the reflow (UI-14, Godot)

2026-12-19, release worktree, uncommitted. Cmd+B in Main View holds the
frame on screen until `layout_applied`, but gave up after 100 ms. On a
private Windows server, `layout_applied` came 62-227 ms after the toggle
(debug and release `gft`). Times are rounded up to the harness's 60-70 ms
frames. When the hold gave up first, the slide showed the old grid squeezed
into the moving rect, then the reflow rewrapped the text: the workspace
changed twice. This happened in 1-3 of 8 Main View toggles per run. The camera
and Main area never moved twice: no camera reset, adaptive zoom or tilt
easing back, or second fit. `HOLD_SECONDS` is now 300 ms
(`DockVisibilityTransition.gd`; Fit reflow inherits it). It is only a
ceiling: the hold still ends on the frame `layout_applied` is read.

- `tests/unit/dock_slide_hold_test.gd` (`hold_step`): 3/3 passed. With the
  100 ms budget, the measured replies over 100 ms fail.
- `tests/dock_toggle_camera_trace_smoke.gd` via `tests/godot/test_session_effects.py
  --case dock-trace --no-pane-strip --shell cmd.exe`, private release server,
  rendered window: Flat 2D and Flat 3D, Main View, Main View while typing,
  slow server and zoomed out off centre. The smoke passed (exit 0, 31 checks).
  While typing, the Main area eases with the typing camera (Flat 3D, about
  3 px while holding), so that mode prints its camera trace rather than
  checking stillness.
  - With a responsive server, no hold timed out, and each slide started
    0-68 ms (within a frame) after `layout_applied`.
  - With a slow server (client reads stalled 600 ms), the slide starts at
    the budget (327-398 ms) and the late reflow still rewraps the text
    afterwards (PNG frames 9 and 17 of the Flat 2D hide). That is the remaining double change, and only for a server
    slower than 300 ms.
- Regressions (headless): `dock_slide_backdrop_smoke`, `fit_reflow_smoke`,
  `list_docking_smoke`, `dock_fold_rail_smoke`. The first two now wait for
  the timeout by time, not by 200 frames.

Pending:
- GPUI's `dock_slide.rs` `HOLD_LIMIT` is 300 ms in the isolated GPUI tree
  only, verified by a scratch adapter test; the GPUI crate doesn't compile there.
- No macOS or device run; the user's report is from macOS.

## Navigated side panel toggle holds camera and offered area (UI-14, Godot)

2026-12-19, release worktree, uncommitted. Ported the GPUI branch's
`CameraDockHold.gd`. A toggle while in Overview takes a hold before the
reservation changes (`ListDockSpace._apply_panels_hidden`). While it holds:
- the navigation camera keeps the pre-toggle docks
  (`WorkspaceView.camera_region`, read by `TerminalWorld`) until a key, pan,
  zoom, tab change or Main View;
- the offered Main area keeps them too (`window_fit_rect` via
  `_layout_region`, so `RemoteSessionBackend.sync_window_area` makes no
  reclaim and the server doesn't reflow), as do the 3D sheet page and lens
  (`sheet_page_region`, `world_main_frame`), until Main View or another tab;
- `_animate_fit` releases the area before its refit check and claim.

Headless with the Windows extension, Godot 4.8:
- `camera_dock_hold_test` passed 6/6. With `window_fit_rect` reverted to
  the live region, the offered-area case fails.
- `list_docking_smoke` passed, with a new check that each toggle holds
  before its insets change.
- Regression runs: `switch_animation` 16/16, `workspace_edge_pan` 6/6,
  `pane_inspection` 24/24, `navigation_raster` 7/7.

Not ported from the branch: the Zoom To Main dock-follow and the main
detent, which release lacks. Pending: a recording of the UI-14 Overview step
in Flat 2D and Flat 3D on a desktop build.

## Side panel toggle keeps the navigation camera (UI-14, Godot)

2026-12-19, release worktree, uncommitted, unbuilt. In Main View every dock
reservation change (Cmd+B / Ctrl+Shift+B) ran `_refresh_after_resize`, which
also reset `world.navigation_camera`. That reset adaptive zoom, tilt and
projection to rest, after which the adaptive camera eased back in: a second
zoom and perspective movement after each slide. A dock change leaves the
canvas size alone, and `set_dock_insets` says to preserve that projection. Dock
refits now pass `reset_camera = false`. Viewport resizes and Android
keyboard insets still reset. The same split is in the GPUI branch's Godot
(`_refresh_after_resize(false)` for dock refits). Evidence is source only:
WorkspaceView and the adaptive projection need the Graffitty extension, so no
pure test can run here. Pending: the UI-14 Main View step on a build with
the extension, in Flat 2D and Flat 3D.

## Pane titles in session transitions (UI-19, Godot)

2026-12-19, release worktree, source trace only: no code changed, no run. In
every builder, the captured header and title strip uses the terminal
background's alpha and timing:
- Flat 2D: `progress`, or `depth_alpha` in depth mode;
- 3D: the `panel` backing flight, or `DepthMotion.phase`.
In 3D the header strip's recede distance (6% of its own short side) is
smaller than its pane backing's, so mid-fade the title drifts less than its
pane. Its opacity is the same. No fade or handoff fault is proven, so no
change was made. Blocked: the Godot extension can't be built on this Windows
toolchain (MSYS2 make, pkgconf and nasm are missing), and WorkspacePane doesn't
compile without it. Pending: a frame capture of UI-19 on a build with the
extension.

## Native notification helper failures (Godot)

2026-12-19, release worktree, uncommitted. `gft --desktop-notification` answers
one JSON line per notification and exits non-zero (its error on stderr) when
the platform service fails, for example a Windows toast notifier that cannot
be created. Each later notification then starts a new helper that fails the
same way, so Godot warned "Native notification helper exited without a valid
response" once per notification. `SystemNotifications.gd` drains helper
stderr on its own thread (keeping at most 4096 bytes, never logged), names
each exit by status and a safe category, and now warns once per distinct
reason; a repeated reason is silent, a new one warns again. A helper that
cannot start warns once until one starts. Every waiting notification still
completes with the error, and its sender still gets its close report.

Passed headlessly with Windows Godot 4.8 (`tests/run.gd -- notification_focus`,
synthetic helper scripts only): all 8 `notification_focus_test` cases,
including `test_a_helper_failing_the_same_way_warns_once_and_a_new_reason_warns_again`,
`test_a_helper_that_cannot_start_warns_once_until_one_starts` and
`test_failing_helper_drains_stderr_and_reports_one_bounded_reason`. The
runner exits 1 because 14 unrelated test files need the missing Graffitty
GDExtension DLL. Not run: the real helper on any platform. Manual check
pending: on a desktop whose notification service fails, send several
notifications and verify one warning per distinct reason, each with an exit
status and category and no notification text.

## Prefix split punctuation (IN-10)

2026-11-15: shared Rust resolution uses the typed `|`, `_`, `\`, and `-`
characters after the workspace prefix. Shift, Option, and AltGr needed to produce
them do not change the split direction. Explicit modifier bindings keep priority.
The acceptance steps are in [input.md](input.md#in-10--prefix-split-characters-follow-the-keyboard-layout).

Shared Rust and Godot key-event checks passed for ordinary, Shift, Option, and
Ctrl+Alt/AltGr symbol events, including a shifted non-split character. These are
simulated layout events, not physical keyboard-layout or Android device passes.

## Projected graph port spacing (UI-05)

2026-11-14: port rows use projected pane-edge height and actual themed hit targets.
Expanded ports retain at least 44 logical pixels of separation for touch and 28
for mouse input. Five touch outputs fit a 200px pane at quarter zoom; an 80px pane
compacts. Automatic wire routes remain cached while their endpoints follow the
spread ports. Logical ports, edges, permissions and terminal bounds are unchanged.

Passed on macOS: five Rust scene-core geometry tests, the existing
`graph_compact_ports_smoke.gd` fixture in mouse and `--touch-controls` modes
(60 assertions each, no runtime errors/warnings), and 77 graph-editing assertions.
The editing fixture emits its expected warning when undo would overwrite a
concurrent connection change. These are headless layout/hit-testing checks, not
physical Android touch acceptance. Phone/foldable feel and orientation checks
remain pending; no Android build or install was performed for this change.

The refreshed `touch-ports-20261114` mobile demo also passed its complete
desktop-mobile replay against an isolated real server, with direct socket drags
and expanded output rows visible in the rendered overview. This is simulated
mobile input on macOS, not a physical-device E2E pass.

Later on 2026-11-14, the signed Android release was built and installed in place
on an SM-F966N. The installed APK hash matches the built artifact, the app data
directory was preserved, and the launch command succeeded without startup errors
in the app log. The device remained locked, so rendered UI and physical touch
behavior were not verified. The full macOS Android-simulated suite passed only
1 of 33 replays: failures included shader compilation, a stale `MobilePointer`
test property, and fixture connection timeouts. This installation is not an
Android acceptance pass.

## Optional mobile Flat 3D and platform-condition audit (UI-13)

2026-11-13: Android and iOS default to Flat 2D and offer both built-in worlds
under View → World, with all eleven translations. Explicit Flat 3D startup
configuration is honored. The shared mobile checks now cover haptics, floating
control orientation profiles, keyboard-aware camera following, diagnostic touch
targets, font download limits/recovery, render diagnostics and web-only terminal
links. Android's Java IME/insets, launch cover, native text selection, font fallback,
permissions, density scaling, codecs, TLS and credential adapters remain specific
to that platform; iOS retains its own native paths.

Passed on macOS: native extension build, changed-script parser checks, 30 Godot
unit tests (camera following, hyperlinks, orientation profiles, checkpoints and
localization), 7 Rust font-cache/rendering-policy tests, and font-download smoke.
The rendering-policy test covers both Android and iOS hardware defaults.
The simulated real-server `android-retained-transitions` run passes all 51
scenario assertions: World menu selection/checks, both flat renderers, final-frame
colored text, retained Push/Pull rendering, viewport cleanup and surviving shell.
Its obsolete Dust case was removed because the current tab-transition API accepts
only None and Push/Pull. The Flat 3D final frame was visually inspected.

The full runtime harness still **fails** on a shutdown warning about 11 leaked
RefCounted instances. The separate font-local-cache smoke also completes its
assertions with that same warning. This is not a clean E2E pass. Evidence stays
outside Git. The iOS native-only build was queued behind another build's lock
and canceled without compiling; no Android/iOS device run or installation was
performed. UI-13 and the shared iOS control checks still require hardware evidence.

## Flat session-flight framing

2026-11-25: Flat 2D/3D retain each departing session's screen projection while
the live camera restores the next session's zoom. The authored-world kit keeps
world-space travel. Five terminal-presentation unit tests and the deferred 3D
projection check passed. The existing private-server landing harness passed
Fly away and Fly away and in in both Flat renderers with different saved zooms:
all four cases retained departure framing, and 32 rendered landing/live frames
met the 96% colored-marker overlap threshold. The Metal scatter-depth smoke
also passed, including side faces, clipping, landing and interruption checks.
The macOS background guards passed. These are rendered desktop tests; physical
mobile acceptance remains pending.

## Session viewport retention and flight effects (UI-08)

2026-11-14: Fly away and in now prepares the full destination terminal geometry
outside the camera crop, retains its rendering through the flight, and keeps the
assembled image until the normal live crop has repainted. The new
`uv run tests/godot/test_session_effects.py --case landing --evidence <fresh-short-directory>`
regression compares static colored markers in the destination, final animation
frame and six consecutive handoff frames. On macOS Metal, all 32 screenshots
across both flight effects in Flat 2D and Flat 3D matched the settled marker pixels
exactly. The original
fixture had zero cyan-marker overlap at landing and in the blank first live frame.
The native extension build, 10 switch-animation unit tests, and all 223 assertions
in the existing session-effects fixture also pass. These are isolated desktop
renderer tests, not Android device acceptance. No installed app or user server
was restarted.

2026-11-12: session changes capture the departing client view before the transport
changes workspace identity. Desktop windows keep independent in-memory views;
the managed workspace uses its existing device-local store. Delayed autosaves
cannot assign departing tabs to an arriving session. `test_live_session_switch.py`
passes all three tests, including desktop and simulated Android presentations, distinct
pan/zoom round trips, immediate switches, failed switches, new sessions, CLI
completion, retained PTYs and independent observers. Six view-state unit tests pass.

`tests/godot/test_session_effects.py --evidence <fresh-short-directory>` exercises
both flight effects in Flat 2D and 3D, viewport round trips, and CPU/RAM presence
from the first arrival frame. `test_live_session_switch.py` also checks immediate
cached resource delivery after topology, correct destination PIDs, and preserved
CPU baselines for inactive sessions. All pass on macOS Metal with hidden native
windows. Five switch-animation, two resource-monitor, and six view-state unit
tests pass. The desktop and simulated Android switching checks pass; these are
not physical-device acceptance results.

2026-11-12 (later): in the Android manager, moving to a session on another
connected server now plays the session flight too; a finger swipe between
servers keeps its own slide. A temporary probe drove the simulated Android
manager (headless, Flat 3D) against two private servers: same-server and
cross-server changes all showed the session effect, no tab effect, and no
camera discontinuity when the effect ended. A reported jump cut after the last
flight frame on a physical foldable was not reproduced and remains open.

## Software-rendering defaults

`graffitty-client-config::rendering` tests CPU adapter detection, known software
renderer names, integrated/discrete/virtual/headless exclusions, and explicit
world/profile/power overrides. `tests/rendering_defaults_smoke.gd` checks the
native adapter and resolved defaults against the actual active renderer; use
`--expect-software` only when running a real software renderer. This test flag
does not override detection. The session-effects fixture also checks that Off
skips session capture/flight and World Default releases the hold.

Passed on macOS: 38 client-config Rust tests (including four renderer tests),
three OSC protocol tests, 25 Godot unit tests, headless and actual Metal adapter
checks, and the Flat 2D/3D session-effects fixture with Off. The Metal adapter
reported an integrated Apple GPU and retained normal defaults. No real
llvmpipe/SwiftShader rendering pass was run; software classification is unit-tested.

The Android hardware follow-up adds an Adreno case with no configured world or
profile; all five renderer-policy tests pass. Physical Android startup logs show
Godot loading the Adreno Vulkan driver. Android's existing presentation defaults
to Flat 2D, and this hardware path leaves World Default effects enabled. No device
configuration was changed. This is renderer/default-policy verification, not a
physical-device visual-effects acceptance run.

## Mod registration and title folding (UI-09)

2026-11-12: `[mods.<id>]` in `client.toml` now controls bundled overrides and
new panels/pane strips through the shared Rust resolver. Built-in JSON manifests
were removed. Entry paths, ordering, hosts, docking constraints and appearance
are validated before startup; configured props survive native presenter updates.
Title clicks/taps fold individual docked or floating panels and preserve expanded
geometry and saved folded state. Drag/cancel handling stays separate from clicks.

Passed: 34 client-config Rust tests; 40 mod-engine tests including explicit entry
paths, sibling imports and storage identity; `mod_configuration_smoke.gd`,
`mod_defaults_smoke.gd`, `embedded_mods_smoke.gd`, `agent_status_badge_smoke.gd`,
`list_docking_smoke.gd`, and `panel_folding_smoke.gd` (desktop and mobile fixtures).
Floating panels now have an application-drawn title and resize edges. Title
folding and docking consume press/move/release events, with no pointer polling.
A native drag keeps an empty transparent window mapped while its content is in
the preview, preserving the original input stream. Wayland movement/resizing is
delegated to the compositor; folding needs only window-local coordinates.
The folding fixture also passed with real macOS windows at 1.5×, using viewport
injection for native title clicks, preview entry/exit and docking on release.
Headless desktop/mobile fixtures cover same-frame click/release, restored body
layout, canceled touch/mouse release, Escape, second contact, focus loss and
occlusion by another window. Mouse and emulated-touch close-button checks pass.
Expanded/folded native renders were inspected. This is not physical OS
mouse-event evidence.
Five backdrop and ten localization unit checks and the changed-script parser
checks passed. The shared `android-list-docking --simulated` harness passed with
new viewport-injected floating and docked title taps. The existing Android touch
smoke passed in a real macOS window at 1.5×, including floating title fold/unfold.

One unrelated mod test remains failing: `websocket_video_warns_in_yellow_with_its_reason_in_the_tooltip`
expects a text `!`, while the current status-line script draws `triangle-alert.svg`.
The 40-test run excludes that assertion after recording its failure. No physical
Android/iOS run, Windows/Linux run or production installation was performed.
Wayland was not exercised here; native cross-window docking still requires shared
desktop coordinates. Filesystem/process mod APIs remain unavailable.

## Confirmation action layout and local server close (UI-05)

Window close (×) never ends a session: local windows show Cancel, Kill Server, and Detach from left to right. Remote windows show Cancel and Detach. On 2026-11-17 the native
`tab_window_e2e.py --scenario close --gpu` route passed (Cancel/Enter, Detach of
an idle window keeping its session and shell, root promotion, reattach, and a
final-window Detach that quits the app while the owner keeps running), as did
`--scenario close-server --gpu` (final-window Kill Server quits the app and the
owner exits). The French close-dialog capture was inspected. `remote_window_close_smoke.gd`
passes for offline, Cancel, Detach, disconnect-while-confirming and federated
windows. On 2026-12-14 the local window-close replay verified that Detach starts
focused and that one Tab followed by Enter cancels the prompt and keeps the shell
alive. The three-action `responsive_dialogs_smoke.gd -- --local-close` replay passed
in all eleven languages, including its keyboard-inset and rotation checks.

The `test_live_sessions.py` local-server-close case passes against disposable real
servers: authenticated loopback WebSocket shutdown is rejected, local attached
and detached PTYs end, and a separate remote server stays usable. The CLI/server
build, Godot script checks and all ten localization tests pass. These are desktop
and simulated-layout results; no physical Android/iOS run or installation is claimed.

## iOS/iPadOS port (minimum 16.0)

`tests/tools/test_build_ios.py` passes eleven build-configuration tests: minimum OS and
bundled mod assets, signing-input validation, all eleven permission localizations,
remote-client startup, framework deployment stamps, and export verification. The ARM64 release extension links with the iOS Keychain
adapter and iOS-specific bindings. Godot import/export, the signed Xcode device
build, and strict/deep signature verification pass. The extension and app executable
have iOS 16.0 Mach-O minimum versions; the app plist also declares 16.0
(lowered from 18.0 so iPadOS 16 hardware can run it; earlier evidence below was
recorded against 18.0). All 31
client-config Rust tests and four headless touch-config tests pass. These are build
and unit results, not iOS physical-device E2E. Xcode currently reports the intended
physical device unavailable. Reuse the remote-client and touch-control
scenarios from this document when it is connected, unlocked, trusted, and in
Developer Mode; do not count the Android evidence as iOS evidence.

Reviewed native media adapters: 24 `graffitty-dictation-audio` tests pass with
`device-capture`, including cancel/restart ownership, permission waits, interruptions,
and worker panic completion. All 18 Chromium video tests pass on macOS with
`--include-ignored --test-threads=1`: hardware H.264/HEVC, cropped sizes,
NV12/RGBA colors, split parameter sets, resolution changes, and corrupt-input
containment. Godot headless tests pass: dictation (13), chromium_events (25),
and localization (10). Failed microphone polls discard queued and same-poll audio;
normal stop still flushes its tail. App pause/resume releases hardware decoders,
acknowledges queued frames, retains the displayed texture, and rebuilds at the
next keyframe without rejecting the codec.

The reviewed ARM64 iOS build and final repackage pass deep/strict signature,
signing-team, bundle-ID, every Mach-O minimum version, and permission-localization
verification. Both app and embedded framework plists now agree with the iOS deployment-target
binaries (Godot's generated framework stamp had incorrectly said 15.0). Permission
purpose strings and new audio errors have all eleven translations. These are not
physical iOS microphone or video passes. Pending:
UI-06 microphone permission/interruption/stop/cancel cases, and a real remote
Chromium stream on iOS (H.264/HEVC capability negotiation, pixels, resize, rotation,
background/resume, recovery and PNG fallback). No AV1 or zero-copy texture
support is claimed for iOS.

## Default docking and embedded mods (UI-07 / UI-09)

Headless `mod_defaults_smoke.gd`, `status_line_smoke.gd`,
`embedded_mods_smoke.gd`, `tab_list_scroll_smoke.gd`,
`tab_list_touch_smoke.gd` and `command_line_layout_smoke.gd` pass.
They cover first-open left/bottom placement, deliberate floating placement,
mod text/hit regions, touch cancellation and momentum, and command-line bounds.
The 12 `adaptive_zoom` unit tests and `cargo test -p graffitty-mods` pass.
`tab_search_smoke.gd` remains blocked by its replay's pane split not creating a
window, before search assertions. Dock fixture shutdown reports three leaked
objects. No installation, visual acceptance or physical-device E2E is claimed.

## Pane Status rename and Resource Monitor table (UI-09R)

The focused-pane panel formerly called Resource Monitor is now **Pane Status**
(`pane-status`, `PaneStatus`, dock key `pane_status`); earlier entries in this
file that name the Resource Monitor's readout, rails or band docking describe it.
**Resource Monitor** is now the all-pane table (`resource-monitor`,
`ResourceMonitor`, dock key `resource_monitor`).

Passed headless: `cargo test -p graffitty-mods --test resource_monitor` (4: rows,
captions, pinned totals with the per-computer CPU mean, click-to-focus; header
sort cycle, right-edge resize, drag reorder, persistence across copies;
computer/session filters with **All**, captions without the chosen computer,
computer/session sorting; compact rail), `cargo test -p graffitty-client-core --lib
pane_resources` (3), `resource_monitor_smoke.gd` (published rows, live sample and
total updates, a closed pane leaving, row click focusing its pane), and
`mod_defaults_smoke.gd`, `pane_status_drag_smoke.gd` (desktop and `-- --android`),
`pane_status_band_docking_smoke.gd` (top and `-- --bottom`), `pane_header_smoke.gd`,
`agents_dialog_smoke.gd`, `status_line_smoke.gd` and the localization unit tests.
Not run: the client scenarios that need a standalone server, a physical Android
device, visual acceptance, and remote or multi-window use of the table.

Pane column, sideways scrolling and touch hold-to-drag (2026-11-10). Passed
headless: `cargo test -p graffitty-mods` (resource_monitor 6, including `%N`
numeric sort and a 360-pixel panel scrolling sideways while vertical wheels and
drag-reorder still work), `resource_monitor_touch_smoke.gd` (finger slide scrolls
columns without focusing a pane, sliding past the panel's edge returns fully,
hold-then-drag reorders a header without scrolling), `resource_monitor_smoke.gd`,
`list_touch_scroll_smoke.gd`, `tab_list_touch_smoke.gd`, `status_line_smoke.gd`
and the localization unit tests. The compact status line's prefix chip now shows
the configured chord as a keycap instead of ⌘; no test asserts that form yet.
Not run: a physical Android device or an installed build.

## Pointer capture and horizontal thumb regression (UI-09R)

Passed: `cargo test -p graffitty-mods --test render --test resource_monitor`
(7 renderer tests, 11 Resource Monitor tests), including draggable horizontal
thumb, header drag leaving and returning, release outside ending a resize, and
horizontal-resize cursor. `cargo check --manifest-path
frontends/godot/extension/Cargo.toml` passed. The count header is intentionally
`#procs` in all languages; its tooltip remains localized.
The full mods suite has an unrelated status-line warning-color assertion failure.
Not verified: an installed build, physical mouse/trackpad or Android device.
These are engine tests, not physical-device E2E evidence.

## Translucent panels, scrollbars, filters and live column drag (UI-09R)

`mod.json`'s `background_opacity` makes a panel's surface translucent (the
Resource Monitor uses 0.78); overflowing mod lists show a scrollbar by default
and its thumb drags; macOS trackpad pan gestures scroll mods; mod popups paint
above the rows they cover (`ModView` numbers canvas items in paint order).

Passed: `cargo test -p graffitty-mods` (render: default scrollbar and thumb drag,
timer cancel, Pane Status readout scrolling instead of squashing; resource
monitor: multi-select Server/Session filters with All, arrows, live drag preview
with eased columns, vertical row scrolling, plus the earlier table tests), and
headless `resource_monitor_smoke.gd` (manifest opacity, one translucent surface
when docked, per-pixel transparency floating, opaque panels unchanged),
`pane_status_drag_smoke.gd`, `pane_status_band_docking_smoke.gd`,
`mod_defaults_smoke.gd`, `agents_dialog_smoke.gd`, `sessions_dialog_smoke.gd`,
`list_touch_scroll_smoke.gd`, `list_docking_smoke.gd`, `status_line_smoke.gd`.
A windowed macOS capture of the fixture showed the docked panel at 78% over the
workspace, the filter list opaque over the rows, the arrow and funnels, and the
floating window's viewport at alpha 0.78 with per-pixel transparency set. Not
verified: the desktop blur behind a floating panel, a real trackpad swipe,
Windows, Linux and Android.

## SwiftKey Ctrl+Enter investigation (IN-03)

The disposable native `tests/android/test_android_ime.py` instrumentation passed on an
Android foldable with a new balanced Ctrl-down / Enter-down / Enter-up / Ctrl-up
case followed by plain Enter. Native callbacks preserve Ctrl and release it.
This injects InputConnection events; it does not tap SwiftKey's modifier/Enter
keys or verify terminal bytes. The reported real SwiftKey-versus-accessory Ctrl
mismatch remains unresolved; no production fix or installation is claimed.

## Hangul syllable streaming (IN-02)

2026-12-21, macOS host. Three isolated Rust tests of the iOS scratch
buffer passed. The two new tests failed before the change. The replay
keeps ㄹ and its vowel strokes together until the keyboard replaces them.
The actual 10-key keyboard callbacks and terminal output on iPad are
unverified.

`tests/android/test_android_ime.py` passed on an Android tablet with new cases: a
whole-word Korean composition sends each finished syllable and previews only
the open one, Backspace into a sent syllable erases and reopens it, committing
the word sends only the remainder, and a Japanese composition stays local until
committed. This replays InputConnection calls; no real keyboard was typed on,
no terminal bytes were recorded, and the app was not rebuilt or installed.

## iOS keyboard insets and composition (UI-04, IN-11)

On 2026-12-21 all 13 hardware key routing tests passed on macOS, including
Caps Lock, LANG1 and Ctrl+Space with and without a focused text view.
The iOS release target passed cargo check. Physical 한/A and Globe switching
still need an iPad run.

On 2026-12-20 all 12 hardware key tests passed on macOS. The recovery
test checks that an active editor, native field or modal blocks a retry.
The iOS arm64 release build succeeded. The 500 ms timer, physical keyboard
and Hangul composition still need an IN-11 device run.

The 11 Rust tests in `fork/gpui-mobile/src/hardware_keys.rs` passed on
macOS on 2026-12-19. They cover printable hardware input when the Metal view
has focus, shortcut consumption, and routing composition to UIKit. On an iPad
simulator, XCTest sent individual key presses to the release app. The server
name showed `abc123` and the terminal showed `abc123xyz` exactly once. IN-11
still needs a physical keyboard, including Hangul composition.

Godot unit tests in `tests/unit/android_keyboard_lifecycle_test.gd` check that
the iOS poll reports each keyboard height change once and that a shortcut-bar
height hides only the touch key row, never on Android. Run them with
`godot --headless --path frontends/godot/project --script tests/run.gd`.
The iOS composition shim was checked with software keyboards in the iPad
simulator. No physical iPad or hardware-keyboard run is recorded; these do not
establish UI-04 or IN-11 on iOS.

## `@graffitty/playwright` launch and placement

`launch()` creates a chromium pane, places it with `pane.place` (which now shows
a hidden pane), retries a not-ready page, attaches, and `close()` removes it.
The package now accepts the session server's `ipc://` endpoint (previously it
passed that string to `net.connect` and could not connect from server-backed
terminals) and loopback `tcp://`. Passed: 8 package unit tests; the real-GUI
`tests/e2e.py` (Node and Bun attach, Playwright Test fixture, revocation, and
hidden `launch()`); a live run from a server-backed terminal (`ipc://`, create,
place, attach in 1.3 s, trusted click, close). The E2E fixture serves the
frontend API, which has no `pane.place`, so visible placement is covered by
the live run and Rust tests (`shown_hidden_pane_placed_beside_joins_the_tiles`,
CLI `chromium_new_placement_follows_creation`). The installed server predates
show-on-place, so the live pane was placed but stayed hidden.
The E2E now uses a short `/tmp` directory: macOS's default temp path made the
terminal holder socket exceed `SUN_LEN`, failing server startup.
`test_graffitty_cli.py`: 18 pass; two agent-hook tests time out with or without
the inherited environment, unrelated to these changes.

## Agents in-place titles, nvim zoom settle and centered reveal

Agents rows update titles in place; only structural changes rebuild, so hover
Pin no longer flickers and clicks survive retitling (`agents_dialog_smoke.gd`).
`FramingSettle` (scene-core) keeps adaptive zoom from following transient
alternate-screen clears: 12 typing-camera Rust tests and 14 `adaptive` Godot tests
pass. Fitting panes are centered by keyboard reveal when not fully visible: 9
workspace-core navigation tests and 10 navigator tests pass. `pane_inspection_test`
still fails 10 cases on the pre-existing missing `workspace_chrome_bottom` fixture.
No nvim session was recorded on screen; the zoom sequence is unit-level evidence.

macOS: release package passed `check-package.py` and was installed in place.
`gft restart-server` kept all 18 terminals. A first restart accidentally ran
before replacement (an aborted install step) and lost one Chromium pane, which
restart-server does not preserve; the second ran on the new build. The GUI
frontend was not restarted, so frontend changes are not yet live.

## Agents server/session captions (UI-07)

Headless `agents_dialog_smoke.gd` passes: captions appear above row groups, repeated
server/session contexts are skipped, local agents show only the session, and the
caption uses 10-pixel text. 7 `agents` unit tests pass, including manual/automatic/ID
session labels. No visual review, physical device run or installation.

Later: the caption no longer has a fixed 14 px height (its 10 px text was cropped);
it sizes to its text and tucks against its row. Graphical
`agents_status_ring_smoke.gd` passes on macOS: the idle ring and done dot are drawn
as true circles, mirror difference 0.00, where the whole-pixel style box had made a
7 px ring with a 1.5 px stroke lopsided (2 px on one side, 1 px on the other).

## Wrapped mod text no longer overlaps; status line icons when narrow

Pane Status lines overlapped in a narrow sidebar on the Android foldable. The mod
painter measures and draws text with one shared paragraph; drawing a one-line
label left it without word wrapping and limited to one line, so a wrapped line
was then measured one line tall and the next line drew over it. Measuring now
resets both. `pane_status_wrap_smoke.gd` passes (wrapped lines, no overlap) on the
rebuilt extension. The status line gets its width as a mod prop and, when its
labels would not fit, shows the effect switches as icons (accent when on, dim when
off), the prefix as a key cap of its chord (another agent's follow-up change) and
the agent count without the word. `status_line_smoke.gd` passes 29 checks,
including 360 px fit, no labels when narrow, tooltips, and labels returning when
wide; a graphical capture at 900 and 420 px was reviewed. Installed on the
foldable without Godot errors; its screen was asleep, so no device screenshot.

## Floating buttons on top of everything (UI-02)

Floating buttons were at canvas layer 110, under the command line, notifications
and every embedded window (floating panels, dialogs, popups at Godot's layer
1024). They are now layer 2000. Drawing on top was not enough: Godot hands a
press inside an embedded window to that window and focuses it, ignoring layers
and its mouse-passthrough settings (read in 4.7.2 `Viewport::_sub_windows_forward_input`
and confirmed by probes). Each button therefore has an invisible, unfocusable,
always-on-top embedded window over it that absorbs the emulated press and clears
panel focus without taking it, so the touch reaches the button and typing stays
put; real mouse input on it is handed to the button. `floating_buttons_on_top_smoke.gd`
passes 7 checks five times in a row (drawn over a focused panel, touch, focus,
typing, mouse, hidden button releases the area); one earlier run failed the mouse
check once. `floating_buttons_smoke.gd`, `floating_capture_smoke.gd`,
`touch_menu_smoke.gd`, `mobile_floating_chrome_smoke.gd`,
`touch_keybar_repeat_smoke.gd`, `android_list_docking_smoke.gd` (52), the unit
suite (layer-order test updated) and simulated `android-list-docking` and
`android-text-size` pass. The `⋯` menu pill is unchanged (menu layer). No device run yet.

## Swipe-up Enter slide track (UI-02, UI-06)

Passed on 2026-12-10, SM-T733 tablet, `com.graffitty.client` 0.0.15 built from
this branch, `adb` input and mid-swipe screenshots:

- A press or a tap on the keyboard button shows no track; a tap toggled the
  keyboard.
- Rising shows a neutral track exactly the drawn button's width, centred on it,
  and only the 80 px travel longer, ↵ at its top. At the end the button's top
  meets the track's top, covering ↵, and the whole track is purple.
- A 52 dp slide left `echo public-ok` unsent; a full slide ran it.
- A hold with 5 dp of jitter moved the button and sent nothing.

Not checked on a device: the microphone's track (no RECORD_AUDIO grant on that
install) and swiping a notification away (no notice could be raised there; the
`notifications_smoke` swipe checks pass headless). `floating_buttons_smoke`
passes its keyboard checks on the real `RemoteManager.add_keyboard_button`
(tap, still hold, hold after a rise, track fit, Enter only at the end); its
"floating panel keeps touches on its title" check fails before this change too.

## Touch selection: copy pill and handles (UI-15)

Passed on 2026-12-11, SM-T733 tablet (Android), `com.graffitty.client` 0.0.15
built from this branch, `adb` input and screenshots:

- A double tap selected a word with the keyboard down. The copy pill showed
  above it, with accent teardrop handles at both ends.
- Tapping the pill copied (Android's "Copied" toast), cleared the highlight,
  hid the pill and handles, and left the keyboard closed with no resize.
- The end handle extended the selection three rows; the pill hid mid-drag and
  returned on release. The start handle held at the top edge scrolled into
  history. At the top row the pill went below the selection.
- A tap elsewhere cleared everything; a small swipe hid the pill and kept the
  handles; scrolling the selection off screen hid both.
- Unchanged on the same build: the keyboard button's tap toggle, hold to move,
  and the slide track's Enter.

Not tested on a device: iOS/iPadOS and any other touch platform, and the pill
inside the terminal's top when a selection fills it (headless only).
`touch_selection_smoke.gd` passes (0 failures, including the MobilePointer
hooks); `touch_scroll_smoke.gd` (33) and unit `mobile_pointer` (1) and
`touch_navigation` (22) pass.

## Touch controls: `[touch]`, mod faces, clean outlines (UI-01, UI-02)

The Android-only "Android controls" profile is now "touch controls"
(`InteractionProfile.touch_controls()`, `--touch-controls`, `TouchKeyBar`); the
`android` bindings platform key is unchanged. client.toml `[touch]` chooses the
strip keys (built-ins or `{label, action, text}`) and the floating buttons,
validated in `client-config` (3 new Rust tests). The bundled `touch-controls` mod
paints every face; native buttons keep input and chrome. A graphical capture of
the strip (plain, Ctrl armed, Alt and Shift locked) and the floating buttons
(keyboard, microphone, stop, disabled, recording, text size) against the
committed code: the strip is pixel-identical; the text-size pill differs in 2
pixels; icon faces differ only along anti-aliased edges (114 pixels, at most
35/255), because the mod rasterizes SVGs at 2×. Floating buttons and the `⋯` pill
now draw their outline as a true curve (`RoundOutlineStyle`): ring brightness
spread fell from 45–110 to 31–56 with no bright seam dots.
Passing: `touch_config` unit tests (4), `android_prefix` (11, updated for faces),
full unit suite except the existing pane-inspection failure,
`touch_keybar_repeat_smoke.gd` (28), `floating_buttons_smoke.gd`,
`floating_capture_smoke.gd`, `touch_menu_smoke.gd` (17), `android_ime_keys_smoke.gd`
(7), `mobile_floating_chrome_smoke.gd`, `android-text-size` (simulated). Also
failing on the committed tree, not from this change: `mobile_menu_smoke.gd` (3
menu-open checks), the dictation replay's server half (transcription disabled in
the isolated server), and an intermittent Android docking edge-resize check.
`android-main-area-keyboard` (simulated) now passes after correcting its expected
area to include docked panels and exclude the floating menu, enabling actual
portrait/landscape simulation, and handling wrapped terminal output. See the
event-driven panel and keyboard results below. No physical-device run yet.

### Copy/Paste and navigation keys, strip scrolling, Shift+drag selection (UI-01, IN-05)

The default strip is now Copy, Paste, Esc, Tab, Ctrl, Alt, Shift, the arrows,
Home, End, PgUp, PgDn. An overflowing strip opens at its left end and scrolls
under a sideways finger drag handled by `TouchKeyBar` itself (no scroll bar);
the drag cancels the pending press of the key it started on. With Shift armed
or locked, `MobilePointer` routes a one-finger terminal drag as a pointer drag,
so the existing pointer chord attaches Shift and the terminal selects locally.
Passing, headless on macOS: `client-config` touch tests (3),
`touch_keybar_repeat_smoke.gd` (39, including the narrow-strip scroll, no tap
or latch from a drag, one tap after scrolling, and the four navigation keys),
the unit suite (663, with new `touch_config` and `mobile_pointer` cases),
`touch_scroll_smoke.gd` and `workspace_pointer_smoke.gd` (15).
`touch_controls_visual_smoke.gd` now shows its strips (they were hidden before
the capture) and adds a phone-width strip scrolled to its end; the capture was
inspected by eye only. Not run: any Android or iOS device, the strip on a
folded and unfolded foldable, and Shift+drag selection plus Copy against a real
mouse-reporting application. An arrow key still sends once when a strip scroll
starts on it, because arrows act on touch down.

Follow-up: the strip is a clipped row that `TouchKeyBar` places itself, not a
`ScrollContainer`, so it can also slide right past its resting place until its
first key is at mid-screen (one-handed reach on an unfolded foldable).
`touch_keybar_repeat_smoke.gd` now has 44 checks (both limits on a narrow and a
wide strip, taps where the strip was slid to); the unit suite still passes
(663) and the visual smoke adds a slid strip, inspected by eye. No device run.
A flick now glides on the shared `TouchScrollMotion` momentum:
`touch_keybar_repeat_smoke.gd` has 51 checks (glide continues and slows, a
touch brakes it without sending the arrow under the finger, a hard flick stops
at the end), passing three runs in a row headless; the feel on a device is
not verified.

## Link menu for file links and under mouse reporting

A right-click on an OSC 8 `file://` link already opened the link menu in a plain
shell. Inside mouse-reporting apps (agent TUIs, editors) the right-click went to
the app instead, so no menu. The terminal now handles a right-click on a link
itself, with or without Shift; off-link right-clicks still reach the app, and
explicit right-button bindings still win. The app never sees a half click.
`workspace_hyperlink_menu_smoke.gd` (graphical replay, real server) passes with new
file-link checks: menu opens, Copy Link Address copies the `file://` URI, and the
menu opens under mouse reporting. `terminal_hyperlink_smoke.gd` passes 21 checks
after its old Shift-only expectation was updated; hyperlink unit tests pass (6).

## Status line prefix keycap at every width; switch icons with labels

The prefix switch is now the compact keycap at every width (its tooltip still
reads "Prefix <key>"), and the wide layout's switches show their icons, colored
when on, beside the labels instead of a dot. Headless `status_line_smoke.gd`
passes, asserting the keycap with no "Prefix" label when wide and the tooltip.
Not run: a physical Android device or an installed build.

## Status line prefix switch and touch zoomed-out close

The status line gained a prefix switch: labelled with the configured prefix key,
lit while the prefix is armed, a tap runs the new `TogglePrefix` action (also a
bindable registry action). The mod reads `prefix()` and the host publishes it on
every prefix arm/cancel. Headless `status_line_smoke.gd` passes 25 checks,
including arming and cancelling from the switch. `agents_dialog_smoke.gd`,
`sessions_dialog_smoke.gd` and `list_docking_smoke.gd` still pass; client-config
binding tests pass with the new action. "Prefix" has all 11 translations.

With Android controls a compact (zoomed-out) pane header no longer shows its ×;
narrow headers at normal zoom and desktop compact headers keep it. `pane_header`
unit tests (8) and `pane_header_smoke.gd` (13) pass. No device run yet for either.

## Pane-title status and automatic session selection

Headless validation passed: 7 pane-header tests, 18 remote-manager tests and the
server-browser smoke. Rust validation passed: 20 remote-auth tests, 4 saved-connection
tests and `cargo check -p graffitty`. Running/busy pane-title spinners are removed;
waiting indicators and other agent badges remain. Blank connection sessions remain
blank through editor, persistence and authentication, allowing server-owned automatic
selection/naming instead of inventing `main`. Explicit names remain supported.
No installation or physical-device acceptance was performed for this change.

## Android last-connection restoration (UI-12)

2026-12-20 on macOS, 41 transport and 225 client-core tests passed.
`silent_remote_wakes_an_idle_session_and_times_out` keeps a TCP connection
open without a reply. `queued_pong_after_resume_prevents_a_false_disconnect`
drains a queued reply before evaluating the deadline. Both use loopback
WebSockets with forced deadlines. The Android offline badge, elapsed timeout
and Tailscale recovery still need a device run.

Passed headlessly: 17 `remote_manager` unit tests, 5 `remote_view_state` unit
tests, and `server_browser_smoke.gd`. Coverage includes persisted selection and
clear, normal authentication/session restoration, missing credentials, removed
and transient entries, offline workspace retention, explicit manager cancellation,
and disconnect. These are fixture/unit checks, not real Android background/resume,
VPN recovery or process-death E2E. Physical phone/foldable acceptance and production
installation remain pending.

## Dense lists and invisible stack dividers (UI-08 / UI-09)

Headless `agents_dialog_smoke.gd`, `sessions_dialog_smoke.gd` (desktop and
`--android-controls`), and `list_docking_smoke.gd` pass. They cover tighter
spacing, mobile footer suppression, stable five-row-capacity thresholds, and
invisible full-gap stack targets with zero/8/24-pixel gaps. The Android docking
smoke passes corner/edge resize and stack-divider touch checks, but still fails
the embedded-title dock and undock checks headlessly; it is not an overall pass.
No physical-device run, visual acceptance or production installation was done.
This supersedes the older always-visible compact Add server and painted horizontal
separator requirements below; historical results describe their tested builds.

## Mods, panel windows and band rows (UI-09)

Headless `agents_dialog_smoke.gd`, `sessions_dialog_smoke.gd`,
`status_line_smoke.gd`, `status_strip_events_smoke.gd` and
`agent_status_badge_smoke.gd` (the per-pane `pane-strip` mod: published samples
and agent events re-render it synchronously, hover shows the history tooltip), `pane_status_drag_smoke.gd` (desktop and `-- --android`),
`pane_status_band_docking_smoke.gd` (top and `-- --bottom`),
`status_line_band_touch_smoke.gd` (a tap on a compact bottom band's switch
presses it; its label still drags the band) and
`list_touch_scroll_smoke.gd` drive the JavaScript mods through the engine's hit
regions and text runs: sections, captions, folds, pins, session switching, the
status line's adaptive zoom, tilt and pane zoom switches, compact rails/rows, side-by-side band cells, a second band
row with its own height, persistence and touch scrolling. `cargo test -p
graffitty-mods` covers layout, tracked reads, hover styles, scrolling, timers and
storage. These are headless checks, not physical-device or visual acceptance.

## Dock preview presentation ownership (UI-09)

Headless checks pass for `tests/list_docking_smoke.gd` and
`tests/pane_status_band_docking_smoke.gd` (top and `-- --bottom`). They cover
live compact/expanded preview transitions, drag-frame updates, deferred size
updates, exact destination bounds, and cancellation. Shared Agents/Sessions list
fixtures exercise narrow/wide rails on both sides; Resource Monitor exercises
32-pixel horizontal rows and expanded readouts. `sessions_dialog_smoke.gd`,
`agents_dialog_smoke.gd`, and `pane_status_drag_smoke.gd` also pass.
These are headless geometry/lifecycle checks, not physical-device dragging or
native OS title-drag acceptance. Device visual confirmation remains pending.

## Fold-size profiles (UI-10)

The current four-profile change passes `tests/run.gd -- floating_profiles`: two unit
cases covering independent cover/inner × portrait/landscape keys, saved anchors,
default-layout seeding, controller recreation, ten four-profile cycles, keyboard
independence, and drag cancellation on rotation/folding. This supersedes the prior
rotation-shared profile checks. The signed Graffitty release APK build passed.
The unit tests use injected display sizes. Physical four-layout acceptance remains pending.

### Shared profile key and ⋯ menu geometry (UI-02, UI-10)

On 2026-12-18 the shared Rust profile and menu geometry tests passed.
The headless Godot suite passed both `floating_profiles_test` cases and
both `mobile_menu_layout_test` cases. The headless `mobile_menu_smoke.gd`
check also passed with the key strip visible.

Run `cargo test -p graffitty-scene-core --lib -- floating_profile mobile_menu`
to check the shared rules. Physical four-layout and narrow-phone menu
acceptance remain pending.

## Saved-server order (UI-08)

2026-11-13: workspace-manager cards show only server identity, address and
connection status. Their duplicate identity tooltips and session-number row are
removed from the shared desktop/Android/iOS UI; the actions hint and accessible
server details remain. Mouse and touch-profile `server_reorder_smoke.gd` runs
pass headlessly, including lift, movement, landing, persistence, cancellation,
and no card tooltip. The stale `workspace` field was removed from that fixture's
saved-server records to use the current server-only schema.

The server-browser smoke, 20 remote-manager unit tests, 4 server-card unit tests,
and `test_remote_resume.py` with the current release server pass on macOS. The
resume fixture verifies the second tab, focused view, pan/zoom and retained PTY
through chooser return, reconnect and disk restore. Three terminal-theme tests
pass. These are desktop
headless and injected-input results, not physical Android/iOS acceptance.

Background correction: terminal color remains gray (`#282c34`) on every
platform, with its configured pane opacity. Blue-gray (`#3b4452`) belongs only
to the surrounding space in both Flat renderers when native window transparency
is unavailable. Android opens Flat 2D. The rendering-defaults smoke checks the world color
separately from the terminal theme and opacity, including mobile project
overrides and an explicit terminal color. Hardware validation is recorded
separately from these configuration checks.

The corrected rendering defaults pass with headless (blue-gray Flat space)
and native macOS Metal (gray space), while both retain gray terminal colors and
configured pane alpha. Three terminal-theme and three Flat settings unit tests
pass. All 26 world-compositor pixel checks pass on Metal, including transparent,
partial, and opaque fills and wallpaper alpha. These do not establish an Android
physical-touch E2E pass.

The signed Android APK (`bce0e1d5d9a6ca93c84caf39d5a6b2423503c0edc12bd6ddfebda6ecbd6b3b11`)
was installed in place on the Android 17 foldable. Its running Flat 2D view
shows the blue-gray world gutter separately from the gray terminal pane; a
device capture confirms distinct colors after compositing. Startup has no
script errors, and the application identity and data directories are retained.

The shared order uses the saved-connections array. Focused validation passed:
`cargo test -p graffitty-transport --lib saved_connection` (3 tests),
`tests/run.gd -- sessions` (7 tests), `tests/sessions_dialog_smoke.gd`, and
`tests/server_reorder_smoke.gd`.

2026-11-12: workspace-manager cards no longer use GUI drag and drop. On a
foldable, hold-and-drag did nothing: the touch scroll page raises a hover shield
after every press, which hid the cards as drop targets. The card now follows the
pointer itself. `tests/server_reorder_smoke.gd` passes headless in both mouse
mode and `-- --touch-controls`, pushing pointer events through the real server
list page (shield included): lift, follow, gap, landing, Rust persistence,
grouped sessions, edge auto-scroll, Escape, click-still-opens, and a swipe that
does not lift. These are injected events, **not** a physical-device pass; the
swipe-scrolls assertion only runs where the platform reports a touchscreen.
UI-08 physical touch checks remain pending on phone and foldable. The build
was installed on a foldable, but no reorder gesture was performed there.

## Compact touch menus (UI-05)

Unchecked touch-menu options now use the shared outlined checkbox/radio icons,
including disabled states. A separate indicator preserves the command icon and
label position when toggled. The expanded `touch_menu_smoke.gd -- --touch-controls`
passes 34 checks with Metal at 1.5× scale, with the rendered indicators inspected.
The updated `android-touch-menus` passes 42 checks in desktop simulation, including
unchecked options in the real View menu. The two shared accent unit tests and the
changed scripts' parser checks also pass.

On an SM-F966N running Android 17, the updated scenario completed all 42 injected
touch checks without runtime errors. Its recording transfer exceeded the runner's
30-second timeout; recording/log collection and disposable-package cleanup were
completed separately. The recording exposed a stale native launch cover, so that
run is not a visual menu acceptance pass. A build made during Java package renaming
had retained the old Application class in its cached template. Template reuse now
checks that class, and Java/Dex compilation clears obsolete outputs. After a clean
signed rebuild, the installed APK hash, manifest and classes matched; the production
chooser opened normally, and checked/unchecked outlines in the server editor were
visually verified on the device. The editor was closed without saving changes.

`android-touch-menus` uses the existing runtime harness and a real server. The
final implementation passed desktop simulation and a physical SM-F966N APK run:
37 checks, no failures or runtime errors. It covers bounded menu size, touch-row
scrolling to the final command, cleared highlights, no activation on drag release,
opener toggling, shared Back dismissal, submenu navigation and preserved terminal
sessions. The disposable package was removed; production app data was untouched.
Test APK SHA-256:
`1c8ebf274acdbeac9180ac47d87641cc34d036aec869b60c659125e8aeaf478a`.

`tests/touch_menu_smoke.gd -- --android-controls` also passed 17 assertions,
covering 1.5× scaling, repeated unchanged layout/inset updates during scrolling,
disabled items, cancellation, extra fingers, exactly-once command selection,
keyboard navigation, keyboard-safe bounds and canceled deferred opening. Adjacent
validation passed: 14 remote-manager tests, 2 popup-chrome tests, 3 hyperlink-menu
tests, 58 Chromium-filter tests and the desktop mobile-menu smoke.

Retained failed evidence: an initial device attempt was interrupted during APK
transfer. A subsequent device run passed, but the final resize-cancellation change
then failed scrolling: unchanged inset/layout notifications canceled the gesture.
Cancellation now requires changed geometry, with a regression assertion; the
final simulated and device runs above passed. These are automated injected touches
on hardware, not human-confirmed smoothness, real IME/rotation/folding acceptance,
or a physical Android Back gesture. Production installation is not part of this
validation. Private artifacts remain outside the repository.

### GPUI pressed rows (UI-05)

**Replay passed (macOS, state only), 2026-12-19.** A macOS release build
(`macos-wgpu`) on a private server ran
`graffitty-gpui --smoke-test --touch-controls --test-touch-menu-press` and
exited 0 with "Touch menu press replay passed". It checks pressed state only:
no pixel or physical-device evidence.

The GPUI presenter (`context_menu.rs`) shows a
pressed row while a finger is held. A lift still on that row activates it
directly from the raw touch (`press_listener`), not through GPUI's tap
recognizer: that recognizer sends both the down and the up at the release
point, and a long-held lift did not open the row (the Mac replay stalled in
stage 5). A lift inside the menu that did not scroll cancels the recognizer's
touch, so no synthesized click or right-click follows. The unit tests in
`context_menu::tests::touch` cover the held row, a resize that leaves it under
the finger, a release 2 pt past a row edge,
drag off and back, a scroll past the slop, cancel, a second finger, disabled
rows, the topmost menu claiming a press, and a fresh tap after a cancel.
`graffitty-gpui --smoke-test --touch-controls --test-touch-menu-press`
(`smoke/menu_press_touch.rs`) sends raw touches to the real touch `⋯` menu
through `Window::dispatch_event`, so the GPUI tap recognizer also sees them
and must not add a second activation. It scrolls the target rows into view
when they paint off screen. macOS
keeps its menu bar and draws no `⋯` menu; this replay alone floats the same
menu there (`Controls::smoke_menu`). It needs a
menu level with two adjacent submenus, so a wrong activation only opens a
submenu. It checks:
- a release 2 pt past a row edge activates nothing;
- a row held past the long-press delay stays pressed and then opens once;
- drag out and back, cancel and a second finger clear the press and activate
  nothing;
- a fresh tap then opens the row once;
- a swipe that stays on the row but passes the tap slop clears the press, and
  its lift (after a rest, so no glide brakes later presses) opens nothing;
- on a level with a separator, a press on each separator, heading or disabled
  row between two enabled rows highlights no row and its tap opens nothing; a
  control press on an enabled row there does highlight it.

A disabled row is only pressed when the chosen level has one at run time;
separators are required.

It checks the pressed state, not the painted pixels.

## GPUI pane drop across a concurrent change

**Replay and unit tests passed (macOS), 2026-12-19; no device pass.** A macOS
release build (`macos-wgpu`) on a private server ran
`graffitty-gpui --smoke-test --test-stash-drop`; all 5 cases passed: plain
drop, focus bump, physics anchor, a conflicting server move wins, and a long
native mouse-up with zero clicks. The unit tests below also passed.

A GPUI header move or resize that committed after the
workspace revision changed (a focus change mid-drag) used to roll the pane
back. It now rebases the drop with `workspace-core` `layout_ops::rebase` and
rolls back only when another change touched what the drop changes; focus
publication waits for the drop. A drop the owner refuses as stale (its newer
revision had not reached the client) waits for that layout and resends,
rebased, at most twice; an unrelated newer layout no longer clears the pending
drop, and a reply that never comes rolls back after 10 s. On macOS a delivered
mouse-up held past the double-click interval (AppKit `clickCount` 0) now
reports at least one click (`events::delivered_release_clicks`), so only a
release AppKit never delivered cancels a pane or tab drag. Unit tests:
`state::tests::an_off_main_drop_survives_a_focus_change_made_during_the_drag`
(workspace-core, through the owner) and
the four `pane_drag::drop_commit_tests` (GPUI, including refusal, conflict
and the retry bound), both on the reported shape: physics on,
one Main tile, nine shown stashed panes, the stashed anchor dropped off Main.

## Existing Graffitty E2E entry points

Use the existing shared Android-runtime harness, not a second runner in this directory.
The desktop simulated profile still uses the production client, a real server, and
real PTY/Chromium paths; it is **not** evidence from a physical Android keyboard.

With `EVIDENCE_DIR` set locally to a fresh output directory:

```sh
uv run --with websocket-client python tests/android/test_android_runtime.py \
  --simulated android-mouse-reporting --output "$EVIDENCE_DIR/mouse"
uv run --with websocket-client python tests/android/test_android_runtime.py \
  --simulated android-chromium-touch --output "$EVIDENCE_DIR/chromium"
```

Read `tests/android/test_android_runtime.py --help` for device-backed execution rather than
assuming simulated options exercise an APK. Use a fresh output directory for each run.

Test implementation: `frontends/godot/project/tests/client_scenarios/workspace.gd`.
The related shared specifications live in
`tests/llm-e2e/suites/shared/android-runtime/`.

At the time this checklist was consolidated, both above scenarios passed:

- Real PTY: one-shot Ctrl on down/drag/up, locked Alt across repeated clicks, releasing
  the lock, and no leftover pointer contact/button state.
- Chromium: Ctrl/Alt/Shift/Cmd flags on both DOM click edges and one-shot consumption.

This does **not** establish native Cmd+C/Cmd+W routing, every physical modifier
combination, all scroll chords, real Android IME integration, or lag behavior.
An earlier Chromium run timed out; retain failed-run evidence when investigating
flakiness rather than hiding it behind a subsequent passing run.

## Live dictation transport (UI-06)

- `cargo test -p graffitty-dictation-audio --lib`: Opus streaming, exact duration,
  codec delay/tail, compression, malformed batches and capture drain unit tests.
- `cargo test -p graffitty-server dictation:: --lib`: RPC format/order/ownership,
  decoded duration and final-tail checks, plus provider adapter fixtures.
- `python tests/android/dictation_e2e.py`: production Godot/server transport and terminal/
  Chromium insertion with synthetic microphone capture and a local provider.
- `tests/android/test_android_dictation.py`: isolated Android capture/drain and codec test;
  not provider or complete dictation UI E2E coverage.

Local Opus implementation validation: 11 dictation-audio tests, 22 server
dictation tests, and 9 Godot dictation tests passed; the CLI and Godot extension
builds succeeded. The Godot filter command is:
`godot --headless --path frontends/godot/project --script tests/run.gd -- dictation`.
The attempted `tests/android/dictation_e2e.py` run was blocked before microphone testing:
the session server reported `the terminal holder did not start within 5 s`.
This is not an E2E pass. Physical-device acceptance for the live Opus transport
is not yet recorded.

## Live-only dictation (UI-06, UI-06C)

On 2026-12-18, the macOS working tree based on `be852646` passed all 19
headless Godot dictation tests with a locally staged debug extension. The
`tests/android/dictation_e2e.py` replay also passed against a private debug
server. Synthetic microphone audio reached a local Gemini WebSocket fixture.
A device-side OpenAI protocol fixture checked interim text before Stop,
single completion and cancellation. Physical microphones, device key storage
and connections to external providers remain unverified by this run.

## Live transcript scrolling (UI-06S, GE-12)

2026-11-22: the preview follows the actual wrapped-text scroll range after
layout. Wheel, touch, trackpad and scrollbar input pause following when the user
leaves the end; returning to the end resumes after the gesture settles. The
microphone's pointer capture permits a second finger on the preview, and only
the owning finger can stop the microphone. The preview uses the shared Rust
scroller for momentum, both-edge rubber band and the shortened scrollbar thumb.

Passed on macOS: the native dev build, changed-script parser checks, all 16
dictation-filter unit tests, `floating_capture_smoke.gd`, and
`selectable_text_smoke.gd` (wrapped and explicit newlines, final corrections,
resize, scroll/update races, wheel/pan/finger/thumb, elastic release and draft
editing). `uv run --no-project tests/android/dictation_e2e.py --gpu` passed with
Metal, an isolated server, synthetic microphone audio and a local provider. Its
long transcripts traverse the real provider/server/client path while simulated
fingers hold the microphone and review text; release/cancel and terminal/browser
insertion also pass. The rendered preview was inspected.

These are desktop checks, not physical Android/iOS microphone or multitouch
acceptance. Phone/foldable/trackpad feel remains unverified. No production app
installation or user-server restart was performed.

## Shared agent read receipts — Android and desktop

2026-11-24: **29 automated checks passed** on a physical Android device with an
isolated server and independent desktop clients.

- Reading on Android cleared the desktop's completed row and tab dot.
- A later completion became unread again; reading on the desktop cleared Android's
  markers without moving its focus.
- A fresh client retained the server's read state. The fixture PTY survived, with
  no engine or script errors.

<details>
<summary>Run the regression and inspect evidence</summary>

```sh
uv run --with websocket-client python tests/android/test_android_runtime.py \
  --serial "$ANDROID_SERIAL" --no-record android-agent-receipts \
  --output "$EVIDENCE_DIR/agent-receipts"
```

`receipts.json` holds both clients' phase snapshots. Screenshots, Android logcat,
desktop logs, `results.json`, and the PTY survival result accompany it. Device
details, build identifiers, and artifacts remain in private evidence outside the
repo. Earlier fixture failures are not counted as passes.

The disposable package is labelled **Graffitty E2E**. The harness verifies its
built package ID and all launcher-label locales before installation. It removed
the test package afterward; the production app was not replaced or cleared.

Limits: one device/configuration, native ADB input, and headless desktop clients
with explicit viewed-host fixtures. Human touch, other screen configurations,
audio, Android reconnect, and transport loss remain unverified by this case.
Stale and retried receipts have separate desktop integration coverage in
`tests/godot/test_agent_receipts.py`.

</details>

## Agent list and sound — Android device regression

`android-agent-attention` is an automated case in the same runtime harness:

```sh
uv run --with websocket-client python tests/android/test_android_runtime.py \
  --serial "$ANDROID_SERIAL" --no-record android-agent-attention \
  --output "$EVIDENCE_DIR/agent-attention"
```

2026-11-05: passed on a physical Samsung SM-G780F (Galaxy S20 FE), Android 13,
using disposable app/server fixtures. Build: `ac33a73` + working-tree changes;
test APK SHA-256 `42193f3335282fc0848a6a02ddeac57ff5d628fef634584e16c4aca800b48ca4`.
Real CLI registration and server status transitions reached the production list.
An automated touchscreen event selected its row from another tab and returned to
the correct pane. Waiting produced one native AAudio playback; Android logs show
output closing afterward. Duplicate refreshes and client mute produced no extra
playback. An independent Android output capture contains the droplet (peak
−32.6 dBFS at test volume). Media volume was temporarily raised and restored.

A subsequent extended device run also passed the OSC-only path: a shell process
reported `app=pi` working/blocked through OSC 7501 without agent hooks. Its row
appeared and played attention audio, while the graph provider remained `shell`.
Extended test APK SHA-256:
`592d83880ad220b53143ae9271235c116eb97746759045649fe884f5c5ef87af`.
The extended run's recording did not finalize; two attempts to repeat its audio
capture were blocked before the Android scenario by fixture-server topology
subscription timeouts. Those attempts are not passes. The digital-output evidence
above covers the same native playback implementation in the earlier hook-based run.

Limits: fixture agent, automated touch injection, and captured digital output—not
human-confirmed audibility or general physical-touch/IME acceptance. The user's
own server connection was not tested; OSC-only reporting was exercised using a
fixture and is now covered. A separate
attempt to duplicate speaker playback into a recording was rejected by Android's
audio policy; ordinary output capture succeeded. An intermediate build failed on
an unrelated dictation script/native mismatch; rebuilding matching sources passed.
Private device metadata, logs and recordings remain outside the repo. The harness
removed its disposable package; no production app data was cleared.

### UI-07 follow-up: non-modal Agents and bounded command line

The window/layout changes after the APK hashes above passed 17 command-line unit
tests, `command_line_layout_smoke.gd -- --android-controls` at 320×480 with
keyboard insets, and `agents_dialog_smoke.gd`. The latter also passed with
`--touch-chrome` in a real desktop window: injected touch moved/resized the embedded
window; row selection/focus loss left it open; three synthetic keyboard-inset
cycles restored its geometry. This is not physical Android input/IME evidence.
The expanded `android-agent-attention` scenario subsequently passed on a physical
SM-G780F / Android 13 with automated touch injection. It entered through the real
command line, checked embedded title drag and corner resize, selected an agent,
and confirmed that the window stayed open. An initial attempt failed because a
deferred hover callback accessed a detached row after selection; the callback now
checks tree membership before accessing its viewport. That attempt's recording
was silent and is not a sound pass.

The successful test APK SHA-256 is
`95a8f2956e84a77a2950e1a0856d344ebc399965f8f6c46a59445a3330a25c7a`.
A finalized 89.69-second Android internal-output capture contains exactly two
active sound bursts. Matching the energetic part of the bundled droplet against
the capture (mono 16 kHz, normalized waveform cross-correlation, silence excluded)
found alerts at 41.8035 s and 50.5715 s, with correlations 0.75579 and 0.75539.
Peak output was −35.90 dBFS. The two alerts correspond to provider-hook and
OSC-only attention transitions. Duplicate snapshots and the muted transition
produced no additional audio. Logs confirm both native output streams closed.
Recording SHA-256:
`d1d052df5c30a9e240196e3ddd6f82adf5bb7f5b3535fe4ff9d98d371ab681fd`.
Media volume was restored and the disposable package removed. Private recordings,
waveform analysis and device metadata remain outside Git. This confirms digital
output, not microphone-recorded speaker audibility; real IME/rotation acceptance
and the user's production connection remain outside this fixture's coverage.

A further SM-G780F run passed the styled-window/visible-grip version, explicitly
asserting **both** width and height increased during a touch drag, and exercising
the footer's Test sound button. Test APK SHA-256:
`562b7bf3afd70cd9ed9a65fb3aa7bf10a205b86274bfb043fac71f444d6d7047`.
The 89.99-second internal-output recording contains three matching droplets at
40.8222, 49.7395 and 51.5955 seconds (normalized correlations 0.80310, 0.75519,
0.75502; peak −35.04 dBFS): two status alerts plus the explicit sound test.
Mute and duplicate-event assertions passed, and all three native streams closed.
The prior audibility/IME/production-connection limitations still apply.

### S20 speaker-to-microphone confirmation

A subsequent SM-G780F / Android 13 run recorded the phone's own **UNPROCESSED
microphone**, not REMOTE_SUBMIX or playback capture. Android confirmed an active,
unsilenced microphone source with no input effects; media output was routed to
the built-in speaker at 7/15 volume. The scenario passed and all three droplets
were present in the microphone recording at 40.95, 49.93 and 51.79 seconds.
Gain-normalized 500–7500 Hz time-frequency matching against the bundled clip,
with pre-alert background removed, gave similarities 0.8293, 0.8328 and 0.8329.
Direct waveform correlations were lower (0.2747, 0.2667, 0.2685), as expected from
speaker/room/microphone filtering. These events align with the native playback
logs; muted/duplicate transitions produced no additional matching bursts.

This establishes physical speaker playback on this S20 at the tested volume,
not calibrated SPL, subjective loudness, or playback on a different device.
Volume and routing were unchanged; recording ended and the fixture app was
removed. Microphone audio is private and retained outside the repository.
Microphone recording SHA-256:
`1d52b9355d00bda9f336d9f7ba4416a15c68d7eff346904e1a1b58ba2b61273e`.
Test APK SHA-256:
`5c832be5b9220dd0e479e631b7613d6fca566d899a42d9a66068143b2c51f92a`.

A further microphone-recorded S20 run explicitly asserted that Godot's driver
remained Dummy and Graffitty's RECORD_AUDIO permission was **ungranted before and
after** all alerts and the Test sound action. The scenario passed without granting
app microphone permission. The independent shell microphone capture matched all
three droplets at 41.120, 50.124 and 51.944 seconds (spectral similarities 0.8332,
0.8355, 0.8353). The recorder is the ADB shell, not the app. This validates playback
without microphone permission, not the separate first-use dictation permission UI.
Test APK SHA-256:
`de827f9dc797ea289119015045e5c1fe02478144e582352c319208149f579fd4`.

### Android Back / workspace-menu dismissal

The Back-first dismissal regression passed the 14 `remote_manager` unit tests,
including nested popups, expanded floating chrome, subsequent Back navigation,
and direct transitions to the manager. Physical Android Back-button/gesture
verification has not yet been run for this change. See UI-05.

## Three-finger remote switching (GE-07)

The `android-multiserver` scenario now checks injected three-finger switching,
return and short-swipe cancellation. It also supports `--simulated`; unsupported
simulation selections are rejected rather than silently running zero cases.

Current validation: 15 Rust touch tests, 6 Rust agent tests, 2 Godot slide tests,
22 Godot touch tests, 14 remote-manager tests and the Agents dialog smoke passed.
The dialog smoke checks the remote label before elapsed time. Full two-server
simulation is **blocked**: its observer times out waiting for the initial topology,
before the swipe scenario runs. Full script scan also reports an unrelated stale
`_start_tile_resize` override in `workspace_pointer_smoke.gd`. No physical-device
swipe pass or animation smoothness claim is recorded; test on Android before
acceptance.

## Narrow pane header, context commands, and filetree titles

Pane-header mod migration: the seven `pane_header_test` checks, three Rust
`pane_header` rendering/action tests, `pane_header_smoke`, and
`pane_header_mod_smoke` pass on macOS. The latter forwards projected pointer
press/release through the real workspace and confirms that a compact × covered
by the enlarged title dispatches once without beginning a drag. Paint-only mod
views retain their input-ignore setting after entering the tree.
`pane_header_visual_smoke` compares the mod with native reference primitives:
title alpha matches exactly; toolbar alpha differs by 3.56% of reference ink
with the two SVG rasterizers. `scatter_status_quality_smoke` passes at 1×/2× DPI
with 3× enlargement, and `tab_list_touch_smoke` passes simulated touch routing.
These are desktop automated checks, not physical Android E2E evidence.

The close-only narrow/compact action group passes all seven `pane_header_test`
checks. `pane_context_menu_test` checks resolved hints for all ten actions,
filetree's own binding, duplicate-free reopening, and left/up dispatch to the
clicked pane. All ten localization checks pass. The three bundled-Neovim
`tests/server/test_filetree_config.py` checks pass, including `~`, `~/…`, percent escaping,
root navigation, and a sibling home-prefix that must not be abbreviated.
The wider `pane_` unit selection reported 70 passes and 10 failures in unrelated
camera/navigation fixtures (missing `workspace_chrome_bottom`); it is not a
full-suite pass. No physical-device acceptance pass is claimed for this follow-up.
The updated macOS package passed its package check and was installed/reopened;
checkpoint + holder restart retained all nine terminals and the session list.
The Android replacement installed with matching APK SHA-256 and no captured startup
script errors. Windows rebuilt and passed interactive Direct3D 12 startup validation;
installation awaits permission to close live sessions because its server cannot
restart while preserving running processes. Existing filetrees may need reopening
to load the new Neovim title hook.

## Sessions window (UI-08)

`tests/unit/sessions_test.gd` covers local-first grouping, remote deduplication,
retained offline groups without stale session rows, command registration and the
shared floating-window base. `tests/sessions_dialog_smoke.gd` covers keyboard-safe
geometry, injected two-axis resize, selection RPC and non-modal persistence.
These tests and `tests/agents_dialog_smoke.gd` pass. The `android-multiserver`
scenario additionally selects each existing remote through the Sessions dialog;
the attempted simulated run timed out in initial fixture authentication/topology
setup before UI execution. It is not a multi-server or physical-device pass.

### Sessions touch scrolling regression

The shared `TouchScrollGesture` now owns descendant event propagation for both
connection pages and floating lists. Sessions/Agents buttons no longer stop touch
events before the native ScrollContainer, including dynamically rebuilt rows.
The gesture helper stays with the content when docking changes its viewport;
hover capture and scrollbar controls retain their own input ownership.

`tests/list_touch_scroll_smoke.gd` passed headlessly with native GUI-routed touch
and emulated-mouse events: overflowing Sessions rows scroll in full/compact/full
layouts, dragging activates nothing, a fresh tap activates exactly once, and
release clears capture after content reparenting. Sessions, Agents and server
browser smokes also passed headlessly, as did all 14 remote-manager unit tests.
No foreground desktop windows were used. These are desktop headless input checks,
not a physical Android pass, human touch-feel result, or production installation.
Phone/foldable floating/docked scrolling remains device acceptance work.

### Flick momentum in touch menus and panel lists (GE-09)

Touch context menus (`TouchMenu`) and mod panel lists (`ModView`) followed the
finger and stopped dead on release. Both now use the shared scene-core
`ScrollMotion` that terminal scrolling uses.

Passed headlessly (2026-11-12): `tests/touch_menu_smoke.gd -- --touch-controls`
(a rested drag stops, a flick glides past the release point, a touch brakes the
glide without activating a row), `tests/list_touch_scroll_smoke.gd` (a flicked
Agents list glides, a touch brakes it, it rests, a later tap focuses once),
`resource_monitor_touch_smoke.gd` (hold-then-drag still reorders a column right
after a flick), `tab_list_touch_smoke.gd`, `embedded_mods_smoke.gd` and
`list_docking_smoke.gd`. These are desktop headless input checks. The feel on a
phone or foldable, and GE-08 with a gliding sidebar, are not yet device-tested.

On 2026-12-01, the macOS headless `list_touch_scroll_smoke.gd` reproduced a
short flick stopping at lift after a 50 ms pause. With the fix, the same flick
continued through an Agents status refresh (GE-12).

On 2026-12-03, deterministic Rust tests reproduced a 1000 dips/s flick
launching at 1184 dips/s after a short hold and a 4 dip correction gliding
after a 60 ms pause. The corrected tracker passed both cases, a flick sampled
at 50 ms intervals and the 80 ms stop boundary. Physical touch feel remains
unverified.

### Background reconnect and agent elapsed time (UI-08)

Automatic attachment and restoration of another server must not select it or
emit a presentation switch. Explicit session selection still navigates normally.
Agent rows use the server's latest status-history timestamp, including catalog
rows for unshown sessions; initial discovery without a known time stays blank.

Passed on macOS (2026-11-23, working tree): Rust `agents::tests` (8 tests),
Godot `federated_membership_test.gd` (3 tests), `agents_test.gd` (8 tests),
and the real-server
`test_live_session_switch.py::SessionSwitchTests.test_switching_in_desktop_and_android_presentations`.
The latter closes and reconnects a background server's real socket and verifies
the foreground tab, pane focus, pan/zoom, and absence of a presentation switch,
then exercises explicit session changes. Both desktop and simulated Android
presentations passed. `test_live_sessions.py::LiveSessionTests.test_sessions_are_independent_and_commands_share_help_group`
passed with a real OSC agent and server-recorded timestamps in the session catalog.
These are headless transport/UI checks, not a physical-device E2E pass.

Follow-up: Codex without lifecycle hooks could become unknown after a server
restart during a long turn: its start had left the 128 KiB text preview. Discovery
now scans complete lifecycle records backwards with bounded memory and a worker
time limit, carrying the provider timestamp into status history. CLI discovery
regressions (6 tests, including a multi-megabyte record and an incomplete tail)
and workspace graph tests (54) passed; hook status remains authoritative.
A live local Codex process returned unknown with the previous worker and busy
with the corrected worker. After the supported server replacement/restart, the
same agent PID was still busy with its original lifecycle timestamp recovered.

Deployment verification on macOS and an Android foldable: signed packages built,
Android installed with a full non-incremental replacement, installed APK hash
matched, and startup logs had no script/load errors. The macOS server restarted
through the supported update command; both original terminal PIDs survived and
a temporary new session opened successfully. This is install/startup verification,
not a physical multi-touch or reconnect E2E pass.


### Returning to the Android app (reconnect on resume, startup cover)

On 2026-12-01, the tester confirmed on a physical Android device that the
top-center “Serveur” disconnect banner no longer flashed when unlocking into
Graffitty. The installed build included the reconnect fix from `88ddb4897`.

A later Android report showed one disconnect label per server after the grace
period. The headless `notifications_smoke.gd` scenario now drives 15
federated peers through connection loss and failed retries with notification
history open in French. It checks one card with (x15), the affected server
names, zero workspace rows, and zero queued or visible toasts. The remote
authentication suite covers recovery during grace, clear during an outage,
and a subsequent loss. Physical reproduction of the 15-server case is pending.

A dropped connection used to wait the fixed 3 s retry delay even when the loss
was only noticed on returning to the app, and a fresh start showed the server
list until the last server had reconnected. The first reconnect after
`NOTIFICATION_APPLICATION_RESUMED` is now immediate (a second failure backs off
as before), and startup shows a "Connecting…" label over the server list while
it returns to the last workspace; the list stays visible and usable. A password
prompt or an offline or failed server removes the label. Startup also compiles
the workspace scripts on a worker while the server connects.

Passed headlessly (2026-11-13): `remote_connection_status_test.gd`
(`test_first_reconnect_after_resume_is_immediate`) and `remote_manager_test.gd`
(label shown during restore, gone in the workspace, absent when a password is
needed); all 661 unit tests pass. Not device-tested: how long a real resume
takes on a phone or foldable, and a cold start after the system killed the app.

### Sessions Add server visibility regression

The prior Sessions smoke checked button existence and its callback, missing that
`clip_text` removed its text-width minimum and the footer spacer consumed the
available width. The new readable-width assertion fails on that implementation.
The action now expands into the footer, and the shared window footer policy keeps
Sessions' `+` action visible in compact mode while suppressing spacer/grip.
`sessions_dialog_smoke.gd` passed in a real macOS window and headlessly, including
`--android-controls`: readable full-width action, repeated compact transitions,
manager callback, accessible label and visible bounds in a 44-point window at
1×/1.5×. The Agents and list-docking smokes also passed. These are layout and
callback checks, not physical Android touch E2E or an installed-build pass.

Follow-up verification: the Sessions smoke isolates XDG settings so existing saved
docks cannot contaminate geometry assertions. It passes headlessly and in a real
macOS window with actual IDs `0, 2, 3, 4`, opening/error/empty status transitions
that leave the footer rectangle unchanged, and 44-point widths at 1×/1.5×.
`server_browser_smoke.gd` passes for the shared desktop/Android card page at
840/390/320 widths, separate editor navigation, secret clearing on Back, and
preservation of the client connection on close. The startup checkbox wraps at
narrow widths. `list_docking_smoke.gd` verifies shared red close-hover styling;
all 10 localization checks pass. These are smoke checks, not a physical-device
E2E claim for this follow-up. Windows repeats the Sessions/browser smokes against
the prepared staging project (pass, no script errors), and the packaged graphical
startup passes on its interactive Direct3D 12 desktop. A raw-source Windows smoke
attempt lacked imported assets/native registrations; it is not counted as a pass.
The final working-tree builds were installed in place on macOS, Windows, and the
Android foldable. macOS used checkpoint + holder restart (seven terminals retained);
Windows changed only the UI executable (hash verified; original sessions retained).
Android's incremental transfer stalled; the full non-incremental replacement
succeeded and its installed APK SHA-256 matched the build. The device was locked
at launch verification, so this does not establish final interactive device E2E.

## Mobile invisible floating-window resizing (UI-09)

The shared mobile resize gesture replaces stock embedded all-edge resizing: no
painted border/grip, invisible left/right/bottom targets and bottom corners, with
the entire top excluded. `android_list_docking_smoke.gd` passes at 1×/1.5× with
side/corner axis checks, top exclusion, cancellation, docking and manager isolation;
the desktop docking smoke passes unchanged. One earlier injected run lost a title
drag; after explicitly settling reset geometry, both final scale runs passed.
The expanded `android-list-docking` APK scenario passed on the physical Android
foldable: 34 checks, zero failures/errors. It used injected touches in a disposable
app, a real session server, and no foreground macOS test window. This verifies
on-device behavior but not human-confirmed touch feel. The test app was removed;
production application data was untouched.

### Floating mobile window backdrop leak

On the Android foldable, floating panels showed a light wedge outside each rounded
bottom corner and a one-pixel light line down the right edge. Pixel sampling of a
device screenshot showed pure white at the corners and light grey along the edge:
the mobile path forced an opaque embedded window, whose square viewport painted its
clear colour behind the rounded body (white on Android, near-black on macOS).
Mobile embedded windows are transparent again, as desktop embedded ones always
were. Graphical `mobile_floating_chrome_smoke.gd` puts a magenta plane behind the
window and samples corners and edges: it fails against the previous code and passes
now. `android_list_docking_smoke.gd` passes twice at 1×. Installed on the Android
foldable: a screenshot of a floating Resource Monitor sampled at both bottom corners
has a maximum brightness of 34/255 (the workspace behind, under the shadow) where
the previous build had 255, and the right edge column is body colour then shadow
with no light line. Resize behaviour itself was unchanged and already per spec:
left, right and bottom edges plus bottom corners, never the top.

### Floating windows may hang off the screen

Floating embedded windows were clamped whole into the usable area on every
undock, drop and keyboard inset, so a phone could never push a panel aside.
`DockableWindow` now keeps only a 44-logical-pixel piece of the title inside the
usable area horizontally and the title row inside it vertically; the body may
leave the screen. Native desktop windows are unchanged. Evidence:
`android_list_docking_smoke.gd` 52/52 at 1× and 1.5× (the 1.5× run drops a
drag about one time in three, a known flake); `list_docking_smoke.gd`, both
Resource Monitor band smokes, Sessions and Agents smokes pass; the shared
`android-list-docking` scenario passes in `--simulated` mode (38 checks) with new
hang-off, title-strip and near-edge-start checks, after its openings were updated
for default docking and a `[] == []` match in `ListDockSpace.reflow` that applied
band weights to an empty column was fixed. Physical devices: on the SM-T733 tablet a
real title drag left the Agents window 411 px off the right edge with 232 px showing
and it docked back on a return drag; on the Fold the same drag reached the 56 px edge
zone and docked right instead, which is the intended edge gesture (the window was
left docked right there). The SM-G780F phone was not tested: its screen was showing
another app at the time.

## Dock retention on application resize (UI-09)

Removed automatic floating during layout reflow. Existing sidebars and horizontal
bands keep their ownership when the app shrinks; preferred widths and weights
remain unchanged so expanding restores the layout. New placement fit checks remain.
Headless `list_docking_smoke.gd` and `pane_status_band_docking_smoke.gd`
(top) pass, including a 220×180 shrink/expand regression and insufficient-height
band retention. No physical-device or foreground desktop validation was performed;
this follow-up is not installed yet. At sizes below control minimums, clipping
can still occur; this change does not claim arbitrary-size content usability.

## Desktop list docking (UI-09)

The current `tests/list_docking_smoke.gd` passes headlessly and in a real macOS
window. It checks native/resizable floating windows, live-content reparenting,
preview/commit rectangle equality, stack insertion/reordering, horizontal divider
proportions, width resizing, proportion retention, main-content-only insets,
undocking and close cleanup. The real-window run also exercises native maximize/
restore and checks original geometry. It invokes drag/layout handlers; it does
not establish native OS title-drag delivery or physical double-click behavior.
The Agents/Sessions embedded-dialog smokes pass. The localization coverage suite
passes all 10 tests, including app-wide scanned UI-string coverage; four Rust
localization tests also pass, with every affected string present in all 11 locales.

The live-preview follow-up passes headlessly and in a real macOS window. It checks
that preview owns the original controls, the source window/old dock is hidden,
status changes remain live, cancellation restores ownership, workspace navigation
restores a preview-hidden window, and closing during preview cleans up. The
Android touch-injection smoke also passes after this change. These are handler
and injected-input checks: native OS title dragging through hide/re-show and a
new physical-device run remain unverified for this follow-up. The title-anchor
and hairline-divider follow-up also passes the headless, real-window geometry,
and Android touch-injection smokes: detached title coordinates, transparent
resize hitboxes, one-pixel lines, and mobile 16-pixel touch targets. These checks
do not establish physical native-title drag behavior or a new phone-device pass.
The arrow-removal/narrow-strip follow-up passes the same docking/touch smokes and
Agents dialog smoke: 40-pixel minimum, 44-pixel collapsed width, no arrow controls,
and visible status glyphs with a scrolling compact list. The Android device
scenario now expands via edge resize instead of a rail button; that updated
scenario has not yet been rerun on a physical device. The preview-title follow-up
passes desktop docking smokes with the actual header moved into preview and
restored on cancel/drop (20-pixel header, 11-pixel text). The Android injected
smoke passes with 24-pixel embedded title chrome; one initial corner-resize check
missed, followed by two passing reruns. No physical-device pass is claimed.

The extended docking smoke also covers saved layout, folded rails, read-only
control previews with immediate neighbor layout, reopen restoration and the actual
hovered-divider cursor through viewport mouse injection. Tab-menu tests (8) and
localization coverage (10) pass. `android_list_docking_smoke.gd` passes touch
injection in a real macOS window: actual embedded corner resize, title docking,
stack/width dividers, undocking and manager/editor/workspace isolation.

`android-list-docking` in the existing Android runtime harness passed on physical
Samsung SM-G780F / Android 13 with automated touchscreen injection, using a
production manager connected to a real disposable server. It verified real window
corner resize, title docking and stacking, divider resizing, rail expansion,
manager isolation for docked and floating lists, return restoration and survival
of the original PTY. Test APK SHA-256:
`220033333a8c6339d108b0f79dba7ed7cab617efb44bcfa0dc09ed33a90a8aba`.
Both the corrected run and a final rerun passed. The first attempt failed on a
new fixture script's type-inference error; it is not
a pass. The harness removed its disposable package and left production app data
untouched. Evidence remains outside the repository. This is not human touch-feel,
physical keyboard/IME, foldable, rotation or restart-persistence device evidence.

Windows/Linux native dragging, Chromium, HiDPI and multiple main windows still
require acceptance testing. The docking button was removed; global-position
native docking remains unavailable on Wayland.
Native OS-window merging is not used: the same content is reparented. The Android
scenario now finds Agents under its Window owner and invokes the internal sound
diagnostic directly; the removed Test sound button is no longer an entry point.

### Desktop local and remote Sessions

`test_desktop_sessions.py` passes with the native macOS Metal renderer and three
owned disposable servers. It launches the normal desktop scene with two remote
connections, verifies **This Computer** is first, switches repeatedly in one
window, and checks retained connections, local pan/zoom and unchanged shell PIDs.
Explicit disconnect preserves every server process. Retiring the last local
presentation reveals a retained remote; the local group remains first and its
New Session action opens a real local session. The background guard passes.

`desktop_servers_e2e.py --gpu` passes manager and startup scenarios: shared server
editor, independent additional windows, returning locally while keeping the
remote connected, rejected passwords, recovery, forgetting/reconnecting without
resaving, and the former startup preference. The current desktop startup check opens the workspace directly after relaunch. Session-group/unit checks (10),
remote-manager checks (18), authentication checks (8), and the Rust Sessions mod
reorder test pass. Earlier runs exposed a deferred-menu lifetime error and a
copied authentication-settings bug; both were fixed before the passing runs.
This is desktop macOS evidence, not Android/iOS or Windows/Linux E2E evidence.

### Dock coordinates and shared composition follow-up

The raw Window touch stream now converts once to logical viewport coordinates;
embedded-title tracking no longer mixes physical and UI pixels. `WorkspaceLayers`
owns named canvas ordering and shared desktop slide offsets. Sessions groups use
reported/saved OS icons, with a monitor for unknown platforms.

Validation: 3 `remote_swipe`, 14 `remote_manager`, and 8 `sessions`-filtered tests pass;
`list_docking_smoke.gd` and `sessions_dialog_smoke.gd` pass headlessly.
`android_list_docking_smoke.gd` passes in a real macOS window at 1× and with
`-- --scaled` (1.5×), including logical-pointer assertions during embedded chrome
capture. Initial injected runs failed corner/divider/inset or undock checks;
subsequent runs passed. The fixture now uses current viewport bounds for inset
and undock checks instead of assuming the OS preserved the requested window size.
These are desktop-injected checks, not human touch-feel or physical Android passes.
Phone/foldable smoothness, live multi-server sidebar animation and menu occlusion
still require device acceptance; no updated APK was installed for this follow-up.

### Panel touch isolation follow-up (UI-09)

Dock bodies, resize targets and live previews now opt out of workspace gesture
capture. Chrome contacts remain excluded through outside release, including when
a workspace finger is already down; hit testing includes canvas transforms.
Validation: 22 `touch_navigation` unit tests and the headless `list_docking_smoke.gd`
passed, including new dock-body/resize registration and second-contact isolation
checks. `android_list_docking_smoke.gd` also passed with injected touch in a real
macOS window. These are not physical Android or human touch-feel passes; updated
phone/foldable acceptance remains pending.

### Shared dockable Resource Monitor (UI-09)

`DockableWindow` now owns the common lifecycle and platform behavior;
`FloatingListWindow` specializes it for Agents/Sessions and `ResourceMonitorDialog`
provides selectable resource text. The existing `android-list-docking` device
scenario now also opens, touch-docks and selects/copies Resource Monitor and checks
manager isolation; that expanded device scenario has not yet been run.

Passed: 6 resource-monitor unit tests, 10 localization tests, Agents/Sessions
smokes, shared headless docking, and the shared Android touch-injection smoke at
1.5× in a real macOS window. `pane_status_drag_smoke.gd` passes both desktop
and `-- --android` modes headlessly and in real macOS windows; Android-mode title
docking uses the existing touch injector. These cover the same live readout through
reparenting, selection freeze/resume, 40-pixel layout, persistence and reopen.
They do not establish physical Android, Windows/Linux native title dragging or
physical IME behavior. No production installation was replaced.

Full script scan was blocked by the pre-existing `_start_tile_resize` override
signature in `workspace_pointer_smoke.gd`. The pane-header smoke passed its monitor
and world-switch assertions but failed overall on unrelated menu access to missing
`SessionBackend.connection`; it is not recorded as a pass.

### Dock-aware camera regression (UI-09 / GE-04)

`android-dock-camera` uses the existing Android-runtime harness and a disposable
real PTY. It checks left/right/double docks, two dock widths, closing the docks,
1.15×/2× typing zoom, both cursor corners, framebuffer cursor pixels, unchanged
saved navigation, and manual-zoom pinch anchoring. It asserts the requested zoom
and dock reservations are actually active. It calls production docking APIs;
`android-list-docking` remains the touch-drag routing test.

The simulated real-server E2E passes. Temporarily restoring the old full-window
camera bounds makes this same E2E fail cursor containment and framebuffer checks
behind left/right/double docks; restoring the fix passes again. Also passed:
73 scene-core Rust tests (67 unit, 6 integration), 9 Godot camera-follow tests,
and 32 touch-filtered tests. Native desktop and Android builds succeeded.

The first physical foldable run was **blocked by the lock screen**: the runtime
test activity stopped before the scenario started and the harness timed out.
After unlocking, `android-dock-camera` passed on physical Samsung SM-F966N,
Android 17, with 67 checks and no failures. Build: `ac33a73` + working-tree
changes; test APK SHA-256:
`868c69c2772183e664976c0c6e6112bf77b1e37d7c94cdc39107961410995ec8`.
This device-backed run confirmed the requested zoom, real PTY cursor positions,
rendered cursor pixels outside left/right/double docks, changed dock widths,
no-dock restoration, pinch anchors, and survival of the original fixture PTY.
The disposable test package was removed; production app data and live sessions
were untouched. Reproduce with:

```sh
uv run --with websocket-client python tests/android/test_android_runtime.py \
  --serial "$ANDROID_SERIAL" --no-record android-dock-camera \
  --output "$EVIDENCE_DIR/dock-camera"
```

Actual IME/rotation, the second physical geometry, and subjective motion quality
remain acceptance work. Private screenshots, logs and device details stay outside
Git. This follow-up was not installed over the production Android app.

### Workspace-region and transient zoom containment follow-up

`WorkspaceRegion` centralizes unobstructed layout/fit/projection/hit-test geometry;
`CameraViewport` owns camera-region bounds in Rust. Camera containment now applies
to the final rendered pan during easing, not just its destination and decorations.
The terminal's bottom-left IME anchor is converted to a cell center for following.

Passed: 8 Rust typing-camera tests, 2 Godot workspace-region tests (including every
intermediate zoom frame after cursor jumps and dock changes), 9 Godot camera-follow
tests, and the simulated real-server `android-dock-camera` scenario. The extended
scenario also checks both rendered cursor corners during all 30 zoom samples per
configuration, in addition to its existing framebuffer/settled/inverse-projection
checks. This is desktop simulation, not a new physical Android pass. No OS mouse
warping or production installation/session changes were used.

### Live sidebar resize after server restart

2026-12-21 · Android release client 46 on a physical Galaxy S20 FE,
ADB-injected sidebar drags, isolated Mac server. The same zsh process
survived each restart. With Starship and OSC 133, a 16 ms publication
experiment still lost the last prompt in 566 of 889 recorded frames.
After skipping the redundant terminal reset during screen restoration
and removing the experimental delay, it stayed visible in all 896 frames.

Switching back to the unmodified server reproduced the missing prompt
in 165 of 274 frames. Reapplying the restore fix kept it visible in all
275 frames at the same drag coordinates. The pane resized live throughout.
This covers restored shells. It does not guarantee atomic display for
programs that explicitly erase and redraw in separate writes.

### Invisible sidebar resize edge

Removed the vertical resize-edge drawing entirely, preserving its desktop/mobile
hit target and cursor. Horizontal stacked-panel separators are unchanged.
Headless docking smoke passed. Desktop-injected Android docking passed on rerun;
the initial run missed the stack-divider drag and logical-pointer check. This is
not a new physical-device pass.

### Resource Monitor top/bottom docking (UI-09)

`pane_status_band_docking_smoke.gd` covers both edges (default top, `--bottom`),
in desktop and `--android` control modes. It covers monitor-only eligibility, live preview/cancel, placement
between sidebars below the tab bar, sidebar width/removal changes, mouse/touch
bottom-edge resizing, manager isolation, live samples, current-v1 persisted height,
close/reopen, undocking, moving back to a sidebar and insufficient-height fallback.
`workspace_region_test.gd` passes with top/bottom-only and combined side reservations,
including band resizing during camera easing. The extended simulated real-server
`android-dock-camera` scenario passed: every sampled zoom/resize frame keeps the
caret outside docks, framebuffer pixels confirm visibility, fixed-geometry follow
preserves manual navigation, and pinch preserves its inverse-projected anchor.
The first extended run mixed fixed-grid assertions with live PTY resizing; those
are now separate phases so neither check is discarded. These are desktop simulated
and injected-input tests, not physical-device E2E or visual-review evidence.

### Compact Resource Monitor band (UI-09)

Top/bottom bands shrink to 32 logical pixels; below 100 they use a one-row
status-strip layout (pane ID, CPU/RAM icons and values, agent badge) with the
body as drag target. `pane_status_band_docking_smoke.gd` passes for top,
`--bottom`, `--android` and `--android --bottom` headlessly. It checks the minimum height and reservation,
single-row geometry, live values, body drag start (desktop only) and restoration
of the full readout. `list_docking_smoke`, `pane_status_drag_smoke`,
`sessions_dialog_smoke` and `agents_dialog_smoke` pass. `android_list_docking_smoke`
fails two embedded-title touch checks both with and without this change's
side-dock-relevant edits. No visual review or physical-device run was performed.

## Adaptive typing zoom

2026-12-05: macOS Metal passed all 104 adaptive projection fixture checks.
A Godot magnify event sent through the window during adaptive zoom kept a
20-pixel title span at 20 pixels in Flat 2D and Flat 3D. On the previous code
it reached 60 pixels in both. The fitted view reached the requested center
and scale, and idle preserved raster density. This run used injected trackpad
events. The separate raster smoke test reported the same terminal grid and
font-metric failures before and after the change.

2026-11-14: manual pan, wheel zoom and pinch interrupt the Rust adaptive
projection at its displayed correction. Content changes and the idle return
cannot restart it; fresh typing resumes it. Both Flat 2D and Flat 3D use the
same takeover path, including navigation starting from Main and an overview.

Passed on macOS: 3 Rust adaptive-projection tests, 19 adaptive-zoom and 9
camera-follow Godot unit tests, the native extension build, and
`uv run tests/godot/test_session_effects.py --case adaptive --evidence <fresh-directory>`.
The existing adaptive projection fixture now uses the private-server harness;
its former bare-host setup failed on the current session backend. The Metal run
checks displayed pan/zoom, immediate interruption without snapping, continued
manual navigation, stable frames through content/idle changes, and resumption
on fresh typing in both renderers, with no runtime warnings/errors and a clean
native background guard. This is desktop integration evidence, not physical
Android/iOS gesture acceptance. No installed app or user server was restarted.

Combined-projection follow-up: 11 Rust typing-camera tests pass, including 18
pane-scale/tilt/curvature combinations sampled across 289 surface points with
asymmetric viewport insets, idempotent correction, and a Flat 2D no-padding
regression. All 6 headless adaptive tests pass, including the production world's
final camera wrapper and 81 projected content points. Flat 2D script validation
passes. An initial native link failed on incremental-cache symbols; rebuilding
without incremental compilation succeeded (one attempt timed out first).
No foreground windows or device runs were used. Animated visual comfort, shader
pixels and hardware acceptance remain pending; the follow-up is not installed.

Zoom-out regression follow-up: the fit solver previously forced full-grid content
below the resting scale to make room for margins. A new headless regression failed
on that implementation, then passed after flooring the relative typing target at
1×. All 5 adaptive tests and 9 Rust typing-camera tests pass, including every
animation frame for dense content, asymmetric docks, manual magnification above
the automatic cap and zooming in from overview. The native extension builds.
This follow-up is not installed or physically visually verified.

Headless validation passed: 4 `adaptive_zoom` tests (shared world adapter, exclusive
mode selection, asymmetric viewport bounds, manual overview compensation,
animated content retargeting and idle return), 9 existing `camera_follow` tests,
6 `effect_rules` tests, 10 localization tests, and 12 real-libghostty
`visible_area_smoke.gd` checks. All 9 Rust `typing_camera` tests pass, including
the new absolute content-fit case. The native extension builds successfully.
No foreground desktop windows were opened. This is not physical-device E2E,
curved-sheet visual acceptance, or an installation. UI-09 adaptive checks remain
pending on hardware.

## Device validation still required after each relevant change

| Area | Required evidence |
| --- | --- |
| SwiftKey | Toolbar screenshot, unfinished composition/backspace result, normal + Programming Mode |
| Terminal keys | Actual host events/bytes for Enter, arrows, deletion, modifiers; no shortcut letter leak |
| Address-bar history | IN-06: suggestions during composition, tap and arrow selection, keyboard Enter, Back closes the list |
| Floating layout | Ten keyboard cycles on two geometries, coordinates before/after, drag reachability |
| Modifier bar | Real click/drag/scroll chord delivery, one-shot/lock/cancel, native shortcuts |
| Gestures | Scroll and pinch distinction, one-finger pan and rejoin, free navigation around docks |
| Quality | Fixed text fixture, codec/resolution/bitrate/zoom metadata, static-versus-motion comparison |

## Result format

For each scenario record:

- ID; app/host commit and installed build; platform/device class and OS; IME/version.
- Relevant settings and fixture; measured network conditions if applicable.
- Exact steps; expected and observed result; pass/fail/blocked/not-run.
- Evidence references outside the committed tree; redact private information.
- Scope limitations, unresolved regressions, and any state/network changes restored.

Keep unverified behavior marked as pending until a repeatable acceptance run passes.

## Event-driven panel and keyboard updates (UI-04, UI-09)

Dock layout and floating backdrop geometry now follow layout/input notifications.
Mods subscribe to host, transport, resource and saved-connection changes. Android
insets arrive through native layout/inset/animation callbacks; dialogs share that
measurement. Keyboard dismissal uses a bounded one-shot retry timer, and tab/session
hover previews use a deadline and animation instead of reading the mouse each frame.

Passing on macOS: 19 Android-related unit tests; panel folding, list docking, mod
configuration, resource-monitor and Sessions smoke tests (including sample/topology
signals, saved-server edits and idle reflow/publication counts); responsive dialogs
across translations plus inset/rotation notifications. The private native-window
`window` and `merge` scenarios pass with Metal; the window test delivers captured
mouse motion/release events. Simulated `android-list-docking` passes.

Android Java sources and instrumentation fixtures compile. Windows caption C++
cross-compiles, and its Rust callback adapter type-checks for Windows. The native
Windows integration test is skipped on macOS; no physical Android IME or Windows
runtime pass is claimed.

The private native-window `placement` scenario also passes with Metal. Its final
screen-position assertions now wait for the camera animation to finish; effects
remain enabled and the original one-pixel tolerance is unchanged. All five transfer
cases preserve preview geometry, camera state and shell processes.

`android-main-area-keyboard` passes in desktop simulation after fixing its chrome
measurement, enabling portrait/landscape scaling with the correct aspect ratio,
and accepting markers wrapped across terminal rows. It covers competing client
claims, repeated keyboard transitions, terminal reflow and typing, cursor visibility,
saved navigation and a tall landscape keyboard. Measured navigation drift is at
most 0.6 px, and the original shell survives. This is not a physical Android pass.

## Session context menu and destructive pane actions (UI-05)

2026-11-12, working tree based on `addd172`, macOS 26.5.2, Godot 4.7.2 with
Metal: `test_session_context_menu.py` passes against disposable local and
authenticated remote servers. The runtime fixture opens the Sessions menu,
renames an inactive session, cancels kill, then confirms kill. The original
session's shell PID survives, the server remains usable, and a stale session ID
is rejected. Docked and narrow native-window menu bounds pass; a French render
was inspected for complete labels and red trash/text. Tests use Flat 2D with
effects off and the background-window guard; artifacts remain outside the repo.

Two Rust Sessions tests pass, including full/compact right-click routing when
local and remote groups share a session ID. Session/pane menu and localization
unit tests pass (12 total). `touch_menu_smoke.gd -- --touch-controls` passes with
Metal and injected touch events, covering scrolling, cancellation, keyboard-safe
bounds, nested menus, shortcuts and checkbox indicators after the shared popup
sizing change. This is desktop runtime and simulated-touch evidence, not a
physical Android/iOS or Windows/Linux pass. This task did not reinstall or
restart the production app.

## Captured pane input through the projected canvas (UI-05)

2026-11-12: the native-window `tab_window_e2e.py --scenario placement --gpu`
fixture now sends captured motion and release through the source window for
pane transfers as well as tabs. It passes on macOS with Metal across tab, pane,
collision and tiled-stash transfers (five cases), including a panned/zoomed
destination, preview/drop geometry, camera preservation and surviving shell PIDs.
The error/warning logger is empty: pane forwarding uses the world's projection
instead of asking a standalone SubViewport for a screen transform. This is
injected desktop input, not physical Android touch evidence. The installed app
and live server were not restarted.

## Pinch across a docked sidebar (GE-08)

2026-11-12, working tree based on `addd172`, macOS, Godot 4.7.2: every touch
contact now has one owner, decided in `scene-core` (`TouchArena`). A resting
finger on docked panel content joins a main-area finger as a workspace pinch, in
either order; the panel sees that contact canceled. `MobilePointer` only hit-tests
(`touch_yield` beside the existing `touch_chrome`) and delivers.

Passed: 20 `scene-core` touch tests (5 new arena tests), 22 Godot
`touch_navigation` unit tests, headless `list_docking_smoke.gd` (151, with the
join rule replacing "dock touch cannot join"), and the new simulated real-server
`android-sidebar-pinch` scenario (29 checks: both finger orders, anchoring, an
uninterrupted pane title drag, sidebar scroll and long rest kept by the sidebar,
exclusive resize edge and title). Simulated `android-list-docking`,
`android-pane-controls`, `android-tab-reorder` and `android-touch-menus` still
pass.

Failing before and after this change, verified by rebuilding without it:
`android-dock-camera` (dock reservation and typing-zoom checks),
`android-pane-resize` (left-edge resize at 1.1x), `floating_buttons_smoke.gd`
(floating title), `pane_status_band_docking_smoke.gd` (undock reservation), and
`android-direct-touch`, `android-gestures` and `touch_scroll_smoke.gd`, which
stop on a missing `Terminal.perform_action`.

This is desktop simulation with injected touch, not a physical Android pass.
GE-08 remains open on a phone and a foldable: right sidebar, bands, two-hand
landing delay and feel. No app was installed and no server restarted.


## Workspace manager start controls (UI-09)

2026-12-19, iPad Pro 11-inch simulator, iOS 26.3.1, portrait, release build.
The original five round trips had 13 black frames in 778. Waiting one display
tick left two in 793. Keeping the cover through a full refresh left zero in
783 frames, then zero in 2,488 more frames (20 round trips total).
Six swap tests and three probe tests passed. Split View and physical iPad
acceptance remain open.

For the default dark server list and a brighter workspace, record five
round trips starting in the workspace. Hold each page for one second.
Run `python3 tests/gpui/ios_swap_probe.py recording.mp4 --trips 5` with
FFmpeg and ffprobe installed. The probe checks every encoded frame for black
and requires both pages in sequence. It flags one or two frames at least
12 luma units brighter or darker than both neighbors, including mid-slide.
Inspect the video separately for stale content at similar brightness,
clipping and layout jumps.

On 2026-12-20 the updated probe accepted both saved simulator videos
(3,271 frames) and rejected both older videos containing black frames.
Inserting bright and dark bursts into the luma samples at 252 intermediate
positions detected all 1,008 synthetic cases. No device run was involved.

2026-11-25: iOS and Android share the Rust server-list/workspace push/pop
motion fitted to a stock UIKit probe on an iOS 26.3 simulator. Rust tests passed
for native presentation samples, both directions and frame-rate independence.
All 25 remote-manager unit tests passed. `remote_page_transition_smoke.gd`
passed its 20 checks both headlessly and with the existing macOS background
Metal harness, including repeated state delivery, resize/editor interruption,
and retained-view cleanup. Rendered push/pop frames were inspected; the native
background guard passed. These are simulated UI checks, not physical iOS or
Android acceptance. No mobile package was installed.


2026-11-13: headless server-home layout/navigation smoke passed across its
French, German and English viewport cases; all 20 remote-manager unit tests
passed, including connect-only card activation and Connect all navigation intent.
The changed connection UI scripts passed Godot parser checks. Physical mobile
right-thumb hit targets and live multi-server desktop/mobile acceptance are pending.

Centered-logo follow-up: `server_home_smoke.gd` passes headlessly in desktop and
touch-control profiles across French, German and English at 820×910, 360×780,
780×360 and 360×280. It checks a centered logo, compact translated speech bubble,
the shared start action from either hit target, and disabling that action when
no server is connected. The same fixture passes with native Metal rendering in
a background macOS window; tablet and phone screenshots were visually reviewed.
These are layout and injected-input checks, not physical-device touch acceptance.

Larger-bubble follow-up: the bubble starts 24 logical pixels right of center,
uses 14-pixel text and a 48-pixel height, and expands its hit bounds by 8 pixels.
A signed UI-only replacement was installed with `--no-incremental -r` on an
Android 17 foldable; the installed APK hash matches the verified artifact.
The centered logo, larger translated bubble and eight saved servers were
visually checked. ADB-injected taps on both the bubble and logo opened the
workspace. Startup logs have no script-loading errors. This is installation,
visual and injected-input evidence, not human touch-feel acceptance. The new
server/session protocol is staged separately and was not part of this install.

## Shared SwiftKey terminal modifiers (IN-08)

2026-11-13: the disposable Android IME instrumentation fixture passes on an
Android tablet with the actual SwiftKey Polyglot debug connector bundled into
the fixture. It covers negotiation, modifier changes in both directions,
one-shot/locked replies, duplicate commands, 50 repeats, replacement-connection
release, late closure of an obsolete connection, and stale reply rejection.
Composition finishes before the shared chord without spending its modifier.
Existing native Shift navigation, Hangul composition and Ctrl+Enter checks pass.
The fixture is removed afterward; installed keyboard and Graffitty apps are not
replaced.

On macOS with Godot 4.7.2, four shared-modifier tests, four native-IME adapter
tests, six touch-configuration tests, script parser checks and the 51-assertion
arrow/scroll-strip smoke test pass. These cover complete modified gestures,
shifted punctuation, hidden accessory bars, preserved toolbar state across
reconnection, and stale peer/generation rejection. SwiftKey's 25 focused Kotlin
tests and lint pass; its rebuilt 22-APK set passes signing and privacy checks.

This is Android adapter instrumentation and desktop state/runtime evidence.
IN-08 remains open for physical SwiftKey touch/rendering, terminal-byte E2E,
phone/foldable geometry and real app transitions. No production server restarted.

A subsequent signed Android release build and installation on a foldable passed;
the installed APK hashes match the builds and the client launches without logged
startup errors. This remains installation evidence, not IN-08 touch/terminal E2E.
The first incremental install reported success, then the Android loader reported
status 9 and PackageManager removed Graffitty, losing its local data in both
profiles. A full `--no-incremental` install succeeded and work-profile availability
was restored; previous local settings could not be recovered. Use the full
transfer for future installations.

## First focus and input method geometry (UI-09 / IN-06)

Run the macOS release build with the `terminal-bench` feature and
`--bench-terminal --verify-fields`. The hidden window draws a prefilled
login field before any width is known, checks the baseline after focus leaves,
masks the value, and resizes a long value twice. It uses dummy text and
opens no server connection. The six draws passed on macOS wgpu in release
mode on 2026-12-20. The check records glyph positions before compositing.
The same run checked 15 caret locations in single-direction Hebrew and
Arabic lines, including click lookup at each location. Mixed text still
uses the existing layout engine's lookup.

`a_prefilled_field_uses_the_current_width_on_focus_and_resize` covers
scrolling and RTL alignment. The browser test
`the_ime_anchor_preserves_fractional_advances_across_rounded_line_heights`
checks the caret rectangle used for candidate placement. Both passed on Mac
with wgpu and Metal. OS candidate placement and device input remain manual.

## Server connection and client view separation (UI-09)

2026-11-13: `tests/godot/test_remote_resume.py` passes with two real encrypted
WebSocket clients and a server-owned PTY. Authentication on an empty server
creates no session; explicit creation, loss/reconnect, preserved shell PID,
client tab/pane/pan/zoom restoration from disk, last-session closure with both
authenticated channels retained, and creation on the still-connected empty
server all pass. The permanent-password process fixture also passes across two
server launches and rejects an incorrect password. All 86 focused Godot remote
unit checks and 14 session-related unit checks pass. Rust authentication,
saved-server validation and client session-selection tests pass.

These are native headless and injected-input checks. The revised connection
lifecycle has not yet passed physical-device acceptance or deployment to the
remote Windows servers.

The same lifecycle fixture also verifies switching between two authenticated
empty desktop presentations without disconnecting either. Desktop and touch
live-session switching tests pass. The enlarged start bubble passes native
Metal rendering and injected logo/bubble clicks, with a 48-pixel bubble height
and larger type, across the documented translated phone/tablet viewports.

All six session-transfer cases pass with retained fixture evidence, including
remote transfers through an authenticated connection whose destination session
selection is still pending. No physical drag gesture is claimed by those tests.

The release Windows CLI/server also builds and passes an isolated encrypted
connection check using the native Godot client: server-only authentication,
missing remembered session without implicit PTY creation, explicit session
creation and catalog selection, closure acknowledgment, catalog removal, and
the same authenticated channel surviving last-session closure. The disposable
server was removed afterward. The existing Windows server checkpoint succeeded;
its session-preserving restart reports unsupported, so production replacement
remains pending authorization to end its live terminals.

## Keyboard callback boundary, side-by-side start bubble and scrollbar fades

2026-11-13: the foldable crash trace identified `BadParcelableException` while
reading SwiftKey Polyglot's private `ResultReceiver` subclass. The keyboard now
sends a framework receiver, and Graffitty rejects malformed callback parcels.
The existing native IME instrumentation passes on an Android 17 foldable with
the actual rebuilt keyboard connector. Its messages are parcelled with only the
framework class loader available, and an unavailable callback class is rejected
without changing modifier state. Five focused SwiftKey modifier unit tests pass.

`server_home_smoke.gd` passes headlessly and with background native Metal rendering
across its French/German/English phone/tablet viewports. The bubble is vertically
centered beside the centered logo, with a left-pointing tail; narrow screens use
a smaller logo and up to three prompt lines. Both hit targets remain active.

The Rust mod checks pass: 11 library, 11 renderer and 14 Resource Monitor tests.
They verify intermediate fade opacities, idle timing, interruption without an
opacity jump, stable list dimensions, thumb dragging through idle, and no further
redraw requests after settling. Fade timing is 120 ms in, 1.2 s idle, 280 ms out.
These automated layout/input checks do not establish human touch-feel acceptance.

The signed maintenance APK (SHA-256
`e6e11a8e7e7d1d864353aa7bbb5ec303e558c8b3cf306bc944ff79ec10b771a7`)
and rebuilt SwiftKey Polyglot were replaced in place on the Android 17 foldable.
All eight saved server records compare exactly with their pre-install values;
the application identity and original install time are unchanged. This APK
contains the keyboard, start-bubble and scrollbar fixes, while the separate
server-connection redesign remains undeployed.

ADB-driven checks on that installed build completed ten keyboard open/close
cycles with the same Graffitty process and no new crash or script errors. For
the mobile-start portion of UI-09, a French unfolded-screen capture shows the
bubble entirely to the right of the centered logo, and taps on each target
separately return to the connected workspace. For UI-09S, an on-device recording
of the overflowing Sessions panel shows intermediate opacity during appearance
and disappearance, the idle hold, and a fully hidden settled thumb. The first
recording at the list boundary was inconclusive; scrolling back through the
list supplied the fade evidence. These are injected-input device checks, not a
physical-touch E2E pass; human touch feel, other devices and the complete
wheel/trackpad/drag acceptance matrix remain unverified.


## Terminal image paste and `gft terminal put` (IN-09)

2026-11-24, macOS ARM64, adaptive remote upload sizing:

- Five Rust tests passed for sizing, receipts, command bounds and file staging.
- The encrypted headless controller transferred a 3 MiB fixture byte-for-byte
  over the SSH loopback test forwarder and pasted its quoted remote path.
- The simulated Godot bracketed-paste scenario passed with a 1024 × 768 PNG,
  verifying its SHA-256 in the receiving terminal and typing order after paste.

2026-11-14, working tree based on `70912e8`, macOS ARM64 host:

- Rust upload/transport tests: 20 passed, including fragmented local-socket
  requests, bounded chunks and stable destination receipts. Two server staging
  tests passed (exact bytes, publication once, scope/metadata validation,
  oversize/path rejection and partial expiry). Shared image decoding test
  passed for PNG, TIFF/BMP conversion and invalid input.
- `test_remote_controller.RemoteControllerTests.test_headless_ssh_attachment_publishes_and_revokes_alias`
  passed with real local CLI and authenticated encrypted remote transport. Its
  SSH process is a loopback forwarder. A file larger than one command packet
  reaches the owner byte-for-byte; `--paste` delivers exactly one quoted path
  inside bracketed-paste markers with no Enter. No production server is used.
- `android-bracketed-paste --simulated` passed all 11 scenario assertions:
  production manager connection, Unicode paste, large PNG SHA-256 at the owner,
  exact path paste, typing ordered after upload and original terminal survival.
  The overall harness is **not a pass**: Godot reports 11 leaked RefCounted
  objects at shutdown. `android-working-directory --simulated`, which never
  uses image upload, reports the same warning; a standalone 20-upload-object
  lifetime check exits without a leak warning. Retain the failing runner result.
- `tests/android/test_android_ime.py` passed on Samsung SM-G780F, Android 13, using its
  disposable instrumentation APK. Image content MIME advertisement, provider
  URI bytes, exactly one callback with the current generation, and rejection
  after closing the editor connection were asserted. This is adapter evidence,
  not keyboard touch or clipboard-to-agent E2E. The test APK was removed.
- macOS Godot development build, Android ARM64 extension check,
  iOS ARM64 extension check and Android Java compilation passed. The localized
  paste failure has all 11 language entries.

Physical desktop/mobile clipboard selection, external IME permission grants,
physical iOS paste consent and actual Codex/other-agent image recognition remain
unverified. No production app installation or server restart was performed.
Reuse the IN-09 entry points; do not convert the simulated assertions, native
adapter check or cross-compiles into a physical-device E2E claim.


## Status Line stays in a top/bottom dock (UI-09)

2026-11-14, working tree based on `70912e8`, macOS ARM64:
`status_line_smoke.gd` passed its assertions with desktop mouse injection and
with `--android` touch injection in a rendered 390-pixel-wide fixture. The
background-window guard passed for both runs. Both screenshots were inspected:
status content and feature buttons are visible in the resized strip, with no
title row or close button. Checks include actual inner-edge resizing beyond
100 pixels, double-click/invalid-drop retention, top/bottom movement with
height preserved, menu toggle persistence, showing content from a saved folded
placement and refusing a saved floating placement. The default remains 32 pixels.

Four Rust mod-configuration tests passed, including bar host/placement
validation. Godot parser checks, the shared list-docking smoke, the ordinary
panel-band docking smoke, and mod-configuration smoke also passed their
assertions. Mod fixture processes still report three RefCounted objects at
shutdown; this is recorded rather than treating the logs as warning-free.
No physical Android/iOS or installed-application run was performed. These are
source/build, rendered fixture and injected-input checks, not device E2E.

## E2E recovery and device regression checks (2026-11-17)

Working tree based on `70912e8`, macOS ARM64 host, release session owner;
Samsung SM-T733 / Android 14 with Gboard and Samsung SM-G780F / Android 13
with SwiftKey Polyglot. Tests use disposable servers and a separate test APK.
Device connections and private artifacts remain outside the repository. The
production desktop application and its session server were not restarted.

The 219-entry Godot catalog was exercised. Its first complete sweep recorded
101 PASS, 105 BLOCKED, 7 NOT_APPLICABLE and 6 FAIL. Separate reruns passed all
six failures: Codex daemon interaction, connected graph surfaces, graph
rerouting after disconnect, graph smoke, native Chromium input/menu handling,
and the single-tab window drag fixture. This does not turn missing manual,
provider or platform evidence into passes. Android entries blocked by the
catalog's desktop adapter are evaluated separately in the APK harness.

Additional passing rendered fixtures cover session-based world destinations,
interrupted world transitions, camera continuity, terminal render-target
reuse and rendering on demand. The isolated foreground idle-rendering run
recorded zero redraws in each sampled idle interval, including after navigation,
typing effects and closing animated Chromium. Tabs remain at their session's
world location. A three-server simulated run passed reconnect, restored images,
Unicode history, later grid updates, graph authority and Chromium continuity.

On the tablet, automated native checks passed Gboard settings/resume, message
selection/copy and the production entry flow. A subsequent lifecycle run passed
background output, held-input release, force-stop/relaunch and replacement APK
installation without clearing data. Chromium host restart, renderer reload and
stuck-page recovery also passed in the exported APK. On the phone, native
message selection/copy passed. These are ADB/UI Automator and injected-touch
checks on physical hardware, not human physical-touch or audio acceptance.

Six-pane title-stream tests passed with release owners and direct authenticated
network routes: tablet P95 48.117 ms and phone P95 44.237 ms. Steady hardware
browser video remained below its 30-presented-FPS acceptance gate on both
devices; the phone's later six-pane terminal-throughput run also exceeded its
50 ms P95 gate. Retain these failures. Recording was disabled for performance
runs, with screenshots, device logs and counters retained instead.

The phone's configured Korean SwiftKey layout cannot establish Gboard-only
entry/shortcut/settings procedures or the English-key-grid native-input
precondition. Retain those as blocked instead of changing the user's keyboard
or reporting a pass. Windows-only paths, quota-blocked provider interactions
and procedures without an automated adapter still require their own evidence.

The shared desktop touch harness also accepts `GRAFFITTY_E2E_VIEWPORT=360x723`
for narrow-layout diagnosis. This remains simulated evidence; an Android APK
run on the target device is required for device acceptance.

The recovery reruns passed 702 Godot unit tests and seven Android-runner Python
tests. Native tablet keyboard tests also verified exact PTY bytes for one-shot
and locked Ctrl/Alt/Shift, Escape and Tab. Tablet dock-camera checks wait for
the owner cursor update before measuring, and pass all dock configurations.
A phone-width desktop run passed dock-camera and pane-resize scenarios.
The camera appearance replay had an intermittent 0.0209 RGB-difference failure
against its 0.02 limit; a repeat passed without loosening the limit. Retain both
results when assessing stability.

A follow-up device pass on 2026-11-17 fixed the remaining functional Android
failures. Multi-server detach no longer raises "Viewport Texture must be set":
transition copies of a Chromium pane now snapshot the Android NV12 page view,
which detach frees (unit regression included). The server column floor is now
two, so a phone pane between two docks gets a fitting grid (8 columns in the
multi-server run) instead of a clipped 20-column one. A tiled divider in a
cramped phone area now moves, keeping each side at least a quarter of the span.
Pane-resize fixtures place the neighbor below the pane and navigate to the
grabbed edge, because floating panes keep their header reachable and a phone
cannot show the whole pane. Multi-server text checks ignore soft wraps.

With the rebuilt APK and release server, the phone passed dock-camera,
pane-resize, touch UI, usability (reconnect keeps the shell PID and its
variable) and multi-server; the tablet passed dock-camera, pane-resize and
multi-server. 705 Godot unit tests, 186 server tests and 128 workspace-core
tests pass. The pinch-cancellation step in pane-resize failed once on each
device: an incidental layout commit published the resize preview mid-drag, and
cancellation restored it only locally. Edge-resize previews are no longer
published and cancellation republishes the restored rectangle; afterwards
pane-resize passed three consecutive runs on each device.

Performance gates still fail. Hardware browser video: the phone presented
21.2 fps with its main loop at 22.9 fps (about 40 ms GPU per frame across
root composite, HDR world view and HDR workspace canvas); the tablet's main
loop ran at 41 fps but its route crossed the internet that day (ICMP RTT
110-190 ms, standing acknowledgement delay up to 1.4 s), so it received only
193 of 600 source frames. Phone six-pane terminal throughput measured P95
53.5 ms against the 50 ms gate; the frame profile accounts for 8.1 ms of a
56.7 ms average process time. The edited Windows font-metrics replay needs a
Windows server build and was not run.

`android-chromium-multi-stream` (new, 2026-11-17) opens three browsers drawing
full-frame noise on one connection; `tests/chromium/chromium_video_datagram_e2e.py` now
runs the same load through an emulated 10 Mbps and 4 Mbps tunnel. Fixed: a
frame lost beyond datagram repair froze its stream for good (the client now
acknowledges abandoned frames; the owner restarts a stream with no progress for
5 s); VideoToolbox frames dropped by rate control blocked low-delay encoding
forever, freezing every stream of that browser and the owner's shutdown
(`videotoolbox-dropped-frames.patch`); each viewer's bitrate tier now follows
loss and queueing, applied to the live encoder without a keyframe
(`videotoolbox-live-bitrate.patch`; NVENC natively; AMF/QSV/VA-API keep their
opening rate); any authenticated datagram feedback keeps the path alive. A
first attempt that reopened encoders per bitrate change and paced by a
loss-driven rate made the emulated tunnels collapse to 0 fps and was removed.

Passed: the emulated tunnels, three streams at 36-45 fps (10 Mbps) and about
23 fps (4 Mbps) with no keyframes, no frame lost beyond repair and no gap over
201 ms; unit tests for each fix. On devices over the day's Tailscale route the
case still fails its 20 fps floor: phone 13 fps per stream at about 270 kbps,
longest main-loop interval 75 ms, no fallback or restart; tablet runs varied
from 2 to 11 fps and its route blacked out for over 3 s three times. Per-stream
rate there is bounded by the four-frame window over 100-500 ms acknowledgement
delays. The 4 Mbps tunnel also showed uneven shares (one stream about 116 kbps,
the others about 430).

Later on 2026-11-17, pausing unreadable browser panes was reviewed. The owner
side was sound (no frames, no bitrate share, capture stops, keyframe on
resume). The client judged only projected height in physical pixels, so a
186-pixel-wide tiled sliver on a 3x phone streamed at the 1440 tier, and it
measured panes hidden within the active tab. It now pauses on the page's
smaller side in density-independent pixels and treats hidden panes as
off-screen (unit tests). A pane fully covered by another still streams.

Acknowledgements now carry how long the client held each frame
(`chromium_ack.held_ms`, optional, zero for clients that acknowledge on
receipt); the owner subtracts it, so a render loop's wait no longer reads as a
filling link (unit test). Rejected after measurement and removed: tolerating
delay up to the client's acknowledgement interval (overfilled the emulated
tunnel), acknowledging at decoder hand-off (broke the slow-decoder throttle),
a VideoToolbox data-rate cap (ignored: 234 KB delta frames under a 75 KB cap),
pacing by stream bitrate (keyframes outlived the receiver's 600 ms limit), and
progress-based frame abandonment (head-of-line stalls of 5-9 s).

Open: one frame larger than a link can carry within 600 ms. Full-page noise
at about 960x530 makes every frame 200-360 KB; with readable stacked panes
both devices fell to about 0.1 fps per stream over the day's Tailscale route
(abandon, keyframe request, abandon). The emulated tunnel reproduces it with a
25 fps client behind 50 ms of latency (`GRAFFITTY_E2E_PACED_TUNNEL=1`, opt-in,
failing). The default tunnel modes still pass (34 fps at 10 Mbps, 22 fps at
4 Mbps, measured on a heavily loaded host). The likely remedy is smaller
frames at the source: a lower resolution tier when the bitrate tier is low.

Final device pass that evening (rebuilt APK): phone pane-resize and
dock-camera passed; multi-server passed on the tablet and, after a visible
pane was allowed its first frame before size-pausing (the new rule had left a
small new browser blank), on the phone. Multi-stream still failed its 20 fps
floor without freezing: phone 12 fps and tablet 16 fps per stream, longest
main-loop interval 78 ms. The phone's single-stream case was not measured in
that pass: its APK export timed out on the loaded host.

Keyframe flush (2026-11-17, after Jump Desktop's documented behaviour): a
keyframe drops its pane's older queued and resend datagrams and starts a new
chain, the receiver gives up older incomplete frames when a chain starts, and
a client's keyframe request clears that stream's window. The phone-paced
tunnel mode, which froze streams for 2.5-9 s before, then passed twice (every
stream 20-30 fps, longest gap 320 ms) and is now part of the default
`tests/chromium/chromium_video_datagram_e2e.py`. `android-chromium-multi-stream` passed
for the first time on each device, once out of two runs: phone 17-18 presented
fps per stream (its floor follows the 26 fps main loop), tablet 22-23 fps. The
other tablet run reached 12-16 fps; the other phone run stayed near 0 fps with
megabit-sized frames and no fallback or stuck restart, cause not yet traced.

## Terminal rubber band (GE-10)

Not run on a device (2026-11-18): GE-10 has no physical-phone, tablet or
emulator pass yet. Supporting checks that passed on a Mac build only:
`cargo test -p graffitty-scene-core scroll::` (Chromium's pull, release and
bounce curves; terminals use the Apple curve on every platform), `cargo test -p graffitty-scene-core touch` (a drag
reports began, changed, momentum and one end, including when a brake, second
finger or cancel stops it), `tests/run.gd` (711), `touch_scroll_smoke.gd`,
`workspace_pointer_smoke.gd`, and the desktop replay
`mac-trackpad/rubber-band`, which also pulls a screen with no scrollback both
ways.

## Fling model and finger-exact terminal drags (GE-09, GE-10)

Not run on a device (2026-11-19). The shared fling (`scene-core::fling`) uses
Chromium's touch handling (LSQ2 release velocity, 50–8000 dips/s, 40/80 ms
stop rules, fling booster) and UIScrollView's deceleration. Supporting checks
that passed on a Mac build only: `cargo test -p graffitty-scene-core` (87:
glide distance about half a second of release speed, frame-rate independence,
LSQ2 catches an accelerating release, limits and pauses, boosting and its
resets, recognizer flicks), `tests/run.gd` touch filters (40),
`touch_scroll_smoke.gd` (80 px of finger travel scrolls 4 rows of 20 px; repeated
flicks build momentum), `touch_menu_smoke.gd -- --touch-controls` (39) and
`selectable_text_smoke.gd`.

## Lists, menus, panels and dialog text rubber band (GE-12)

Not run on a device (2026-11-19): GE-12 has no physical-phone, tablet, foldable
or Mac-trackpad pass yet. Supporting checks that passed on a Mac build only:
`cargo test -p graffitty-scene-core scroll::` (the shared pixel scroller pulls
past an edge, lets go when scrolled back, springs back, and a wheel never
stretches), `cargo test -p graffitty-mods` (mod lists pull and release, keep
requesting frames until rest, a wheel never stretches, a fitting list pulls
only under a gesture, momentum bounces; `pane_header` fails identically at the
prior HEAD), `tests/selectable_text_smoke.gd` (a 120 px finger drag scrolls
108 px past the 12 px slop, flicks glide and rest, rows are never pressed, a
pull at the top displaces the rows and springs back; trackpad pans move dialog
text by their travel and stretch it at the top), `tests/touch_menu_smoke.gd --
--touch-controls` (39), `touch_scroll_smoke.gd`, `connection_page_smoke.gd`,
`notifications_smoke.gd` and `tests/run.gd` (727).

On 2026-11-21, `cargo test -p graffitty-mods` passed the sideways wheel,
both-edge pull and release, pinned fling, nested axis ownership, scrollbar
and JavaScript offset tests. Headless Godot passed `tab_overflow_smoke.gd`
(phased pan on a tab close button), `chromium_tab_overflow_smoke.gd`,
`selectable_text_smoke.gd`, and `touch_keybar_repeat_smoke.gd -- --touch-controls`
(phased pan over a key plus finger drag and flick). In `mobile_menu_smoke.gd`,
all four sideways pan, drag and release checks passed. Its three existing
menu-open checks still failed. Physical trackpad and mobile gesture feel
still need device checks.

## Dialog text selection and copy (GE-13)

Not run on a device (2026-11-19). Supporting checks that passed:
`cargo test -p graffitty-terminal-core text_words` (Ghostty word runs,
configured boundaries, Unicode columns, trimmed lines, word-wise extension) and
`tests/selectable_text_smoke.gd` (double click takes `~/project/graffitty-dev`,
dragging extends and shrinks a word at a time, a triple click takes a trimmed
line and extends by lines). Clipboard copy and the Android native toolbar are
unverified.

## Slow tap on a terminal (GE-11)

Not run on a device (2026-11-18). Supporting check that passed:
`cargo test -p graffitty-scene-core touch` (a still contact lifted just before
the long press clicks once; one held into the long press does not).


## Upload progress notifications

2026-11-25, macOS ARM64, development build:

- `uv run tests/server/upload_notification_e2e.py` passed: a real CLI uploads
  512 KiB + 7 bytes and an empty file to a disposable server; an attached
  frontend observer receives stable transfer IDs, acknowledged byte counts,
  completion and an interrupted-transfer error. Destination bytes match.
- `cargo test -p graffitty-server file_transfer --lib`: two tests passed,
  including expiry with one failure event and confirmed received bytes.
- `tests/upload_notification_smoke.gd`: nine headless assertions passed for
  progress, retained active cards, one history entry, full completion timeout,
  dismissal, pane-scoped disconnection failure and empty-file completion.
- Existing `tests/notifications_smoke.gd` passed; Godot editor import passed.

These are private-server and headless UI checks. Physical mobile testing and
installation of the upload-notification change remain outstanding.

## Herdr-style file routing and agent selection framing

2026-11-25, macOS ARM64 development build:

- `android-bracketed-paste --simulated` passed all 14 assertions with a real
  isolated server and PTY. A large PNG and two files arrive intact; the two
  paths are delivered in one bracketed paste with a trailing space, followed
  by queued typing. This run completed without the older shutdown leak error.
- `tests/file_paste_smoke.gd` passed ten assertions: local paths avoid reads,
  one unpaced input batch, POSIX/PowerShell quoting, remote path deferral,
  multiple files, input ordering, failure discard and control rejection.
  Local path encoding/queue draining measured 121 microseconds in this run;
  this is not end-to-end display latency.
- Two shared Rust clipboard/path tests passed. Native extension build and
  Godot import passed.
- Agents-filtered unit tests: 22 passed. Pane inspection: 12 passed. Navigator:
  ten passed, covering Main framing, partially hidden panes and zoom retention.
  Agent row selection calls the same camera reveal as prefix navigation.

The shared scenario had a stale call to removed `ClientAuthentication._save`;
it now uses the current per-connection save API. Physical desktop clipboard
formats, macOS temporary screenshot grants and physical mobile input remain
unverified. These changes have not been installed into the production app.

### Graffitty shared terminal sizing

A two-client replay on macOS kept the desktop pane and terminal grid at the
phone’s dimensions through three declined size requests. After the desktop took
ownership, the pane and grid widened together. A separate server replay verified
that late area and pixel updates from the hidden client could no longer shrink
the desktop area from 1440 to 412 or the PTY from 140 to 20 columns. Both
clients were simulated; this replay did not require a physical phone.

### Graffitty monitor subtabs (DI-06)

The macOS `monitor-session-switch` replay switched two native windows with
swapped slots into a fresh session, then selected the original session from
the secondary window. Both switches kept the same windows and slot assignments.
After reopening with swapped slots, a narrower secondary sized the pane and terminal
grid to its own window before receiving input. The secondary retained its size
and position across session switches. A delayed secondary caught
up after the primary applied the layout. When a remote secondary reconnected,
it followed the primary’s current session even when its old session had been
deleted. Ending the active local session moved both windows to the surviving
session. With no fallback, both windows retired after a pending pane transfer.

The `monitor-subtabs` scenario in `tests/chromium/test_godot_shared_gpu.py`
passed on macOS with native windows, a private server, and a live terminal
and Chromium. It exercised a pane-header drop inside a resized and repositioned window, independent subtab pan
and zoom, empty slots, repeated drops, and adding/removing a local window.
The picker replay used two native windows on one macOS display, a simulated
touch hold, and an authenticated remote connection. It checked window swaps,
camera zoom after a swap, single-window selection, empty slots, and full
pinned titles in the remote picker and tooltip. The native-window replay also
dropped a terminal and its Chromium directly on an empty Main View, then used
the tab-bar plus on each window after moving the last group. It also dragged a tab header along the strip and onto another window, reordered an empty secondary subtab, and checked that opening Agents from the secondary used the primary dock. A three-window replay moved the live panel to the second and third docks, closed the middle and original windows, and checked the count, surviving subtab and panel. Selections from either tab strip survived subsequent refreshes. The reverse-drop replay pinched and panned the empty primary, placed a connected group outside Main at its preview, then dragged it back into Main. The primary kept its window dimensions and camera zoom when it received the group. While the reverse drag was held, the shell changed its background twice. The replay sampled both canvases, checked that the receiving window alone showed the new pixels, and verified that Esc and a desktop release restored the group at its source. Physical Android/DeX and iOS subtab selection remain unverified.

On a physical Android device with French UI and the keyboard closed, an
ADB-injected long press opened the populated tab menu. A screenshot confirmed
that both wrapped subtab titles, Rename Tab, and the red Close Tab action fit
without a scrollbar. The touch-menu smoke test covers scrolling when the
keyboard leaves only 110 logical pixels.

With the expanded touch-menu width, the same Android workspace displayed its
second subtab number and full path on one line. All four actions remained
visible. A narrow-layout regression checks that a longer path begins next to
its subtab number and fits in two lines.

## Agents panel redraw during Android pinch (GE-08)

On 2026-12-02, an Android 17 foldable replayed 45 ADB-injected pinch cycles
on populated subtab 4₁ with Agents docked. Screenshots confirmed that the
workspace panes enlarged during the gesture. The retained build changed only
the native extension in the baseline APK. A rendered macOS regression also
verified that a working icon rotates without redrawing its panel and stops
when its status changes.

| Pinch measurement | Refresh fix alone | With retained spinner |
| --- | ---: | ---: |
| Panel draws / rendered frames | 636 / 636 | 435 / 1,684 |
| Panel layout + paint per rendered frame | 17.24 ms | 6.73 ms |
| SurfaceFlinger buffer latches/s, 12-second trace | 9.7 | 9.4 |
| 95th percentile buffer-latch interval | 147.0 ms | 161.7 ms |

Panel timings use complete 30-second profile intervals. The live workload
varied between runs. The panel used less CPU time, while the display traces
showed no improvement in pinch cadence. Physical finger feel is unverified.

A separate physical split-screen replay kept 15 panes and seven wires fixed.
The camera zoomed from 0.72× to 1.62×. Run-limit and duplicate-catalog filters
had zero eligible events during pinch. The p95 presented-frame interval was
25.5 ms with filters off and on in the continuous replay, and 17.0 ms in
both settings when single cycles were replayed separately.

### Korean composition and Right Arrow

`android-runtime/android-swiftkey-completion` records the final zsh buffer after a physical device sends Korean text and SwiftKey’s Right Arrow. The raw ZLE buffer distinguishes accepted text from the suggestion drawn on screen.

## Godot mobile graph session-switch clipping and transition jank

**Physical Android E2E acceptance: pending** (no APK build, install, or device run was performed).

On 2026-12-18, transition capture, viewport projection, and mobile transition budgets were updated in `WorkspaceView.gd`, `Flat2DWorld.gd`, `TerminalWorld.gd`, `TabTransition2D.gd`, `RetainedViewport.gd`, `FlightOverlay3D.gd`, and `CellShatter.gd` to stop clipping off-canvas graph panes/released viewports and cut mobile session-switch frame drops without touching `GraphWireLayer.gd` / wire-trim code.

Headless macOS Godot unit checks passed (57 passed, 0 failed):

- `tests/run.gd -- mobile_graph_transition`: 7 passed, 0 failed (off-screen graph pane culling and 2x dolly expansion, Overview capture density scaling, released 2x2 terminal `SubViewport` extent recovery, mobile `FlightOverlay3D` pixel-budget cap, `WorkspaceView` Overview `raster_region` preservation and canvas pause/resume during transitions, `Flat2DWorld` departure camera hold and pre-handoff camera settle, and visible-pane dust particle budgeting).
- Adjacent transition suites: `connection_transition` (8/8), `switch_animation` (17/17), `session_capture_release` (4/4), `terminal_presentation` (6/6), `dust_pieces` (4/4), `navigation_raster` (7/7), and `session_resume_focus` (4/4).
- All 8 touched scripts passed `godot --headless --path frontends/godot/project --check-only`.

Next for full Android acceptance: build and install a release Godot APK on a physical Android phone/foldable and verify session switches with the agent graph enabled (Overview and Main View, Flat 2D and Flat 3D) show zero clipped panes and smooth frame cadence.

### UI-06 desktop status microphone

The status-line layout passed `cargo test -p graffitty-mods --test status_line`
at 240 and 1400 logical pixels.

On 2026-12-19, Godot 4.7.2 headless on macOS passed
`tests/status_line_smoke.gd` in desktop and simulated `--android` modes.
The desktop test verified microphone placement, drag-left cancellation outside
the button, Stop, and rejection of microphone requests from JavaScript mods.
A disabled-server fixture with synthetic capture opened the client API settings
from both a mouse click and the shortcut action with the status line closed.
The touch layout kept the microphone off the status line.

Godot unit filters passed for `dictation` (21), `user_config` (14), and
`dock_band_layout` (4), including the 28 px status bar and 32 px standard
row minimum. Physical microphones, hardware shortcuts, and device gestures
remain unverified.

## Foreground 3D scenery and transition ink (UI-20)

2026-12-19: new rendered pixel test `frontends/godot/project/tests/transition_occlusion_pixels.gd`
(Windows, Godot 4.8 console, D3D12 Forward+, GTX 1660 SUPER, run with a window; it reports SKIP under
`--headless`). It builds TerminalWorld's ink routing in miniature with the production
`terminal_ink_composite.gdshader`, `INK_MASK` and the `TransitionInk` slots. With ink active, the live
terminal wall, a flying fragment (foreground slot) and a retained graph capture all draw over a nearer
scenery box, and ink gaps still show the box. A control with ink off shows the box hiding the wall.
PASS twice. Not covered: a real authored-world switch keeping `ink_active` on every frame. The staged
full-app smoke is in the t11 notes; it needs the gft server, two sessions and the Bistro pack.
UI-20 on devices is pending.

2026-12-19 (later): terminal, graph and pane ink now stay over foreground scenery during plain camera
flights too (`TerminalWorld._ink_should_be_active` is on whenever the displayed wall exists). Full-app
Bistro smoke with a new plain-flight phase (tab effect off, tab switch): before the change, 26/26
flight frames had ink off while the terminal showed (the reported pop); after it, PASS for both
`fly_away_and_in` and `fly_away`, with every phase sampled, 0 ink-off, 0 hidden, 0 script errors.
GPUI keeps them on top by construction (scenery is a separate underlying layer); no GPUI pixel test
(DVC-blocked). UI-20 on devices is pending.

## Mod panel clicks: press and release inside the same element

2026-12-19: `graffitty-mods` clicked only when the press and the release hit the same *deepest* element,
so pressing a button's icon and releasing in the button's margin (a finger rolling off, a pointer
nudged within the button) silently did nothing. A click now fires for every element containing both
the press and the release, children included, as in GPUI; crossing to a sibling still does not click.
Regression `render::a_click_counts_press_and_release_anywhere_inside_the_element` (fails on the old
rule). graffitty-mods suite passes. Device checks of mod panels (pane header, strips, menus) on touch
are pending.

## Mobile ⋯ View menu Panels heading (UI-05, Godot)

2026-12-19: release Godot now groups the View menu's panel toggles (`TerminalHost.WORKSPACE_MENU_SPECS`:
a separator headed `Panels` above Agents, a plain one after Notifications). Touch menus label it:
`TerminalHost.separator_label` gives the heading only with touch controls; the popup builder passes it
to `PopupMenu.add_separator(label)`, and `TouchMenu` draws a labelled separator as a non-interactive
`── Panels ──` row (`TouchMenu.heading_row`). Desktop floating and native menus keep plain separators.
This matches GPUI's `mobile_menu_items`. The "Panels" string already exists in all 11 locales. Unit tests:
`tests/unit/touch_menu_panels_test.gd` 3/3 (grouping, touch-only label, rendered rows);
`localization_coverage` and `command_line` suites pass. Device checks on Android and iPad are pending.

## Checkpoints on the selected machine (UI-21)

2026-12-22, macOS. Two GPUI tests passed against isolated servers.
`this_computer_without_a_window_previews_and_saves_on_a_real_server`
checked that an empty preview and a refused save created no sessions.
`a_real_server_restores_its_own_capture` restored five sessions over a
loopback connection while the originals stayed open. The restored pane
kept its shell and working directory with a new ID. A request without
the local capability returned `forbidden`. These tests used no device UI.

2026-12-20, macOS release. With a minimal PATH lacking `/usr/sbin`, the
synthetic Codex pane in `tests/server/test_agent_checkpoint_restore.py`
reappeared in the graph but the next save reported zero resumable agents
on three runs. Using the system path for `lsof` preserved the conversation
and provider home on three consecutive runs. The unresolved pane stayed
a shell. A second test resumed a Claude stand-in, rediscovered it in the
graph, then saved its session ID and configuration folder again. Neither
test exercised provider logins.

The private-server restore test also imported the same checkpoint a second
time through the SSH profile's loopback endpoint and token. It created
distinct tabs. No external SSH host or Telegram service was involved.

2026-12-20, macOS release tests on 37074454 with local changes. Two isolated
server tests passed. `a_real_server_restores_its_own_capture` restored five
sessions over loopback and exercised the New Window transfer. The source kept
its panes and the new workspace held one distinct pane.
`this_computer_without_a_window_previews_and_saves_on_a_real_server` passed
with the private server fixture. The app socket, Telegram dialog and physical
devices still need interactive checks.

2026-12-20, macOS. Two private servers passed all 12 checks in
`tests/server/checkpoint_server_e2e.py`. The GPUI palette source test passed
for a remote connection joining and leaving. Neither test interacts with
a physical phone or a live user session.

2026-12-19: Save, both resume lists and restore now go to the server the selected window uses, over
its connection (`checkpoint_save`, `checkpoint_info`, `checkpoint_restore`); the client no longer runs
its local CLI for them. Unit tests pass: server `checkpoint_commands` 14/14 (strict `shown`, bounded
jobs, fixed argv, history-only listing, unlisted restore path refused), workspace-core checkpoint
11/11, Godot `checkpoint_server_test` 4/4 (selected-server save, list switching with the focused
window, restore on the listing server, local hand-off file, server identity, world-name rules) 5/5
and `checkpoints_test` 9/9. Server integration `tests/server/checkpoint_server_e2e.py` (two isolated
private servers, real `gft` CLI, Windows): a loopback network client of B saves into B's history only
(A unchanged), B lists it and restores it with `--remote` (no agent/node relaunch, no launcher folder);
a private-pipe client of A restores trusted (shells kept, launcher folder kept). 12/12. Not run: the
UI-21 app flow with a real remote window, the Godot remote import (`Checkpoints.restore_remote`) end to
end, and the existing private smokes `checkpoint_menu_restore_smoke.gd` /
`checkpoint_restore_acceptance.gd` against the new RPCs. UI-21 on devices is pending.

## Expand on a pane covered by an expanded tile (iPad report)

2026-12-19: a pane behind an expanded tile (two windows on one session can leave its header exposed)
showed Expand but its glass blocked the tap. Now its visible Expand moves the expansion to it; its body,
title, empty header and Close stay blocked, and the expanded tile keeps its input where it overlaps.
Godot: `PaneHeader.set_covered` (only an Expand-sized hit Control is live), called from
`WorkspacePane.set_expansion_blur`; headless smoke `tests/pane_header_covered_input_smoke.gd` replays
MobilePointer's touch-to-mouse sequence through the viewport's GUI hit test: 13/13 (a raw
`InputEventScreenTouch` reaches no Control click on its own; the app's touch path is that replay).
Unit: `pane_header_test` 11/11, `resize_to_fit_main` 6/6, `pane_resize_hit` 7/7. Core:
`expanding_a_covered_tile_moves_the_expansion_to_it` (release and isolated workspace-core). Isolated GPUI:
`covered_expand_target` hit target above the glass (main.rs covered branch, t12 hand-off), pure test in
pane_header.rs (not compiled: DVC); scratch gpui dispatch `covered_expand_target.rs` 4/4 (Expand acts,
both pieces around a covering strip act, Close/body blocked, the tile keeps the overlap, control without
the target is inert). No iPad device pass; whether the reported two-window case is this one still needs
a device trace.

## Touch Expand and Restore on a tiled pane

2026-12-21, macOS host. All 23 tests in the GPUI direct touch, pane header
and expansion test modules passed, including overlapping scroll and button
regions and an exposed Expand button on a covered tile. The iOS device
target passed Cargo check. Physical iPad taps with drift, two-window
overlap and a remote server still need verification.

**Mac replay passed on 2026-12-19** for Flat 2D and Flat 3D at rest.
The run used macOS 27.2.1, Apple M1 Max, the GPUI wgpu development
build from the working tree at `fa1e4980`, and a private local server.

Run `graffitty-gpui --smoke-test --touch-controls --test-touch-expand`
against a scratch server on macOS or Linux. Add `--plugin=flat-2d` or
`--plugin=flat-3d` to choose the world.

The replay splits a pane, enables tiling and taps the rendered Expand
button on the unfocused pane. The raw press and release pass through
`Window::dispatch_event`, the touch recognizer and the pane header.
After that pane expands, the replay finds the button again and taps it
to restore both tiles. A third pane or a stalled edit fails the run.

Separately, the iPad simulator release build passed XCTest taps on the
unfocused tile's Expand button and the expanded tile's Restore button on
2026-12-19. Both left and right tiles were checked.

The Mac replay does not exercise UIKit or a tilted wall. Repeat UI-13 on
a physical iPad to check those paths.

## Authored-world tab camera and personal-world snow (UI-20)

2026-12-20, macOS release GPUI, wgpu, private server and hidden window.
Run `tests/gpui/world_tab_probe.py` with each installed world folder. Repeat
with `--reverse`, `--zoom 1` and `--clock real` in separate evidence folders.
The simulated runs showed 25 intermediate frames per switch at 60 Hz. Both
real-clock captures showed seven intermediate frames including readback cost.
The camera stayed at the outgoing view through phase zero in all eight runs.
Both terminal markers were visible at their respective in-flight checkpoints
in the simulated runs.

A personal-world session flight with snow, 0.8 still and 0.5 motion render scales, passed
the wall and handoff checks (0 px landing drift). At 24 matched in-flight
poses, median pixels more than 12 grayscale levels brighter than a snow-free
capture fell from 15,139 to 5,108. Snow animation used wall time, so this
compares coverage across samples, not individual particles. The authored
snow atlas GPU test passed. No physical-device result is implied.

### Mobile landscape memory policy (UI-20)

2026-12-20, macOS release GPUI, wgpu, hidden window and private servers.
With `--mobile-materials`, both `world_flight_probe.py` and
`world_tab_probe.py` passed for Bistro and a personal world. Each trial opened its mesh
once and kept the materials through all 143 session frames or 41 tab frames.
Both tab trials had zero initial camera drift and both session trials had zero
landing drift. The tests simulated 8 GiB of RAM and kept the Mac renderer.

With `GRAFFITTY_TEST_WORLD_MEMORY_MIB=6144` set on the bench process, Bistro
exceeded the 384 MiB material limit and reopened once in streaming mode.
All 41 tab frames reported streaming mode and two total opens. The tested
tab switch stayed within one space. A streamed switch to a different space
still needs a reload. Keyboard resizing and physical devices remain untested.

### A delayed destination during Push/Pull (UI-17)

GPUI waits up to two seconds for the first frames. If one is still missing,
the zoom starts with the available content. Receiving that frame later must
not restart the zoom. On macOS, `a_late_terminal_releases_the_hold_without_cutting_the_camera`
passed on Metal and wgpu. In `a_timed_out_tab_and_a_ready_tab_draw_the_same_camera_path`,
wgpu matched 43 camera samples in each direction. These are clock and
projection tests with simulated inputs.

`tests/gpui/world_tab_probe.py --verify-only --evidence <folder>` accepted
13 saved captures across Bistro and a personal world and rejected all 11 simulated
copies with a missing phase mid-zoom. The captures predate the timeout change.

The visibility check passed on all 496 frames of those 13 saved captures.
During the hold and early zoom it requires the outgoing terminal. During
late zoom and after landing it requires the incoming one. Either can cover
the middle. A separate fault injection replaced each frame's marker counts
in turn with the opposite endpoints' background counts, sampled every
fourth pixel on each axis. All 496 substitutions failed as expected.
These are replays of earlier captures, with no fresh device run.

On 2026-12-20 the Mac wgpu test for a 420 ms zoom failed on the fourth
42 ms step with double easing. The single-easing run passed in both
directions. Sampling the Rust camera at 100 frame offsets per rate
(24, 30, 60 and 120 Hz) reduced the largest forward 60 Hz step from
2.077% to 1.329% of resting zoom. Repeating 30 forward switches 84 ms
apart changed the last zoom from 1.4833× to 1.0946×. The core test
checks continuity and peak bounds for both directions at eight intervals.
These samples cover the camera factor in isolation.

### Graph visibility during Push/Pull

2026-12-20, hidden macOS wgpu release runs before the bundle correction.
The 25, 100 and 300 wire trials covered 18 switches, plus eight repeats at
25 wires. All 26 kept both tabs live with no missing graph frames.
In the 25-wire Pull captures, wire contrast under an arriving pane relative
to settled contrast fell from 1.933 to 0.467, 0.527 and 0.467. The expected
values were 0.482, 0.499 and 0.478. During Push the other tab draws on top,
so these samples cannot isolate the same effect.

The subsequent ribbon correction passed the wgpu pixel check
`ribbon_fade_covers_only_the_pixels_inside_a_pane` and the CPU geometry
check `fallback_ribbon_marks_keep_their_own_pane_coverage`. These checks
exercise the renderer and geometry separately. The release captures above
predate that correction.

On 2026-12-20, the queue marker coverage test matched 1,734 square
footprints against a pixel reference across pane gaps, seams and overlaps.
The Mac wgpu and Metal tests checked opacity at 41 positions across a
shared edge and clipped a failed delivery's detached trail halfway around
a bend. Headless Godot passed 11 live tab, 13 graph wire and 21 overlay
tests. A separate nine-step draw replay updated the captured trail on all
visible steps and skipped two hidden steps. This checks draw scheduling
and geometry. It does not measure the final screen pixels.

### Streamed world frame retention (UI-20)

2026-12-20, macOS wgpu. All 39 world preview tests passed.
`budget_fallback_and_resize_hold_the_last_painted_frame` checks retention
of the rendered texture, replacement by an interrupted blend, and rejection
on a format change. Physical keyboard resizing remains untested.

### Session selection during delayed input (IN-04)

Godot 4.8 on macOS passed 130 headless tests matching `remote` and three
matching `terminal_theme` on 2026-12-20. A recording peer in
`remote_connection_status_test.gd` received no outgoing keys, IME bytes,
paste or clipboard replies before selection. The newest switch reply
controlled when input resumed. Another fixture drained 41 acknowledgements
across receive budgets and checked that a replacement connection survived
a delayed close. These are simulated connections.

On 2026-12-20 the client-core library passed 225 tests and private replay
passed 11 on macOS. A local IPC peer checked input during selection,
including a key queued behind an IME commit until the switch reply. A successful
switch drops the queued key. Rejection lets the original pane receive it
once. The five reported errors have no confirmed source client. This run
did not exercise a real reconnect or a physical keyboard.

### Desktop microphone near the top edge (UI-06)

On 2026-12-20 Godot 4.8 headless passed 24 dictation and 3 slide-track
tests on macOS. The top-edge case places Enter below the microphone while
keeping the upward gesture. Six shared gesture tests passed. The GPUI Mac
unit runs passed 1116 tests on wgpu and 1017 on Metal, with 5 and 6 ignored
respectively. These checks use synthetic input. The Godot hold test calls
the timer callback directly. Physical microphone and device checks remain open.

### Interrupted world tab zoom and snow coverage (UI-20)

2026-12-20, Mac wgpu. The reversal unit test reused one allocation for
two opposite switches. With the address as the switch key, the first
waiting frame jumped from 1.1095694× to 1×. With independent switch IDs
the waiting frame holds the displayed zoom and the reverse motion pulls
back. This exercises address reuse deterministically. It does not establish
how often the allocator reused addresses in the installed app.

The headless GPU test measured visible snow against a uniform background
over four samples. At full resolution the old shader covered 0.31% of the
image and failed the test. The current shader covered 0.10% at full and
0.12% at half resolution. The release test with authored snow also passed.
With each world's default camera, resident and streamed landscape captures
matched pixel for pixel at 1920 × 1080 on Mac for both Bistro and a personal world.

On 2026-12-20 a Mac wgpu release replay used 143 recorded personal-world camera
poses and the authored snow atlas over a blank background. Drawing snow
after resizing the scene gave identical 1920 × 1200 pixels for all 143
poses at scene scales 0.5, 0.8 and 1.0. At 0.5 scale the earlier floating
point bilinear resize simulation reduced RMS contrast by 14.5% on average.
This isolates the weather pass. The full scene, mobile and physical display
were outside this comparison.

### Queue marker planning

On 2026-12-20 both Mac release marker benchmarks passed with zero measured
position error at 10, 100 and 300 wires. Two comparisons each alternated
the earlier and changed release binaries eight times. At 300 wires, pruning
distant obstacles cut median initial placement from 7.34 to 4.46 ms.
Indexing large queues then cut median cached zoom placement from 67.4 to
38.7 µs per step. At 100 wires the same comparison measured 11.15 and
11.6 µs. The CPU reroute test checked dash phase across a pane edge.
These checks omit full-frame presentation costs.

### Saved dock and movie traces on macOS

Repeat the input check on both flat worlds with a release build that
includes `terminal-bench`. On 2026-12-20 the macOS wgpu run passed with
two new private server runs per world.

```sh
GRAFFITTY_TEST_CAPTURE_BIN="$PWD/target/release/graffitty-gpui" \
GRAFFITTY_TEST_SERVER="$PWD/target/release/gft" \
uv run --no-project --with websocket-client --with numpy --with pillow \
  python tests/gpui/test_scripted_capture.py ScriptedPixels
```

2026-12-20, macOS release wgpu. The [scripted capture example](../../videos/gpui/README.md#reproduce-a-terminal-input-sequence)
and an empty-action control each captured 18 frames at 2562 × 1602 on
the default launch and again with `--plugin flat-3d`. In both pairs,
frames 0–3 matched pixel for pixel. The input sent at frame 3 first
changed pixels at frame 4. Both controls ended on the same pixels as
they started. The private shell echoes asynchronously. The observed
one-frame delay is not a timing guarantee or a physical-device FPS result.

2026-12-20, Godot 4.8 headless. Filters `dock`, `fit_reflow` and
`slide_grid_hold` passed 60, 5 and 8 tests. Rechecking saved GPUI Flat 2D
and Flat 3D frame sequences passed both dock-toggle and fit-hitch probes,
with zero dock hold timeouts. These were existing captures.

The simulated weather clock test passed from frame 0 through 126 with two
draws per step and 200 ms between readbacks. The offline exporter passed
nine timeline tests. Four existing Bistro and personal-world tab recordings passed
the probe before encoding and decoded to 41 frames each at 60 fps. Those
recordings predate the weather clock and rapid reversal changes.

The UI-09 probe also flags a one- or two-frame return to the other page
between settled frames. Five unit cases passed. Replaying the four saved
simulator recordings on 2026-12-20 still detected the 13 and 2 black frames
in the earlier builds. Neither corrected recording triggered the black-frame
or brief-page checks. Similar-brightness layout changes require visual review.

## UTF-16 form and composition ranges (IN-01, IN-02)

On 2026-12-20, the Mac GPUI wgpu and Metal suites passed
`form_text_reports_the_returned_utf16_range`,
`form_selection_preserves_the_leading_caret` and
`composition_never_splits_a_surrogate_pair`. The terminal-core range test
checked matching byte and UTF-16 slices across emoji and Hangul. These tests
call the input adapters and core directly. Mobile keyboards, including
selection handles and the candidate window, still need a device check.

## Bistro flight path

2026-12-22, macOS CPU simulation with the local Bistro 0.0.3 camera file.
`local_bistro_camera_json_consecutive_flights_stay_within_turn_rate_and_detour_bounds`
passed all eight legs at 60 and 120 Hz. Leg 7 to 8 peaked at 173.5 and
173.6 degrees per second respectively, down from 446.7 at 60 Hz. The path
measured 143.50 m against 102.79 m direct. A second run covered all eight
legs in both directions at both rates with both flight effects (64 cases).
Between views 7 and 8 the 1.5 s Fly Away flight peaked at 213.5 degrees
per second in both directions at both rates. Fly Away and In retained
the 2.1 s results above. This measures motion math only.

2026-12-22, macOS. `local_bistro_release_round_trip` installed and removed
the local Bistro 0.0.3 ZIP in a temporary directory. Progress totals, file
hashes, manifest, presets and cleanup passed. The three reference files
were extracted separately from the same ZIP. This checks extraction and
installation offline, without comparing to an independent source tree.

## Fly Away overlap and clipboard precedence

2026-12-22, macOS wgpu release with local changes. In the interrupted
flight in `tests/gpui/fly_away_order.py`, unmatched ink at the handoff
from assembled letters to live terminals measured 0% for both prompts in
Flat 2D and 0.20% and 0% in Flat 3D. Blur changed zero wire pixels.
Four runs per world also switched to a streaming PTY from 42 × 11 to
119 × 29. The frozen and live grid labels agreed in all eight runs while
the counter advanced. A second series of four runs per world also compared
pixels 0.1 ms before and after landing with the camera and flight clocks
synchronized. Both magenta grid labels had 0% unmatched ink within one
pixel in all eight runs. The moving counter was excluded from the pixel
comparison. Four more runs per world and one additional Flat 3D run with
`--native-lens` passed the same check, with a moving green marker to
detect a stale live image. Both labels stayed in the outer quarters and
their median colors changed by at most three levels per channel. Mobile
handoffs remain unverified.

With a status tick 30 ms after resize and the grid redraw another 320 ms
later, the previous capture showed 42 × 11 at landing and 119 × 29 live
in all three trials. Refreshing the text just before the first visible
arrival gave 119 × 29 on both sides of the handoff in nine release runs
(four per world plus Flat 3D with `--native-lens`). Both labels had 0%
unmatched ink within one pixel. The counter advanced in all nine runs.
This covers redraws during departure. Output after the first visible
arrival stays frozen until handoff.

2026-12-20, macOS release. Sharing the camera scale and rotation within
each piece preserved the exact letter vertices and dust corners in the
Rust tests. Five repeats of `dust_corner_cost` measured median per-piece
times of 149.9 ns before and 142.9 ns after. This measures corner math
only. Device frame times still need a separate measurement.

2026-12-20, macOS release tests on 37074454 with local changes. All seven
native Metal render tests passed. `nearer_flight_wins_in_either_draw_order`
read back the second layer's center pixel in both draw orders. The wgpu
test `overlapping_flights_share_depth_only_within_one_viewport_and_frame`
checked attachment reuse and isolation. Mobile pixel order and frame times
remain unmeasured.

Android and iOS release cargo checks passed. IN-09 still needs a physical
iOS paste of an item containing both text and an image.

## Mac app updates and session continuity

2026-12-20, macOS arm64, release build with local changes. The isolated
`macos_install_script_e2e.py` passed both a fresh install followed by an
update and an update from a copy of the installed app. Both runs kept the
attached and detached programs alive, preserved their screen contents,
accepted further input and reopened the same session.

Four isolated `test_terminal_holder.py` cases passed. They checked session
leadership and launch marker removal, crash recovery, planned restart and
handoff to a newer build. The live user server was outside these tests.

## Tab switching, worlds and terminal navigation

2026-12-20, macOS arm64 release, isolated wgpu runs. The tab push benchmark
used 12 panes and 25, 100 and 300 edges. Each build ran three rounds and
then five more in both directions. All 96 switches produced a moving frame.
In the five-round comparison, median CPU time per frame for 300 edges went
from 4.99 to 4.92 ms and p95 went from 6.93 to 6.56 ms. This small difference
does not establish an Android frame rate improvement.

Two personal ZIP archives passed offline installation, Lua loading and one
tick each. The renderer readback test kept the same pixels after discarding
an incomplete detail upload and freed its staged bytes. Sustained mobile
memory pressure and recovery still need a device run.

The three terminal-core prompt jump tests passed with and without marks,
including the live bottom, scrollback top and alternate-screen guards.
The stale Chromium resize check passed against an isolated server with a
placeholder browser host. It exercised the RPC and workspace boundaries.
It did not exercise the native browser or a mouse-driven close.

The macOS wgpu landing probe followed the terminal and scenery cameras
from 25% zoom through two authored routes. The final flight frame differed
from the settled pane background at 0.149% and 0.070% of sampled pixels.
Both runs retained the cyan text through handoff. Two 35-frame typing runs
showed zero measured background change on the first key. These offscreen
runs used simulated timing and do not measure Android presentation speed.

## Fractional path seams and display wake

2026-12-20, macOS arm64 release. In a 64 × 64 wgpu readback, splitting a
white band at .3 or .7 of a pixel gave red 191 instead of 255 on both axes.
After centroid interpolation, all six joins including .5 matched the
continuous reference within three levels. All 142 renderer tests passed.
Seven display-link tests passed, including retry after a missing screen.
A physical lock and wake cycle remains unverified.

## Restore, docks and provider backpressure

2026-12-20, isolated macOS release runs. All four private-server restore
scenarios in `test_checkpoint_restore_runtime.py` and both workspace
presentation cases passed. The verified-link retry test used a fake
sign-in. No Telegram messages were requested.

All six wgpu probes passed, covering divider hit testing during slides,
title drags during Cmd+B, resting hit targets, delayed Fit frames, Cmd+B
motion and the 300-edge dock benchmark. The Fly Away order readback passed
in flat 2D and flat 3D. Neither run measured a phone display.

A loopback Gemini fixture accepted all 242 queued audio batches and one
finish after a delayed setup. The separate server test delivered finish
once after a full Opus queue drained. No provider availability comparison
or physical microphone result can be inferred from those fixtures.

## Terminal zoom, session isolation and dictation expiry

2026-12-20, macOS release. The Android motion mask calculation used at
most six strikes across 121 zoom steps per display density. The Swash
test compared bounds and mask bytes for four glyphs and four strikes at
three logical sizes each. All 143 wgpu tests passed. The layout cache
retained the resting entry across 1,100 distinct moving sizes. Android
presentation timing and screenshots remain unverified.

The two Gemini loopback cases for a pending disconnect and an actual close
each passed 25 consecutive runs. They used no provider credentials.
On 2026-12-20 the release test
`device_session_distinguishes_disconnect_from_expiry_without_losing_preview`
passed 20 consecutive runs. Each run exercised both Gemini model settings
against a local WebSocket provider with and without a preceding expiry
warning. The session retained interim text and reported the correct cause.
These fixtures cannot measure disconnect rates on the live service.

The private server test in `test_new_window_session.py` verified a separate
session with the original session intact. No native window was opened.

## World visibility and memory pressure

### Android trim delivery and session switching

2026-12-22, local 0.0.16 build 63, release arm64 library in a disposable
test package, macOS arm64 test server, Bistro with a 512 px mobile texture
setting. The check below passed on a Galaxy S20 FE (API 33, Mali) and
Galaxy Z Fold7 (API 37, Adreno). Run it with the test activity open.

```sh
python3 tests/gpui/android_memory_trim.py --serial SERIAL --package TEST_PACKAGE
```

The check sends a simulated RUNNING_CRITICAL callback and verifies that the
same process dispatches it on the render loop. It does not induce real memory
pressure. The S20 FE also logged six UI_HIDDEN callbacks and dispatches across
six Home/return cycles. Session switching (12 taps) kept the same process.
The highest sampled session-switch VmRSS was 962 MiB, up from 833 MiB on
build 60. Sampling does not capture the peak of each frame.

On the Fold7, the isolated activity on a 1080 × 1920 virtual display survived
32 session-switch taps. Graphics PSS grew from 614 MiB to 954 MiB during the
first 16 and reached 959 MiB during the second 16. The two-session fixture
does not establish stability under sustained multi-agent output on the
physical display. That workload still needs a long run.

2026-12-20, macOS arm64 wgpu release, 512 × 512 offscreen. The
`culling_matches_the_full_landscape_at_every_view` readback matched
every RGBA byte at nine Bistro views and ten personal-world views.
At 512 triangles per cluster, Bistro submitted 15,119,402 of 37,011,501
triangles across nine views. Draw calls increased from 1,755 to 2,471.
The personal world submitted 4,826,996 of 6,396,330 triangles.
Both incremental capture tests and the local snow-atlas motion test passed.

Set `WORLD_TEST_TIMING=1` for the optional timings. The test alternates
full and culled draws after warmup, resets the retained frame, and waits
for the GPU after each batch of four. Mean times were 1.66 and 1.08 ms
for Bistro, 0.77 and 0.70 ms for the personal world. These times exclude
terminal rendering, display presentation and mobile memory pressure.

## Session transfer and menu lifetime

2026-12-20, macOS arm64, Godot 4.8 regression reference. After a transfer
closed a connection, rebuilding the restore menu accessed a freed node.
The corrected `checkpoint_server_test` passed all eight cases. The full
suite passed 1,244 tests. All six `test_session_transfer.py` cases passed
on three consecutive runs. Native CLI checkpoint validation rejected
18 invalid operations while preserving valid recovery. The concurrent
checkpoint writer and reader check also passed.

## Sidebar touch feedback

The release tests covered the close button's horizontal position against
the splitter, press cancellation, and active styles in mods on macOS.
Android and iOS test targets compiled. Physical touch checks remain open.

## Dropping a tab after a Sessions preview

2026-12-20, macOS arm64 release. All nine cases in
[test_session_transfer.py](../server/test_session_transfer.py) passed
three times with a private server. A client already at the destination
could pull a tab from a named source. A wrong source left membership
unchanged. Moving the last tab removed its empty source and left the
destination usable. The transferred processes kept running.

Before the notification fix, both destination viewers received old OSC
notifications again. After the fix they received only the new ones, once
each. The server suite also covered the input echo sequence on transfer.

GPUI unit tests covered the origin during a hover preview, the tab caption
in the other window, docking on the previewed strip, detaching from the
original session and cancellation on disconnect or session closure.
Android and iOS test targets compiled. The desktop drag and the absence
of a source-window flash still need an on-screen check.

## Repeated session switches

2026-12-20, macOS arm64 wgpu release with `terminal-bench`.
[workspace_repeat_probe.py](../gpui/workspace_repeat_probe.py) passed
9 rounds and then 30 rounds in each of Flat 2D and Flat 3D. Every third
round switched away and straight back. Across 78 rounds, the private
server logged zero workspace rejections. Both histories stayed free of
stale input and paste markers. The expected command output appeared in
the destination pane each time. This covers a window switching its own
session.

[workspace_transfer_race_probe.py](../gpui/workspace_transfer_race_probe.py)
used a second client to move the focused pane before the first saw the new
layout. On the same macOS release configuration, three rounds produced
54 server rejections and seven visible errors before the fix. The repeat
produced 54 rejections and zero visible errors. With `--rounds 9 --expect clean`
in each flat world, all 324 late requests were rejected, no stale text
reached the destination and no errors appeared. All ten tests in
[test_session_transfer.py](../server/test_session_transfer.py) passed,
including the unrelated viewer and renewed subscription checks.

## Mobile interruption checks

2026-12-20, release builds. The host test
`refocusing_before_another_blur_invalidates_the_first_stop_timer` verified
that a second Android focus loss cannot inherit the first stop timer.
Fourteen host tests in `ios_window_swap.rs` passed, including deactivation
during a pending window swap and activation after the old timer fired.
Both mobile test targets compiled. Physical microphone input and iPad
presentation during Control Center still need device runs.

## Graph pulse pixels

On 2026-12-20, the macOS arm64 wgpu release passed
[graph_tab_push_bench.py](../gpui/graph_tab_push_bench.py) with
`--graph-pulse`. A synthetic pulse on a real graph wire moved from
Y 282 to 414 to 546 pixels at 0.3, 0.6 and 0.9 seconds. All 34 changed
pixels in each capture were inside the expected marker bounds. The
pulse-free reference, measured positions and images stayed local.
This run did not exercise a provider hook, queue delivery or a receipt.

A second run injected one journal entry into each of three fresh graph
snapshots. The client rendered a moving pulse for `sent to receiver`,
`delivered to Codex` and `received in conversation`. At 0.3, 0.6 and 0.9
seconds all 34 changed pixels stayed inside the expected marker bounds
in each of the nine captures. This covers client event handling and drawing.
The event source and animation clock were simulated.

The macOS headless Godot reference also passed all 47 checks in
`tests/graph_link_animation_smoke.gd` with the release graph fixture on
2026-12-20. An early receipt kept the handoff moving through a zoom,
and the check appeared at the receiving port after the handoff arrived.

## Isolated desktop link menu

On 2026-12-20 the macOS wgpu release with `terminal-bench` passed
`--smoke-test --test-terminal-links` with `GRAFFITTY_TEST_ISOLATED_LINKS=1`.
The fixture exercised web and file links, mouse reporting outside the Korean
label, a custom binding, a drag and closing the source pane. The 40-digit
mouse report wrapped across two rows in a 39-column split. The app intercepted
clipboard, external browser and Chromium actions. System integrations and
mobile long presses still need separate checks.

### 2026-12-22 · Desktop integration and Android test build

- On macOS, the Graffitty frontend and world renderer test targets passed
  1,562 and 84 tests respectively. Eight frontend and four renderer tests
  were ignored. Client configuration, bindings and core passed 343 tests.
  The mobile packaging suite passed 40 tests.
- Android release build 55 installed over the standalone test app on a
  foldable. The installed APK matched the built file by SHA-256. The activity
  started and its process remained present. The Play package was unchanged.
- This is launch evidence only. The first-frame keyboard fit, real keyboard
  composition, microphone recovery and live world rendering still require
  physical-device checks. The Quick Select accept fix was tested in core
  after the Android core compilation started.

### 2026-12-22 · Flat 3D typing and session arrival

On macOS 27.2.1, the working tree based on `5f9de042` passed the following
automated checks for [Flat 3D typing and session arrival](controls.md#flat-3d-typing-and-session-arrival).

- `zoomed_out_typing_keeps_the_whole_viewport_in_the_canvas` checked all four
  corners during 90 typing frames and 90 return frames at three pan offsets,
  three zoom levels and two animation speeds. The largest permitted
  excursion was 0.01 logical pixels.
- `zoomed_out_typing_keeps_both_sides_of_the_wall_opaque` read back 42
  wgpu frames with 1.5° requested curvature and the projected canvas zoom
  and offset. These include 30 adaptive samples and 12 typing-mode samples
  at high zoom and after the lean stops.
  The opaque test texture measured 1144 × 720 (1×) and
  1144 × 1586 (1.25× and 2×). Five horizontal lines per frame included the
  first and last rows. Both tilt directions kept alpha at 255 inside the
  border and at least 230 on the antialiased outer pixel.
- `saddle_texture_covers_panned_typing_without_moving_the_displayed_camera`
  checked the four corners over 180 frames at each of two target scales
  after a 25% zoom and a pan of (200, −400) logical pixels.
  `far_pan_keeps_screen_rays_on_the_visible_side_of_the_saddle` checked
  1,089 points for each curvature direction at 3× manual zoom. When the
  requested bend exceeded the texture bounds, the rendered bend decreased.
- The scene and frontend tests checked delayed claims, layout acknowledgments,
  grid changes and repaint readiness before capturing incoming text.
- Two macOS release wgpu runs of `fly_away_order.py` captured the old
  42 × 11 heading after a 166 ms grace. Flat 2D first subscribed at the
  final size. Flat 3D observed one resize. Both showed 119 × 29 before
  incoming text became visible. A second visible draw kept the first
  counter value while live output advanced by five and six ticks
  respectively. At handoff, unmatched ink within one pixel stayed below
  0.2% on the left label and was zero on the right.
- A repeat on Flat 2D, Flat 3D and Flat 3D with `--native-lens` kept
  both captured headings at 119 × 29 after the 42 × 11 start. The live
  counter advanced by five, four and four ticks respectively. The right
  label had zero unmatched ink in all three runs. The left label had
  0%, 0.1971% and 0% unmatched ink respectively.
- On macOS, the release build passed `tests/gpui/tab_layout.py` for
  `new-pane-physics`, `transfer-refusal`, `pane-drop`,
  `cancel-session-hover` and `join-session-hover` on separate private
  servers. The physics case covers floating and stashed neighbours from
  Godot's `new_terminal_physics_smoke.gd`. Before the Overview fix, the
  floating neighbour appeared at x=400 instead of x=468. The refusal
  case uses a locally invalid request and checks focus and subscription.
  It does not simulate an asynchronous server refusal.
- On macOS, `session_interrupt_drag.py` passed in Flat 2D and Flat 3D
  with a release build and an isolated server. Each mode checked 50
  images across both switch directions and both flight styles.
  After interrupted switches settled, the terminal marker followed the
  drag by 72 × 36 pixels. The probe drives geometry directly and does
  not cover physical pointer input or dragging during flight.
- All 24 Flat 2D phases of `dock_toggle_probe.py` passed on macOS
  release wgpu with zero hold timeouts. For Godot's
  `sidebar_toggle_mid_gesture_smoke.gd`, the rest and mid-slide phases
  each recorded six consecutive trackpad zoom steps. All 13 and 22 frames
  respectively passed the pixel checks. The marker starts on row 3 so
  the fixed-size title stays clear of it at the final 0.487× zoom.
- On macOS release wgpu, `dock_toggle_probe.py --world flat-3d
  --typing-ownership` retained the entire cyan sample and blue ink in
  every sampled gap column in all 35 first-control frames. The right pane
  was a spawned child 45 units higher, with no graph edges.
- Seven return wires to one input had distinct vertical runs in scene-core
  and the headless Godot geometry test with an isolated Rust binding.
  The GPUI routing test found no overlapping runs or crossings with eight
  inputs to the router across zoom jitter. These are geometry checks only.
- Three macOS release wgpu runs of `dock_toggle_probe.py --world flat-3d
  --typing-linked` passed with two free panes and one Turn completed wire.
  All 105 first-control images retained the entire cyan sample on the right
  and wire ink in every sampled gap column. Removing the cyan patch or
  replacing the wire with its dark outline failed the synthetic checks.
- On macOS release wgpu, `--world flat-3d --typing-tiled` passed three
  times with two wired Main View tiles. The fixed-step test now advances
  pane magnification and the camera together. Repeat error rounded to at
  most 0.002 px for both hide and show, within the 1 px limit. The earlier
  mixed clocks gave 4.84 px and 1.20 px. This run checks timing only.
- Godot passed all five `chromium_links` checks. Shared Rust passed the
  40-step zoom and return plus overlap, ownership and layout changes.
  Live browser link pixels still need a separate check.
- The graph handoff check passed on macOS release wgpu in Flat 2D,
  Flat 3D with the tilted fixture and Flat 3D with the app lens. Each
  retained 100% of the sampled graph colors in seven live draws. Wire
  and socket masks passed separately. Rechecking the earlier captures
  caught the border covering the wire in all 21 draws.
- Bistro passed `world_typing_probe.py` on macOS release wgpu at 0.5
  render scale with weather off. Across 180 frames per run, the largest
  step was 0.00488 normally and 0.00602 with `--still-camera`. Both
  returned to the original median luminance. The still run also held
  sheet curvature off and reached a peak deviation of 0.00957. Each run
  included 40 pre-key frames and at least 60 idle draws after release.
- The protocol rejects zero encoded and source dimensions. All 22
  protocol tests and three Godot `chromium_video_frame` tests passed
  on macOS. This does not exercise a hardware decoder.

Interactive typing and session switches with connected panes still need
a manual check across terminal sizes.

### 2026-12-22 · Sessions and graph messages

On macOS 27.2.1, the working tree based on `5f9de042` passed these checks.

- Ten isolated server cases in `tests/server/test_session_transfer.py`
  passed with the release CLI. A stale pane group was rejected before
  transfer. Rejoining a split tab after refusal preserved the shell PIDs.
  The two graphical session-panel scenarios were excluded.
- The desktop unit tests in `graph/history.rs` covered reopening cached
  bodies, retrying failed reads and evicting removed journal entries.
  All three Godot `graph_queue_message` reference cases passed headlessly.
- The Godot headless reference passed 10 navigator and 8 touch menu cases.
  Window-to-window dragging and physical touch input still need device checks.
