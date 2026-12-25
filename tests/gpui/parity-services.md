# Services and terminal case map for GPUI

Run a case with `uv run tests/gpui/e2e/run.py SUITE/NAME`. Its video and checks
appear in `build/gpui-e2e/index.html`. See the [guide](e2e/README.md).

- **GPUI case** is the script that replays the scenario. A link is not a pass result.
- **Not covered** starts with the platforms or devices the script never ran on.

Short paths start at `frontends/gpui/src/`. Other paths start at the repository
root.

| Case | GPUI implementation | GPUI case | Not covered |
| --- | --- | --- | --- |
| integration/bistro-flight | `world_preview.rs`, `session_transition.rs` | [bistro-flight.py](e2e/cases/integration/bistro-flight.py) | Windows and Linux. |
| integration/desktop-defaults | `checkpoints/configured.rs` `configured_menu_command`, `remote_access.rs` | [desktop-defaults.py](e2e/cases/integration/desktop-defaults.py) | Windows and Linux. |
| integration/effects | `effects.rs`, `typing_pane.rs` | [effects.py](e2e/cases/integration/effects.py) | Windows and Linux. |
| integration/font-rendering | `terminal_fonts.rs` `resolve_face`, `server_fonts.rs` | [font-rendering.py](e2e/cases/integration/font-rendering.py) | Windows and Linux. |
| integration/input-routing | `commands.rs`, `pointer.rs` `accumulate_wheel` | [input-routing.py](e2e/cases/integration/input-routing.py) | Windows and Linux. |
| integration/mouse-bindings | `mouse_bindings.rs`, `pointer.rs` `run_mouse_binding` | [mouse-bindings.py](e2e/cases/integration/mouse-bindings.py) | Windows and Linux. |
| integration/mouse-selection | `selection.rs`, `pointer.rs` `route` | [mouse-selection.py](e2e/cases/integration/mouse-selection.py) | Windows and Linux. Ported from a Windows replay: Windows itself, its console and its clipboard, is not covered. macOS has no primary selection either, so that is not tested. |
| integration/native-gestures | `framing.rs` | [native-gestures.py](e2e/cases/integration/native-gestures.py) | Windows and Linux. Ported from a Windows replay: Windows and its gesture events are not covered. The pointer pan enters as the points it moves the view; the trackpad monitor that sets its speed is not covered. |
| integration/notifications | `notifications/system.rs` `finished`, `bell.rs` `ring_bell` | [notifications.py](e2e/cases/integration/notifications.py) | Windows and Linux. Ported from a Windows replay: Windows and its banners are not covered, nor is a sound. |
| integration/session-defaults | `launch.rs` `spawn_options` | [session-defaults.py](e2e/cases/integration/session-defaults.py) | Windows and Linux. |
| integration/custom-pane-mods | `mod_panel.rs` `strip_inputs`, `custom_pane_title`, `publish_pane_header_streams` | [custom-pane-mods.py](e2e/cases/integration/custom-pane-mods.py) | Windows and Linux. The wheel over a strip. |
| integration/panel-zoom | `dock.rs` `zoom_target`, `mod_panel/overlay.rs` `zoom_overlays` | [panel-zoom.py](e2e/cases/integration/panel-zoom.py) | Windows and Linux. The pane and embedded mods, which follow their pane. |
| integration/status-strips | `mod_panel.rs`, `resources.rs` | [status-strips.py](e2e/cases/integration/status-strips.py) | Windows and Linux. GPUI differs on purpose: a strip is a handle of its pane, so a click selects the pane and a drag moves it. |
| integration/tab-windows | `tab_menu.rs`, `tab_drag.rs`, `sessions_panel.rs` `return_parked_local` | [tab-windows.py](e2e/cases/integration/tab-windows.py) | Windows and Linux. |
| integration/terminal-tools | `terminal.rs` `apply_tools`, `crates/client-core/src/tools.rs` | [terminal-tools.py](e2e/cases/integration/terminal-tools.py) | Windows and Linux. Ported from a Windows replay: Windows and its clipboard are not covered. |
| integration/windows | `sessions_panel.rs` `other_windows`, `launch.rs` | [windows.py](e2e/cases/integration/windows.py) | Windows and Linux. |
| integration/workspace-controls | `resources.rs`, `messages.rs` `log_viewer`, `attachments.rs` | [workspace-controls.py](e2e/cases/integration/workspace-controls.py) | Windows and Linux. Ported from Windows replays: Windows itself and PowerShell's quotes are not covered. |
| integration/workspace-terminal | `pane_drag.rs`, `terminal.rs`, `world_preview.rs` | [workspace-terminal.py](e2e/cases/integration/workspace-terminal.py) | Windows and Linux. GPUI has no undo for a tile divider or a dropped tile: those steps are not covered. |
| agent-graph/claude | `graph/diagram.rs`, `apps/server/src/native_delivery.rs` | `crates/workspace-core/src/graph_tests.rs` `claude_hook_turns_ending_with_the_same_reply_each_notify_once` | **Not ported.** Needs a real signed-in agent. Core test only. No live Claude discovery, delivery, draft check or reconnect in GPUI. |
| agent-graph/codex-daemon | `graph/diagram.rs`, `apps/server/src/native_delivery.rs` | `apps/server/src/native_delivery.rs` `full_codex_queue_keeps_the_original_head_until_accepted` | **Not ported.** Needs a real signed-in agent. Server unit test only. No live Codex daemon with a preserved draft and reconnect in GPUI. |
| agent-graph/codex-local | `graph/diagram.rs`, `apps/server/src/native_delivery.rs` | `crates/workspace-core/src/graph_tests.rs` `codex_turns_ending_with_the_same_reply_each_notify_their_turn_completed_wire` | **Not ported.** Needs a real signed-in agent. Core test only. No live Codex session without a daemon notifying Claude in GPUI. |
| agent-graph/connected-surfaces | `pane_drag.rs`, `tab_preview.rs` `group_wires` | [connected-surfaces.py](e2e/cases/agent-graph/connected-surfaces.py) | Windows and Linux. |
| agent-graph/cross | `graph/diagram.rs`, `apps/server/src/agent_completion.rs` | `apps/server/src/agent_completion.rs` `daemon_turn_id_survives_a_superseded_tail_and_claude_retains_its_reader` | **Not ported.** Needs a real signed-in agent. Server unit test only. No real Codex and Claude replies in both directions in GPUI. |
| agent-graph/disconnect-reroutes | `graph/topology.rs`, `graph/visual_edit.rs` | [disconnect-reroutes.py](e2e/cases/agent-graph/disconnect-reroutes.py) | Windows and Linux. |
| agent-graph/graph | `graph/diagram.rs` `cut_links`, `graph/wire_menu.rs`, `graph/history.rs` | [graph.py](e2e/cases/agent-graph/graph.py) | Windows and Linux. |
| agent-graph/system-notification | `notifications/system.rs` `finished` | [system-notification.py](e2e/cases/agent-graph/system-notification.py) | Windows and Linux. Real banners and clicks on macOS, Windows and Linux need a manual check. |
| agent-graph/tab-boundary | `pane_drag.rs`, `apps/server/src/regroup.rs` | [tab-boundary.py](e2e/cases/agent-graph/tab-boundary.py) | Windows and Linux. |
| configuration/world-declared-settings | `world_settings.rs` `check`, `crates/world-core/src/settings.rs`, `crates/world-script/src/lib.rs` `apply_settings` | [world-declared-settings.py](e2e/cases/configuration/world-declared-settings.py) | Windows, Linux and mobile. |
| configuration/validated-startup-precedence | `launch.rs` `spawn_options`, `crates/client-config/src/config.rs` | [validated-startup-precedence.py](e2e/cases/configuration/validated-startup-precedence.py) | Windows and Linux. |
| remote-control/local-client | `servers.rs`, `apps/server/src/host_auth.rs` | [local-client.py](e2e/cases/remote-control/local-client.py) | Windows and Linux. |
| remote-control/local-startup | `launch.rs` `session_connection`, `servers/empty_session.rs` | [local-startup.py](e2e/cases/remote-control/local-startup.py) | Windows and Linux. |
| media-transport/local-chromium-shared-gpu | `chromium_gpu.rs`, `chromium_gpu/iosurface.rs` | [local-chromium-shared-gpu.py](e2e/cases/media-transport/local-chromium-shared-gpu.py) | Windows and Linux. |
| media-transport/local-kitty-decode-once | `graphics.rs` `refresh_visible`, `crates/terminal-core/src/images.rs` | [local-kitty-decode-once.py](e2e/cases/media-transport/local-kitty-decode-once.py) | Windows and Linux. |
| media-transport/tunneled-media-capabilities | `chromium_gpu.rs` `reject_unpainted`, `video.rs` | [tunneled-media-capabilities.py](e2e/cases/media-transport/tunneled-media-capabilities.py) | Windows and Linux. Real SSH, a second computer and a failing GPU import are not covered here. |
| terminal-protocol/clipboard-and-link-actions | `osc_clipboard.rs` `clipboard_consent_dialog`, `link_menu.rs` `choose_link` | [clipboard-and-link-actions.py](e2e/cases/terminal-protocol/clipboard-and-link-actions.py) | Windows and Linux. Ported from a Windows replay: Windows and its clipboard are not covered. |
| terminal-protocol/rich-clipboard | `osc_clipboard.rs` `next_chunk`, `crates/platform/src/clipboard.rs` | [rich-clipboard.py](e2e/cases/terminal-protocol/rich-clipboard.py) | Windows and Linux. Ported from a Windows replay: Windows and its clipboard are not covered. |
| terminal-protocol/pointer-shapes | `link_hover.rs` `cursor_style`, `fork/gpui-macos/src/drawn_cursors.rs` | [pointer-shapes.py](e2e/cases/terminal-protocol/pointer-shapes.py) | Windows and Linux. How the system draws each pointer. |
| terminal-tools/configured-select-and-links | `terminal.rs` `paint_quick_select`, `link_menu.rs` `patterns` | [configured-select-and-links.py](e2e/cases/terminal-tools/configured-select-and-links.py) | Windows and Linux. |
| terminal-appearance/palette-opacity-cursor | `terminal.rs` `apply_theme`, `backdrop.rs` | [palette-opacity-cursor.py](e2e/cases/terminal-appearance/palette-opacity-cursor.py) | Windows and Linux. |
| terminal-appearance/dialog-colors | `rename/settings_form.rs` `read_appearance`, `rename/color_picker.rs` `pick_from_screen` | [dialog-colors.py](e2e/cases/terminal-appearance/dialog-colors.py) | Windows and Linux. The system's own screen picker. |
| terminal-appearance/selection-cursor-details | `terminal.rs` `outline_offsets`, `selection.rs` `highlight` | [selection-cursor-details.py](e2e/cases/terminal-appearance/selection-cursor-details.py) | Windows and Linux. |
| chromium/embedded-input | `browser_input.rs`, `pointer.rs` `begin_right_press` | [embedded-input.py](e2e/cases/chromium/embedded-input.py) | Windows and Linux. |
