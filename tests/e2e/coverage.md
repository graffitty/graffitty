# Coverage, execution, and reporting

These specifications are broader than implemented automation. Keep pass/fail/blocker
records per scenario; do not mark the entire requirements set done from a build.
A scenario with no result here is pending.

## Shared scenarios, 2026-12-22

Each map lists the shared scenarios and the script that replays each one. A link
is not a pass result. Run `python3 tests/gpui/test_parity.py` to check for missing
or duplicate cases.

| Map | Shared cases |
| --- | ---: |
| [Desktop](../gpui/parity-desktop.md) | 60 |
| [Mobile](../gpui/parity-mobile.md) | 102 |
| [Services](../gpui/parity-services.md) | 40 |
| [Rendering](../gpui/parity-rendering.md) | 25 |

## Replaced window tests, 2026-12-23

The old macOS tests that opened real windows are deleted. Their results below stay as
history: they were true for the build named beside them, and you cannot rerun them.
Run a replacement with `uv run tests/gpui/e2e/run.py SUITE/NAME`.

Every case linked in this table passed on macOS on 2026-12-23, or on the date in its row. The app draws into memory
there, and input is simulated. Real focus, physical touch and a real Korean
input method are not covered.

| Old window test | Case now | No test now |
| --- | --- | --- |
| Split, fit and title double-click | [tabs-and-panes/split-keeps-view](../gpui/e2e/cases/tabs-and-panes/split-keeps-view.py), [tabs-and-panes/pane-add-controls](../gpui/e2e/cases/tabs-and-panes/pane-add-controls.py), [tabs-and-panes/title-double-click](../gpui/e2e/cases/tabs-and-panes/title-double-click.py), [tabs-and-panes/fit-to-pane](../gpui/e2e/cases/tabs-and-panes/fit-to-pane.py), [mac-trackpad/zoom-and-pan](../gpui/e2e/cases/mac-trackpad/zoom-and-pan.py) | |
| Pane drop, stash drop, physics | [tabs-and-panes/stash-navigation](../gpui/e2e/cases/tabs-and-panes/stash-navigation.py), [tabs-and-panes/stash-outside-main-area](../gpui/e2e/cases/tabs-and-panes/stash-outside-main-area.py), [tabs-and-panes/pane-repulsion](../gpui/e2e/cases/tabs-and-panes/pane-repulsion.py), [tabs-and-panes/tiles-push-floating](../gpui/e2e/cases/tabs-and-panes/tiles-push-floating.py) | A drop that conflicts with a server move is a Rust test only. |
| Drop on a Sessions row | [sessions/drop-on-sessions-panel](../gpui/e2e/cases/sessions/drop-on-sessions-panel.py) | |
| Checkpoint save and restore dialog (added 2026-12-26) | [sessions/checkpoint-viewer](../gpui/e2e/cases/sessions/checkpoint-viewer.py), [android-runtime/android-checkpoint-dialog](../gpui/e2e/cases/android-runtime/android-checkpoint-dialog.py), [sessions/checkpoint-restore-notice](../gpui/e2e/cases/sessions/checkpoint-restore-notice.py), [remote-control/hidden-server](../gpui/e2e/cases/remote-control/hidden-server.py) | Choosing sessions on a second server; a server that disconnects while the dialog is open. |
| Expand and Restore | [tabs-and-panes/expand-pane](../gpui/e2e/cases/tabs-and-panes/expand-pane.py), [android-simulated/expand-pane](../gpui/e2e/cases/android-simulated/expand-pane.py) | |
| Browser pages, tabs and close | [tabs-and-panes/chromium-tab-layout](../gpui/e2e/cases/tabs-and-panes/chromium-tab-layout.py), [chromium/embedded-input](../gpui/e2e/cases/chromium/embedded-input.py), [chromium/page-controls](../gpui/e2e/cases/chromium/page-controls.py) | Dragging a page tab by touch. |
| Shared browser pictures | [media-transport/local-chromium-shared-gpu](../gpui/e2e/cases/media-transport/local-chromium-shared-gpu.py) | The painted PNG fallback after a refused hardware codec. |
| Graph wires and Queue Inspector | [agent-graph/graph](../gpui/e2e/cases/agent-graph/graph.py), [agent-graph/wire-menu](../gpui/e2e/cases/agent-graph/wire-menu.py), [agent-graph/returns-fan-in](../gpui/e2e/cases/agent-graph/returns-fan-in.py) | Reconnecting a wire with a waypoint; removing a waypoint from its menu. Limits and deadlines are Rust tests only. |
| Agent shortcuts | [agent-graph/agent-shortcuts](../gpui/e2e/cases/agent-graph/agent-shortcuts.py) | |
| Remote sign-in, empty server, Retry and Cancel | [remote-control/empty-server](../gpui/e2e/cases/remote-control/empty-server.py), [remote-control/servers-stay-connected](../gpui/e2e/cases/remote-control/servers-stay-connected.py), [remote-control/connect-all](../gpui/e2e/cases/remote-control/connect-all.py) | Windows on a second display. |
| Upload with one missing file | [integration/workspace-controls](../gpui/e2e/cases/integration/workspace-controls.py) (file drop) | The missing file is a Rust test only. |
| Korean composition | [integration/text-composition](../gpui/e2e/cases/integration/text-composition.py) | A physical input method. |
| About, settings drafts, Multi-Monitor | [integration/dialog-focus](../gpui/e2e/cases/integration/dialog-focus.py), [integration/settings-fields](../gpui/e2e/cases/integration/settings-fields.py) | |
| Link menu | [terminal-tools/link-menu](../gpui/e2e/cases/terminal-tools/link-menu.py) | Closing the pane under an open menu. |
| Pressed menu rows | [android-simulated/android-ui](../gpui/e2e/cases/android-simulated/android-ui.py) | The pressed row is a Rust test only. |
| Scroll bar capture | [flat-world/scrollbar-interactions](../gpui/e2e/cases/flat-world/scrollbar-interactions.py), [android-simulated/scrollbar-interactions](../gpui/e2e/cases/android-simulated/scrollbar-interactions.py) | |
| Mod dialogs and popups | none | Rust tests only, in `mod_panel/overlay.rs`. |

