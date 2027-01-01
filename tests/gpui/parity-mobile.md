# GPUI mobile parity map

Run a case with `uv run tests/gpui/e2e/run.py SUITE/NAME`. Its video and checks
appear in `build/gpui-e2e/index.html`. See the [guide](e2e/README.md).

- **GPUI case** is the script that replays the scenario. A link is not a pass result.
- **Not covered** starts with the platforms or devices the script never ran on.

Emulators and simulated touch do not count as physical-device passes.

<details>
<summary>Path prefixes</summary>

| Prefix | Folder |
| --- | --- |
| none | `frontends/gpui/src/` |
| `client-core/` | `crates/client-core/src/` |
| `scene-core/` | `crates/scene-core/src/` |
| `gpui-mobile/` | `fork/gpui-mobile/src/` |
| `android/` | `frontends/gpui/android/src/com/graffitty/gpui/` |
| `tests/` | `tests/` |

</details>

Record results in [E2E coverage](../e2e/coverage.md) after running a case.

## Android runtime (69 cases)

These run the test APK on an Android emulator.

| Case | GPUI implementation | GPUI case | Not covered |
| --- | --- | --- | --- |
| android-runtime/android-agent-attention | `attention.rs`<br>`agent_sounds.rs` | [android-agent-attention.py](e2e/cases/android-runtime/android-agent-attention.py) | A physical phone. That a person can hear the sound. The emulator has no audio device, so the case reads Android's own list of players instead. |
| android-runtime/android-agent-receipts | `attention.rs`<br>`client-core/agent_attention.rs` | [android-agent-receipts.py](e2e/cases/android-runtime/android-agent-receipts.py) | A physical phone. A receipt that arrives late or is lost with the connection, which the app's unit tests cover. |
| android-runtime/android-agent-title-stream | `title.rs`<br>`tab_bar.rs` | [android-agent-title-stream.py](e2e/cases/android-runtime/android-agent-title-stream.py) | A physical phone. A phone's own speed. The times hold for this emulator only. |
| android-runtime/android-apk-runtime | `android/GraffittyActivity.java`<br>`framing.rs` | [android-apk-runtime.py](e2e/cases/android-runtime/android-apk-runtime.py) | A physical phone. A physical phone, and icons as pictures (they are only on the screenshots). |
| android-runtime/android-auth-recovery | `servers.rs`<br>`vault.rs` | [android-auth-recovery.py](e2e/cases/android-runtime/android-auth-recovery.py) | A physical phone. |
| android-runtime/android-bracketed-paste | `attachments.rs` | [android-bracketed-paste.py](e2e/cases/android-runtime/android-bracketed-paste.py) | A physical phone. Pasting an image or dropped files, with their checksums. The test connection's clipboard holds text only. |
| android-runtime/android-chromium-backend | `browser.rs`<br>`browser_tabs.rs` | [android-chromium-backend.py](e2e/cases/android-runtime/android-chromium-backend.py) | A physical phone. Servers on Windows and Linux, and the choice of video codec. |
| android-runtime/android-chromium-clipboard | `browser/clipboard.rs` | [android-chromium-clipboard.py](e2e/cases/android-runtime/android-chromium-clipboard.py) | A physical phone. Pictures and formatted text, a page's own clipboard code, and files. |
| android-runtime/android-chromium-crash-recovery | `browser/failure.rs`<br>`notifications/app.rs` | [android-chromium-crash-recovery.py](e2e/cases/android-runtime/android-chromium-crash-recovery.py) | A physical phone. A narrow pane, where the message wraps, and servers on Windows and Linux. |
| android-runtime/android-chromium-find | `browser_find.rs` | [android-chromium-find.py](e2e/cases/android-runtime/android-chromium-find.py) | A physical phone. Korean in the find box, and Chrome's own find bar in a native window. |
| android-runtime/android-chromium-hardware-backend | `video.rs`<br>`chromium_gpu.rs` | [android-chromium-hardware-backend.py](e2e/cases/android-runtime/android-chromium-hardware-backend.py) | A physical phone. 30 pictures a second, which needs a phone's decoder, Alloy as a second browser kind, a direct network route, and a Windows server. |
| android-runtime/android-chromium-multi-stream | `video.rs`<br>`browser/stream_pause.rs` | [android-chromium-multi-stream.py](e2e/cases/android-runtime/android-chromium-multi-stream.py) | A physical phone. A real phone's frame times (no pause over 250 ms), and the bit rate. |
| android-runtime/android-chromium-navigation | `browser.rs`<br>`browser_input.rs` | [android-chromium-navigation.py](e2e/cases/android-runtime/android-chromium-navigation.py) | A physical phone. Which decoder a real phone uses. |
| android-runtime/android-chromium-resume | `video.rs`<br>`main.rs` | [android-chromium-resume.py](e2e/cases/android-runtime/android-chromium-resume.py) | A physical phone. A phone maker's video decoder. This is the emulator's. |
| android-runtime/android-chromium-scroll-stability | `browser.rs` | [android-chromium-scroll-stability.py](e2e/cases/android-runtime/android-chromium-scroll-stability.py) | A physical phone. A trackpad, and black strips that show only while the page moves. |
| android-runtime/android-chromium-touch | `browser.rs`<br>`direct_touch.rs` | [android-chromium-touch.py](e2e/cases/android-runtime/android-chromium-touch.py) | A physical phone. A physical touch screen. |
| android-runtime/android-chromium-url | `browser.rs`<br>`address_field.rs` | [android-chromium-url.py](e2e/cases/android-runtime/android-chromium-url.py) | A physical phone. A slow network. |
| android-runtime/android-client-controls | `main_menu.rs`<br>`touch.rs`<br>`dock.rs` | [android-client-controls.py](e2e/cases/android-runtime/android-client-controls.py) | A physical phone. A Windows or Linux server, and the bottom row with the keyboard open (android-main-area-keyboard covers that). |
| android-runtime/android-close-nearest | `pane_close.rs`<br>`close.rs` | [android-close-nearest.py](e2e/cases/android-runtime/android-close-nearest.py) | A physical phone. |
| android-runtime/android-connections-scroll | `servers.rs`<br>`sessions_panel.rs` | [android-connections-scroll.py](e2e/cases/android-runtime/android-connections-scroll.py) | A physical phone. A foldable's two widths. Turning the phone stands in for them. |
| android-runtime/android-device-stress | `main.rs`<br>`terminal_cache.rs`<br>`tests/gpui/android_memory_trim.py` | [android-device-stress.py](e2e/cases/android-runtime/android-device-stress.py) | A physical phone. What only a real phone shows, such as its GPU driver, heat, folding, low memory, touch hardware and the maker's own keyboard. |
| android-runtime/android-direct-touch | `direct_touch.rs`<br>`scene-core/touch.rs` | [android-direct-touch.py](e2e/cases/android-runtime/android-direct-touch.py) | A physical phone. Cursor shapes after a lost connection. Android's own keyboard is in android-gestures. |
| android-runtime/android-dock-camera | `framing.rs`<br>`scene-core/typing_camera.rs` | [android-dock-camera.py](e2e/cases/android-runtime/android-dock-camera.py) | A physical phone. The same with the keyboard open or the phone sideways, and a foldable. |
| android-runtime/android-entry-smoke | `android/GraffittyActivity.java`<br>`mobile_import.rs` | [android-entry-smoke.py](e2e/cases/android-runtime/android-entry-smoke.py) | A physical phone. |
| android-runtime/android-filetree-layout | `filetree.rs`<br>`commands.rs` | [android-filetree-layout.py](e2e/cases/android-runtime/android-filetree-layout.py) | A physical phone. The file's text on screen. The filetree takes four fifths of a phone's width, which leaves the file 4 columns, and Neovim draws nothing useful below 12. Neovim itself is asked which file it shows. |
| android-runtime/android-fit-restore | `framing.rs`<br>`fit_reflow.rs` | [android-fit-restore.py](e2e/cases/android-runtime/android-fit-restore.py) | A physical phone. |
| android-runtime/android-fractional-scroll | `terminal.rs`<br>`client-core/mirror.rs` | [android-fractional-scroll.py](e2e/cases/android-runtime/android-fractional-scroll.py) | A physical phone. A program that reads the wheel itself, which scrolls in whole steps. |
| android-runtime/android-gestures | `direct_touch.rs`<br>`scene-core/touch.rs` | [android-gestures.py](e2e/cases/android-runtime/android-gestures.py) | A physical phone. |
| android-runtime/android-graph-editing | `graph/diagram.rs`<br>`graph/wire_menu.rs` | [android-graph-editing.py](e2e/cases/android-runtime/android-graph-editing.py) | A physical phone. |
| android-runtime/android-images | `graphics.rs`<br>`client-core/images.rs` | [android-images.py](e2e/cases/android-runtime/android-images.py) | A physical phone. |
| android-runtime/android-ime-resume | `ime.rs`<br>`mobile/keyboard_editor.rs`<br>`gpui-mobile/android/graffitty.rs` | [android-ime-resume.py](e2e/cases/android-runtime/android-ime-resume.py) | A physical phone. Samsung Keyboard and SwiftKey, which the emulator does not have. |
| android-runtime/android-ime | `ime.rs`<br>`mobile/keyboard_editor.rs`<br>`android/GraffittyActivity.java` | [android-ime.py](e2e/cases/android-runtime/android-ime.py) | A physical phone. Keyboards of phone makers. |
| android-runtime/android-keystore | `vault.rs`<br>`gpui-mobile/android/platform.rs` | [android-keystore.py](e2e/cases/android-runtime/android-keystore.py) | A physical phone. Hardware-backed keys and other makers' Keystores, which need their phones. |
| android-runtime/android-lifecycle | `main.rs` | [android-lifecycle.py](e2e/cases/android-runtime/android-lifecycle.py) | A physical phone. A VPN route, and Android ending the app for lack of memory. |
| android-runtime/android-list-docking | `dock.rs`<br>`sessions_panel.rs` | [android-list-docking.py](e2e/cases/android-runtime/android-list-docking.py) | A physical phone. A 1.5x interface scale, selecting and copying a readout, a lost connection's effect on the panels, and changing the status line's height, which is fixed here. |
| android-runtime/android-main-area-keyboard | `framing.rs`<br>`fit_reflow.rs`<br>`scene-core/main_follow.rs` | [android-main-area-keyboard.py](e2e/cases/android-runtime/android-main-area-keyboard.py) | A physical phone. Overview itself. A view moved by hand stands in for it, and it must keep the shared area too. |
| android-runtime/android-messages-copy | `messages.rs`<br>`selectable.rs` | [android-messages-copy.py](e2e/cases/android-runtime/android-messages-copy.py) | A physical phone. Translated titles. |
| android-runtime/android-mouse-reporting | `direct_touch.rs`<br>`client-core/input.rs` | [android-mouse-reporting.py](e2e/cases/android-runtime/android-mouse-reporting.py) | A physical phone. |
| android-runtime/android-multiserver | `servers.rs`<br>`client-core/remote_state.rs` | [android-multiserver.py](e2e/cases/android-runtime/android-multiserver.py) | A physical phone. That a closed browser's process ends, which the server suites cover; and several sessions on one server. |
| android-runtime/android-native-input | `android/FormField.java`<br>`servers.rs` | [android-native-input.py](e2e/cases/android-runtime/android-native-input.py) | A physical phone. Keyboards of phone makers. |
| android-runtime/android-native-shortcuts | `mobile/keyboard_editor.rs`<br>`gpui-mobile/android/graffitty.rs` | [android-native-shortcuts.py](e2e/cases/android-runtime/android-native-shortcuts.py) | A physical phone. Keyboards of phone makers. |
| android-runtime/android-pan-clipping | `terminal.rs`<br>`framing.rs` | [android-pan-clipping.py](e2e/cases/android-runtime/android-pan-clipping.py) | A physical phone. The same cells during a pinch; only a pan is sampled. |
| android-runtime/android-pane-controls | `pane_header.rs` | [android-pane-controls.py](e2e/cases/android-runtime/android-pane-controls.py) | A physical phone. |
| android-runtime/android-pane-resize | `commands.rs`<br>`client-core/mirror.rs` | [android-pane-resize.py](e2e/cases/android-runtime/android-pane-resize.py) | A physical phone. |
| android-runtime/android-pane-tab-transfer | `pane_drag.rs`<br>`pane_drag/tab_join.rs` | [android-pane-tab-transfer.py](e2e/cases/android-runtime/android-pane-tab-transfer.py) | A physical phone. |
| android-runtime/android-per-tab-tiling | `view_state.rs`<br>`frontend.rs` | [android-per-tab-tiling.py](e2e/cases/android-runtime/android-per-tab-tiling.py) | A physical phone. |
| android-runtime/android-prefix-shortcuts | `commands.rs`<br>`client-core/command_line.rs` | [android-prefix-shortcuts.py](e2e/cases/android-runtime/android-prefix-shortcuts.py) | A physical phone. |
| android-runtime/android-remote-notifications | `notifications/system.rs` | [android-remote-notifications.py](e2e/cases/android-runtime/android-remote-notifications.py) | A physical phone. |
| android-runtime/android-remote-state | `client-core/remote_state.rs`<br>`client-core/client.rs` | [android-remote-state.py](e2e/cases/android-runtime/android-remote-state.py) | A physical phone. A limit for typing times. They are printed, not judged: an emulator on a shared Mac says nothing about a phone's speed. |
| android-runtime/android-retained-transitions | `tab_transition.rs`<br>`terminal_cache.rs` | [android-retained-transitions.py](e2e/cases/android-runtime/android-retained-transitions.py) | A physical phone. That the memory of the closed terminal and of the 3D world is given back, which the app does not tell. |
| android-runtime/android-row-continuity | `terminal.rs`<br>`client-core/mirror.rs` | [android-row-continuity.py](e2e/cases/android-runtime/android-row-continuity.py) | A physical phone. |
| android-runtime/android-scene-retention | `client-core/mirror.rs`<br>`client-core/tools.rs` | [android-scene-retention.py](e2e/cases/android-runtime/android-scene-retention.py) | A physical phone. |
| android-runtime/android-scrollback-search | `client-core/tools.rs` | [android-scrollback-search.py](e2e/cases/android-runtime/android-scrollback-search.py) | A physical phone. |
| android-runtime/android-selection-copy | `touch_selection.rs`<br>`direct_touch.rs` | [android-selection-copy.py](e2e/cases/android-runtime/android-selection-copy.py) | A physical phone. |
| android-runtime/android-server-switch | `background_servers.rs`<br>`messages.rs`<br>`dock.rs` | [android-server-switch.py](e2e/cases/android-runtime/android-server-switch.py) | A physical phone. The swipe itself, which `android-multiserver` covers. |
| android-runtime/android-sidebar-pinch | `direct_touch.rs`<br>`scene-core/touch.rs` | [android-sidebar-pinch.py](e2e/cases/android-runtime/android-sidebar-pinch.py) | A physical phone. Which touch events the list is sent. A person sees their result instead: the list scrolls, or a session opens, or neither. |
| android-runtime/android-swiftkey-completion | `touch.rs`<br>`mobile/keyboard_editor.rs` | [android-swiftkey-completion.py](e2e/cases/android-runtime/android-swiftkey-completion.py) | A physical phone. SwiftKey itself, which the emulator does not have and which sends its text in another way. That needs a phone with SwiftKey. |
| android-runtime/android-system-ui | `gpui-mobile/android/window.rs`<br>`android/GraffittyActivity.java` | [android-system-ui.py](e2e/cases/android-runtime/android-system-ui.py) | A physical phone. A VPN app such as Tailscale, and display cutouts, which the emulator has not. |
| android-runtime/android-tab-reorder | `tab_bar.rs`<br>`tab_touch.rs` | [android-tab-reorder.py](e2e/cases/android-runtime/android-tab-reorder.py) | A physical phone. |
| android-runtime/android-tab-titles | `title.rs`<br>`tab_bar.rs` | [android-tab-titles.py](e2e/cases/android-runtime/android-tab-titles.py) | A physical phone. |
| android-runtime/android-terminal-throughput | `terminal_cache.rs`<br>`terminal_bench.rs` | [android-terminal-throughput.py](e2e/cases/android-runtime/android-terminal-throughput.py) | A physical phone. A real phone's limits of 50 ms for 95% of its frames and of half a second for any pause. An emulator on a shared Mac is slower, so its times are printed and only a pause of two seconds fails. |
| android-runtime/android-text-size | `touch.rs`<br>`browser.rs` | [android-text-size.py](e2e/cases/android-runtime/android-text-size.py) | A physical phone. Keyboards of phone makers; this one is Gboard. |
| android-runtime/android-tiling-layout | `framing.rs`<br>`pane_drag.rs` | [android-tiling-layout.py](e2e/cases/android-runtime/android-tiling-layout.py) | A physical phone. |
| android-runtime/android-touch-menus | `context_menu.rs`<br>`main_menu.rs` | [android-touch-menus.py](e2e/cases/android-runtime/android-touch-menus.py) | A physical phone. Disabled rows, 1.5x scaling, extra fingers, long translated labels, rotation and folding phones; and how smooth it feels to a hand. |
| android-runtime/android-touch-ui | `touch.rs`<br>`main_menu.rs`<br>`messages.rs` | [android-touch-ui.py](e2e/cases/android-runtime/android-touch-ui.py) | A physical phone. Recording with the microphone, which has no sound source here and would use a speech account; the case only checks that a tap asks Android's permission. |
| android-runtime/android-typing-effects | `effects.rs`<br>`typing_pane.rs` | [android-typing-effects.py](e2e/cases/android-runtime/android-typing-effects.py) | A physical phone. |
| android-runtime/android-usability-regressions | `terminal.rs`<br>`resources.rs`<br>`client-core/remote_state.rs` | [android-usability-regressions.py](e2e/cases/android-runtime/android-usability-regressions.py) | A physical phone. Keyboards of phone makers; this one is Gboard. |
| android-runtime/android-view-per-tab | `view_state.rs` | [android-view-per-tab.py](e2e/cases/android-runtime/android-view-per-tab.py) | A physical phone. |
| android-runtime/android-visual-preferences | `effects.rs`<br>`terminal_fonts.rs` | [android-visual-preferences.py](e2e/cases/android-runtime/android-visual-preferences.py) | A physical phone. How each trail looks; the case checks the choice and that text still arrives. |
| android-runtime/android-working-directory | `commands.rs` | [android-working-directory.py](e2e/cases/android-runtime/android-working-directory.py) | A physical phone. |