## 0.0.17 release run, 2026-12-23

**All 193 selected macOS cases passed**, 188 in the full run and five when repeated alone.
The app drew into memory and input was simulated, as above.

- Repeated alone: `agent-graph/agent-shortcuts` and `remote-control/empty-server` (the
  scripts waited for the wrong thing; both are corrected), `chromium/embedded-input`,
  `media-transport/narrow-link-text` and `tabs-and-panes/tab-strip-layout` (timing under
  load is the likely cause, not a proven one).
- Not in that run: `agent-graph/claude`, `cross`, `codex-daemon` and `codex-local`, which
  need real agent accounts.
- The nine `windows/` cases passed on a Windows PC earlier that day, on an earlier build.
- Android emulator: `android-messages-copy`, `android-pan-clipping`, `android-pane-controls`,
  `android-multiserver` and `android-remote-state` passed. The last two needed corrected
  scripts. The other `android-runtime` cases were not repeated on this build.
- **`android-chromium-url` fails on the emulator.** While a terminal prints without a
  pause, a new page address takes 3.5 to 5.8 s to arrive instead of under 3 s. The cause is
  unknown, and it has not been tried on a phone with this build.
- `tests/graph/test_node_dropdowns.py` passed three times in a row.
  `tests/chromium/headless_chromium_e2e.py` fails: its own client gets no first picture.
- The Android start screen kept its shape at a folded phone's size on an emulator. The
  matching iOS change is covered by a build test only.

## macOS arm64, 0.0.16

- GPUI release unit tests passed 2,221 cases with nine ignored. Three of the nine passed separately.
- The signed package passed all 11 session-window phases with both original shells alive. The nested Chromium host timed out during shutdown before the owner-close fix. It now exits within 15 seconds while the control socket stays connected.
- The tab, pane and browser window tests are now [replaced](#replaced-window-tests-2026-12-23). Their first run passed 15 of 19. In floating test windows, `detach-tab` and `chromium-encoded` passed on rerun. The other two stalled on a workspace tab click, a Sessions header click or the inactive Chromium close button.
- After the replay changes, **all 19 Mac cases passed in one run** with the wgpu release binary and floating test windows. All seven focused checks also passed on fresh servers. These included three full Chromium runs, two Flat 2D inactive-tab closes, one Flat 3D inactive-tab close and one simulated touch-strip close. See [Chromium close buttons](#chromium-close-buttons-2026-12-22).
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
- On an iPad simulator, renaming a session left the name without the
  keyboard: simulated hardware keys reached the app raw and gave ㅎㅏㄴㄱㅡㄹ.
  After the fix the name has the keyboard as soon as it opens, with the
  on-screen keyboard down. Tapping the name opens that keyboard, whose keys
  composed 한, and Return saved it. Korean typed in the terminal afterwards
  composed. XCTest key presses do not compose on this simulator, in Settings
  search either. Real keyboard events sent through the simulator's HID client
  do: they gave 한글 from the first key, Ctrl+Space and Caps Lock switched the
  language, Return saved the name and Escape left it unchanged. The simulator
  ignores the LANG1 (한/영) key in Settings search too, so that key and a
  physical iPad are unverified.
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
The window replays among them are now [replaced](#replaced-window-tests-2026-12-23).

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

On both renderers, a removed window test tapped Expand and Restore with
simulated touch, then sent two rapid expansion commands before the first
reply. Both tiles were visible after the replies. In a second one,
three commands during a pending focus edit expanded the intended tile.
The expansion survived a session round trip. Now: [tabs-and-panes/expand-pane](../gpui/e2e/cases/tabs-and-panes/expand-pane.py), [android-simulated/expand-pane](../gpui/e2e/cases/android-simulated/expand-pane.py).

Both renderers also passed the removed upload test. With one
missing file, the remote PTY received the valid file's uploaded path, then
the queued paste and typed input in order. The uploaded bytes matched.
Only the Rust tests in `attachments.rs` check a missing file now.

The removed window tests ran each macOS case against a fresh server.
Both renderers passed split and fit, pane drop, cancelled session hover,
session join and per-tab physics. The split replay applied a synthetic
pinch and pan after the camera settled. Native clicks on the painted split
button and pane title exercised the 30% overview fallback and returned to
Main through intermediate camera positions. The join replay dragged onto the rendered Sessions row
through GPUI events and waited for the preview before dropping on the
canvas. This does not exercise physical AppKit button state. The wgpu
join and physics cases passed three consecutive runs.

With a Chromium host, both renderers passed the removed strip and tab close tests.
The touch-controls replay clicked the selected page’s painted × and confirmed
that the page disappeared. Simulated touch then moved a surviving page
below the strip, held the width through the first timer and swapped the
first two pages on release. The next idle timer released the width. Both renderers
also passed a second-finger cancellation check with a fresh Chromium
selection update. The desktop replay closed an inactive page, preserved
the selection and cancelled the last-page close. Physical touch dragging
remains unverified.

The following macOS replays used an isolated server.

- The removed sign-in reuse test used a fixture password in
  place of a Keychain read. Sessions signed in, received a shell echo and
  returned to the original local session in the same desktop window.
  That run also covered an earlier Connect all, which opened a window per
  server. See remote-control/connect-all for the current one.
  Both cases passed three consecutive runs on macOS. SSH and verification
  codes were outside this replay.
- The removed empty-server test (now [remote-control/empty-server](../gpui/e2e/cases/remote-control/empty-server.py)) started with zero sessions.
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

| Removed window test | Observed result then |
| --- | --- |
| Tab search input | The candidate bounds matched the caret. Hangul composition, commit, undo and redo passed. |
| Scroll bar capture | The scrollbar capture replay passed. |
| Stash drop | A physics layout with nine stashed panes passed the drop replay. |
| Terminal links | The hyperlink menu closed when its pane closed and the tab stayed open. |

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

- The removed browser test passed on macOS Metal and wgpu with a
  private server and the Chromium host. The adjacent shell echoed input.
  Focus returned to Chromium for navigation, Back, Forward and tab close.
  Cancel kept the pane open and confirmation closed it. Last Session
  returned to the original shell. Agents returned on the right after
  hiding and showing the docks. The server confirmed workspace tab reorder.
  This case skips GPU stream and codec negotiation checks.
- The removed graph test passed on macOS Metal and wgpu with a
  private server. Read → Send → Read kept the waypoint. Removing it through
  the in-app menu kept the wire. Queue Inspector applied a 37-message limit,
  a five-minute deadline, an absolute deadline and a cleared deadline.
  Escape closed the inspector. Reverse drag, mute, unmute and disconnect
  passed. The replay does not exercise the native macOS menu.
- A removed colour test (no replacement) captured the Read wire at RGB
  (142, 202, 255) on macOS wgpu before and after selecting a
  third pane. The second capture also showed the new Send wire.
- An agent-shortcut replay visited the same seven panes with default
  and custom shortcuts. On macOS Metal, the remote
  monitor replay routed FocusAgent to the peer display after an interrupted
  monitor expansion. The peer took keyboard focus. The initiating window kept
  its tab and pane. OS-level activation was not asserted.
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
one window test, now [replaced](#replaced-window-tests-2026-12-23).

| Removed window test | Observed result then |
| --- | --- |
| Mod dialogs and popups | Opening the dialog cleared marked Hangul and blocked new preedit. A popup kept its child window through desktop blur. Closing the source retired the overlay. |
| Tab search input | Candidate bounds, marked Hangul, commit, undo and redo passed with injected input. |
| About focus | About opened from Servers, then restored workspace focus after reopening. |
| Terminal links | All 17 steps passed. Closing the pane dismissed its menu and kept the tab open. |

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
and a focus-preservation check, now in [tabs-and-panes/expand-pane](../gpui/e2e/cases/tabs-and-panes/expand-pane.py).
No build, test execution, launch, upload, or physical-device run was performed
in this step; compile/test verification and physical foldable acceptance remain
pending.

## Shared pane-drag edge pan (GE-04)

2026-12-18: the band, dwell and ramp moved into shared Rust
(`graffitty_scene_core::edge_pan`).
The acceptance steps are in [gestures.md](gestures.md#ge-04--free-workspace-navigation).

The shared Rust gesture tests and GPUI hold tests passed. Both mobile release targets passed Rust checks.
Physical microphone and touch acceptance remain pending.

## Hand gestures, experimental (GE-18)

2027-01-01: **GE-18 has not been run.** No camera, hand or installed-app
check was made. The app's download code installed, loaded and removed the
model from its published address. The acceptance steps are in
[gestures.md](gestures.md#ge-18--hand-gestures-experimental).

Automated checks that passed on macOS arm64, debug profile:

- Hand tracking crate: gesture rules, manifest validation, and download,
  checksum, cancel, replace and remove against a fake server.
- The two published model files installed from a local folder and loaded
  in ONNX Runtime. A blank frame gave no hands.
- GPUI unit tests for the panel, dock, palette, menu and key bindings.

On a Windows 11 PC the app builds, the camera list names its camera without
opening it, and the tracking tests load ONNX Runtime from beside the program.
In the Ubuntu 22.04 build container the app builds, links ONNX Runtime, and
passes 100 hand and camera tests. That computer has no camera.
No camera was opened on any system. The camera choice was never seen on screen.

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

No physical iPad or hardware-keyboard run is recorded. UI-04 and IN-11 on iOS
are still pending.

## `@graffitty/playwright` launch and placement

`launch()` creates a chromium pane, places it with `pane.place` (which now shows
a hidden pane), retries a not-ready page, attaches, and `close()` removes it.
The package now accepts the session server's `ipc://` endpoint (previously it
passed that string to `net.connect` and could not connect from server-backed
terminals) and loopback `tcp://`. Passed: 8 package unit tests; the real-GUI
`ts/packages/playwright/tests/e2e.py` (Node and Bun attach, Playwright Test fixture, revocation, and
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

## Android last-connection restoration (UI-12)

2026-12-20 on macOS, 41 transport and 225 client-core tests passed.
`silent_remote_wakes_an_idle_session_and_times_out` keeps a TCP connection
open without a reply. `queued_pong_after_resume_prevents_a_false_disconnect`
drains a queued reply before evaluating the deadline. Both use loopback
WebSockets with forced deadlines. The Android offline badge, elapsed timeout
and Tailscale recovery still need a device run.

## Touch to start beside an offline server (UI-09, UI-12)

**Passed on a physical SM-G780F (Android 13), 2026-12-24:**
`android-runtime/android-offline-server`, with the Android test app.

- With one saved server connected and another accepting connections without
  answering, Touch to start showed and opened the connected one.
- After a three-finger switch and a new start, the server viewed last opened.
- Not run: iPhone and iPad (the Simulator app was only built), and switching
  from the Sessions panel.

## Pressed menu rows (UI-05)

**Replay passed (macOS, state only), 2026-12-19.** A macOS release build
(`macos-wgpu`) on a private server passed a window test that is now removed.
It checked pressed state only: no pixel or physical-device evidence.
**No app case checks the pressed row now.** The Rust tests below still do.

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

The removed window test sent raw touches to the real touch `⋯` menu, so the GPUI
tap recognizer also saw them. It checked:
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

## GPUI pane drop across a concurrent change

**Replay and unit tests passed (macOS), 2026-12-19; no device pass.** A macOS
release build (`macos-wgpu`) on a private server passed all 5 cases of a window
test that is now [replaced](#replaced-window-tests-2026-12-23): plain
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

## Run the scenarios

Use the shared runner, not a second one in this directory:

```sh
uv run tests/gpui/e2e/run.py android-simulated/mouse-reporting
uv run tests/gpui/e2e/run.py android-simulated/chromium-navigation
```

See the [runner guide](../gpui/e2e/README.md) for device-backed cases. The
specifications live in `tests/gpui/e2e/specs/`. A simulated case uses the
production client, a real server and real PTY and Chromium paths. It is **not**
evidence from a physical Android keyboard, and it does not establish native
Cmd+C/Cmd+W routing, real IME behavior or lag.

Keep failed-run evidence when investigating flakiness. A later passing run does
not hide it.

## Mouse, screen reader and text boxes on mobile

2026-12-25 · nothing here ran on a physical phone or tablet.

| Scenario | Evidence |
| --- | --- |
| IN-12 on Android | `android-runtime/android-usb-mouse` passed on the emulator with a `uinput` USB mouse |
| IN-12 on iPad | Not run; the code only compiles |
| IN-13 | `android-runtime/android-screen-reader` passed on the emulator through UI Automator; TalkBack's speech and gestures are not covered |
| Native keyboard connection | `tests/android/test_android_ime.py` passed on the API 36 emulator. Its batch delete step now finishes the composition first, because Android never deletes text that is still composing |
| GE-13E, text boxes | `android-simulated/text-box-selection` passed on macOS with simulated touches |
| GE-13E, dictation draft | Unit tests only |

## Windows and Linux windows, panels and graphics startup

2026-12-25 · nothing here ran with a real mouse on a visible desktop.

| Scenario | Evidence |
| --- | --- |
| Panel windows and dragged tabs on Windows | `windows/windows-that-follow` passed on a Windows PC, on a hidden desktop with a stand-in pointer |
| Next graphics driver on Windows | `windows/graphics-fallback` passed: Direct3D crashed on purpose, then that PC's own Vulkan driver crashed, and the CPU drew |
| The same on Linux | Driven with xdotool on a private X server: openbox and mutter, 1x and 2x, monitors added and removed, Retry after every driver failed |
| Wayland | mutter nested in that X server: start, float a panel, hide it and show it |
| KDE blur | The window property is set; KDE itself was not run |

## Live sidebar resize after server restart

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

## Korean composition and Right Arrow

`android-runtime/android-swiftkey-completion` records the final zsh buffer after a physical device sends Korean text and SwiftKey’s Right Arrow. The raw ZLE buffer distinguishes accepted text from the suggestion drawn on screen.

## Mod panel clicks: press and release inside the same element

2026-12-19: `graffitty-mods` clicked only when the press and the release hit the same *deepest* element,
so pressing a button's icon and releasing in the button's margin (a finger rolling off, a pointer
nudged within the button) silently did nothing. A click now fires for every element containing both
the press and the release, children included, as in GPUI; crossing to a sibling still does not click.
Regression `render::a_click_counts_press_and_release_anywhere_inside_the_element` (fails on the old
rule). graffitty-mods suite passes. Device checks of mod panels (pane header, strips, menus) on touch
are pending.

## Checkpoints on the selected machine (UI-21)

2026-12-26, macOS, uncommitted build. Five cases passed with private servers and simulated
input: `sessions/checkpoint-viewer`, `sessions/checkpoint-restore-notice`,
`sessions/stopped-owner-restore`, `remote-control/hidden-server` and
`tabs-and-panes/pane-font-size`. They cover the new dialog: a name, chosen sessions,
the map, the keyboard, touch controls and a 420 px wide window.
`windows/restore-npm-agent` passed on a Windows PC, and
`android-runtime/android-checkpoint-dialog` on an emulator in both orientations.
Not run: a physical phone, tablet or trackpad, an SSH profile, and the numbered
UI-21 steps by hand.

2026-12-22, macOS. Two GPUI tests passed against isolated servers.
`this_computer_without_a_window_previews_and_saves_on_a_real_server`
checked that an empty preview and a refused save created no sessions.
`a_real_server_restores_its_own_capture` restored five sessions over a
loopback connection while the originals stayed open. The restored pane
kept its shell and working directory with a new ID. A request without
the local capability returned `forbidden`. These tests used no device UI.

2026-12-26, macOS. `tests/server/test_agent_checkpoint_restore.py` restored
two Antigravity stand-ins, one plain and one through `gft agent run agy` on its
shared server, and the next save kept both conversations and profiles. By hand
with `agy` 1.5.27, signed in: new conversations in `agy`, `agy --server` and
`gft agent run agy` were saved, the private server stopped, and a second one
restored them with their earlier reply on screen. A save also found 20 of 20
running clients that an older launcher had started.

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

2026-12-19: save, both resume lists and restore go to the server the selected window uses, over
its connection (`checkpoint_save`, `checkpoint_info`, `checkpoint_restore`). Server
`checkpoint_commands` tests passed 14/14 and workspace-core checkpoint tests 11/11.
`tests/server/checkpoint_server_e2e.py` passed 12/12 on Windows with two private servers and the real
`gft` CLI. Not run: the UI-21 app flow with a real remote window, or any device.

## Expand on a pane covered by an expanded tile (iPad report)

2026-12-19: a pane behind an expanded tile (two windows on one session can leave its header exposed)
showed Expand but its glass blocked the tap. Now its visible Expand moves the expansion to it; its body,
title, empty header and Close stay blocked, and the expanded tile keeps its input where it overlaps.
`expanding_a_covered_tile_moves_the_expansion_to_it` passed in workspace-core. The scratch dispatch
test for the `covered_expand_target` hit target above the glass passed 4/4: Expand acts, both pieces
around a covering strip act, Close and the body stay blocked, and the tile keeps the overlap.
No iPad device pass; whether the reported two-window case is this one still needs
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

That window test is removed. Run `uv run tests/gpui/e2e/run.py android-simulated/expand-pane`
instead: it taps Expand, then Restore, on the unfocused pane, twice.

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
a bend. A separate nine-step draw replay updated the captured trail on all
visible steps and skipped two hidden steps. This checks draw scheduling
and geometry. It does not measure the final screen pixels.

### Streamed world frame retention (UI-20)

2026-12-20, macOS wgpu. All 39 world preview tests passed.
`budget_fallback_and_resize_hold_the_last_painted_frame` checks retention
of the rendered texture, replacement by an interrupted blend, and rejection
on a format change. Physical keyboard resizing remains untested.

### Session selection during delayed input (IN-04)

On 2026-12-20 the client-core library passed 225 tests and private replay
passed 11 on macOS. A local IPC peer checked input during selection,
including a key queued behind an IME commit until the switch reply. A successful
switch drops the queued key. Rejection lets the original pane receive it
once. The five reported errors have no confirmed source client. This run
did not exercise a real reconnect or a physical keyboard.

### Desktop microphone near the top edge (UI-06)

On 2026-12-20 six shared gesture tests passed. The Mac
unit runs passed 1116 tests on wgpu and 1017 on Metal, with 5 and 6 ignored
respectively. These checks use synthetic input. Physical microphone and device checks remain open.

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

2026-12-20. Rechecking saved GPUI Flat 2D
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

## Isolated desktop link menu

On 2026-12-20 the macOS wgpu release passed a window test that is now
removed. [terminal-tools/link-menu](../gpui/e2e/cases/terminal-tools/link-menu.py) replaces it, except for closing the source pane.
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
- On macOS, the release build passed the window tests for new-pane physics,
  transfer refusal, pane drop and Sessions row hover (cancel and join) on separate
  private servers. They are now [replaced](#replaced-window-tests-2026-12-23); transfer refusal has Rust tests only. The physics case covers floating and stashed neighbours. Before the Overview fix, the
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
  release wgpu with zero hold timeouts. The rest and mid-slide phases
  each recorded six consecutive trackpad zoom steps. All 13 and 22 frames
  respectively passed the pixel checks. The marker starts on row 3 so
  the fixed-size title stays clear of it at the final 0.487× zoom.
- On macOS release wgpu, `dock_toggle_probe.py --world flat-3d
  --typing-ownership` retained the entire cyan sample and blue ink in
  every sampled gap column in all 35 first-control frames. The right pane
  was a spawned child 45 units higher, with no graph edges.
- Seven return wires to one input had distinct vertical runs in scene-core.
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
- Shared Rust passed the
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
  protocol tests passed on macOS. This does not exercise a hardware decoder.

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
- Window-to-window dragging and physical touch input still need device checks.

## Chromium close buttons, 2026-12-22

Run `uv run tests/gpui/e2e/run.py tabs-and-panes/chromium-tab-layout`. It replaces the removed
window tests that gave these results.

- The split produced 79.25 pt per Chromium tab. Below 100 pt, the inactive tab
  intentionally has no close button. The replay expands its browser pane before
  hovering and clicking the inactive ×.
- The workspace replay uses the rendered tab bounds and the dock splitter position.
  It waits for the Sessions header to settle before clicking the leading icon
  clear of the New Session button.

## Session departure on Metal, 2026-12-21

`fly_away_order.py` passed in Flat 2D and Flat 3D with the macOS release build.
The table gives the 99th percentile of the largest channel difference between
the live frame and the first captured frame, on a 0–255 scale.

| World | Status cards | Prompt |
| --- | ---: | ---: |
| Flat 2D | 1 | 2 |
| Flat 3D | 1 | 1 |

Metal draws the sampled outline behind the cards. Capturing that outline
separately lets the cards keep their normal blend mode. The blur comparison
changed 33,083 outline pixels and none of the 1,317 sampled wire pixels.
This offscreen test measures rendering only.

## Tilted Main View with a stashed graph pane, 2027-01-01

[agent-graph/tilted-wire](../gpui/e2e/cases/agent-graph/tilted-wire.py) passed on macOS wgpu offscreen. Capture scale stayed at 1 before and after connection. The wire reached all eight rightmost columns.

## Terminal rows while the view moves, 2027-01-01

The typical change in a row's spacing from one frame to the next, in device pixels:

| Where | Korean | Box lines |
| --- | ---: | ---: |
| Windows 11 PC, zoom, before | 1.00 | 1.00 |
| Windows 11 PC, zoom | 0.22 | 0.03 |
| iPhone 17 Pro simulator, zoom | 0.06 | 0.03 |
| iPhone 17 Pro simulator, tilt | 0.08 | 0.02 |
| Android emulator, zoom in Flat 2D | 0.20 | 0.07 |
| Android emulator, zoom in Flat 3D | 0.32 | 0.07 |
| Linux X11, software Vulkan, zoom, 0.0.24 | 1.00 | 1.00 |
| Linux X11, software Vulkan, zoom | 0.12 | 0.06 |

A tilt in the default Flat 3D world, 90th percentile:

| Where | Korean | Box lines |
| --- | ---: | ---: |
| macOS wgpu, offscreen | 0.03 | 0.02 |
| Windows 11 PC, before the page grid | 0.14 | 0.37 |
| Windows 11 PC | 0.02 | 0.02 |
| Linux X11, software Vulkan, before the page grid | 0.23 | 0.13 |
| Linux X11, software Vulkan | 0.11 | 0.13 |
| Android emulator, before the page grid, largest of 9 to 14 | 0.13 | 0.16 |
| Android emulator, largest of 9 | 0.08 | 0.05 |

Phone and Linux numbers come from screenshots. The Linux and Android zoom rows were taken before the 3D page filter of the same day. No physical phone and no Linux GPU was used. On Linux, 3 of 12 Korean zoom changes were still about half a pixel.

## Graph editing, 2026-12-21

Run `uv run tests/gpui/e2e/run.py agent-graph/graph agent-graph/wire-menu` for wires and their menu.
The graph case adds a waypoint with Shift and a right-drag, moves it and undoes that.
No app case now reconnects a wire around a waypoint, removes one from its menu, or
types a limit or deadline.

The removed window test passed on Metal and wgpu with
separate private servers. The replay moves a waypoint clear of the sockets,
reconnects the wire twice, and clicks Remove in the in-app waypoint menu. It
types into the separate Queue Inspector window and checks the resulting limit
and deadlines on the server. The reverse drag and mute cycle must also complete.

## Browser tab close, 2026-12-21

Run `uv run tests/gpui/e2e/run.py tabs-and-panes/chromium-tab-layout`: it closes a page with its ×.
The results below come from two removed window tests. No app case now covers the last-page
confirmation, a page tab dragged by touch, or a second finger that cancels it.

- **Tab close:** passed on macOS wgpu, also with `--plugin=flat-3d`. A native click
  on the painted × closed the inactive page, kept the selected page and cancelled
  the last-page confirmation.
- **Strip close:** passed with `--touch-controls`. The replay clicks × on a live
  page, then drags below the strip to check both timer intervals and the final
  page order. A second finger cancels the next drag and the order stays unchanged.

Physical touch remains unverified.