## Simulated Android (33 cases)

These run the Mac test app with touch controls on.

| Case | GPUI implementation | GPUI case | Not covered |
| --- | --- | --- | --- |
| android-simulated/android-client | `touch.rs`<br>`client-core/remote_state.rs` | [android-client.py](e2e/cases/android-simulated/android-client.py) | Touch hardware. |
| android-simulated/android-ui | `touch.rs`<br>`messages.rs` | [android-ui.py](e2e/cases/android-simulated/android-ui.py) | Touch hardware. |
| android-simulated/auth-recovery | `servers.rs`<br>`vault.rs` | [auth-recovery.py](e2e/cases/android-simulated/auth-recovery.py) | Touch hardware. |
| android-simulated/bracketed-paste | `attachments.rs` | [bracketed-paste.py](e2e/cases/android-simulated/bracketed-paste.py) | Touch hardware. |
| android-simulated/chromium-navigation | `browser.rs`<br>`browser_input.rs` | [chromium-navigation.py](e2e/cases/android-simulated/chromium-navigation.py) | Touch hardware. |
| android-simulated/client-controls | `main_menu.rs`<br>`touch.rs`<br>`dock.rs` | [client-controls.py](e2e/cases/android-simulated/client-controls.py) | Touch hardware. |
| android-simulated/close-nearest | `pane_close.rs`<br>`close.rs` | [close-nearest.py](e2e/cases/android-simulated/close-nearest.py) | Touch hardware. |
| android-simulated/connections-scroll | `servers.rs`<br>`sessions_panel.rs` | [connections-scroll.py](e2e/cases/android-simulated/connections-scroll.py) | Touch hardware. |
| android-simulated/direct-touch | `direct_touch.rs`<br>`scene-core/touch.rs` | [direct-touch.py](e2e/cases/android-simulated/direct-touch.py) | Touch hardware. |
| android-simulated/fit-restore | `framing.rs`<br>`fit_reflow.rs` | [fit-restore.py](e2e/cases/android-simulated/fit-restore.py) | Touch hardware. |
| android-simulated/fractional-scroll | `terminal.rs`<br>`client-core/mirror.rs` | [fractional-scroll.py](e2e/cases/android-simulated/fractional-scroll.py) | Touch hardware. |
| android-simulated/graph-editing | `graph/diagram.rs`<br>`graph/wire_menu.rs` | [graph-editing.py](e2e/cases/android-simulated/graph-editing.py) | Touch hardware. |
| android-simulated/main-area-keyboard | `framing.rs`<br>`fit_reflow.rs`<br>`scene-core/main_follow.rs` | [main-area-keyboard.py](e2e/cases/android-simulated/main-area-keyboard.py) | Touch hardware. |
| android-simulated/messages-copy | `messages.rs`<br>`selectable.rs` | [messages-copy.py](e2e/cases/android-simulated/messages-copy.py) | Touch hardware. |
| android-simulated/mouse-reporting | `direct_touch.rs`<br>`client-core/input.rs` | [mouse-reporting.py](e2e/cases/android-simulated/mouse-reporting.py) | Touch hardware. |
| android-simulated/pan-clipping | `terminal.rs`<br>`framing.rs` | [pan-clipping.py](e2e/cases/android-simulated/pan-clipping.py) | Touch hardware. |
| android-simulated/pane-controls | `pane_header.rs` | [pane-controls.py](e2e/cases/android-simulated/pane-controls.py) | Touch hardware. |
| android-simulated/pane-resize | `commands.rs`<br>`client-core/mirror.rs` | [pane-resize.py](e2e/cases/android-simulated/pane-resize.py) | Touch hardware. |
| android-simulated/pane-tab-transfer | `pane_drag.rs`<br>`pane_drag/tab_join.rs` | [pane-tab-transfer.py](e2e/cases/android-simulated/pane-tab-transfer.py) | Touch hardware. |
| android-simulated/per-tab-tiling | `view_state.rs`<br>`frontend.rs` | [per-tab-tiling.py](e2e/cases/android-simulated/per-tab-tiling.py) | Touch hardware. |
| android-simulated/prefix-shortcuts | `commands.rs`<br>`client-core/command_line.rs` | [prefix-shortcuts.py](e2e/cases/android-simulated/prefix-shortcuts.py) | Touch hardware. |
| android-simulated/row-continuity | `terminal.rs`<br>`client-core/mirror.rs` | [row-continuity.py](e2e/cases/android-simulated/row-continuity.py) | Touch hardware. |
| android-simulated/scrollback-search | `client-core/tools.rs` | [scrollback-search.py](e2e/cases/android-simulated/scrollback-search.py) | Touch hardware. |
| android-simulated/scrollbar-interactions | `scroll_bar.rs` | [scrollbar-interactions.py](e2e/cases/android-simulated/scrollbar-interactions.py) | Touch hardware. |
| android-simulated/selection-copy | `touch_selection.rs`<br>`direct_touch.rs` | [selection-copy.py](e2e/cases/android-simulated/selection-copy.py) | Touch hardware. |
| android-simulated/tab-close-touch | `tab_motion.rs`<br>`tab_touch.rs` | [tab-close-touch.py](e2e/cases/android-simulated/tab-close-touch.py) | Touch hardware. |
| android-simulated/tab-reorder | `tab_bar.rs`<br>`tab_touch.rs` | [tab-reorder.py](e2e/cases/android-simulated/tab-reorder.py) | Touch hardware. |
| android-simulated/tab-titles | `title.rs`<br>`tab_bar.rs` | [tab-titles.py](e2e/cases/android-simulated/tab-titles.py) | Touch hardware. |
| android-simulated/tiling-layout | `framing.rs`<br>`pane_drag.rs` | [tiling-layout.py](e2e/cases/android-simulated/tiling-layout.py) | Touch hardware. |
| android-simulated/usability-regressions | `terminal.rs`<br>`resources.rs`<br>`client-core/remote_state.rs` | [usability-regressions.py](e2e/cases/android-simulated/usability-regressions.py) | Touch hardware. |
| android-simulated/view-per-tab | `view_state.rs` | [view-per-tab.py](e2e/cases/android-simulated/view-per-tab.py) | Touch hardware. |
| android-simulated/visual-preferences | `effects.rs`<br>`terminal_fonts.rs` | [visual-preferences.py](e2e/cases/android-simulated/visual-preferences.py) | Touch hardware. |
| android-simulated/working-directory | `commands.rs` | [working-directory.py](e2e/cases/android-simulated/working-directory.py) | Touch hardware. |
