# Desktop case map for GPUI

Run a case with `uv run tests/gpui/e2e/run.py SUITE/NAME`. Its video and checks
appear in `build/gpui-e2e/index.html`. See the [guide](e2e/README.md).
Run `windows/` cases on a Windows PC with `uv run tests/gpui/e2e/windows.py HOST NAME`.

- **GPUI case** is the script that replays the scenario. A link is not a pass result.
- **Not covered** starts with the platforms or devices the script never ran on.

Short paths start at `frontends/gpui/src/`. Other paths start at the repository root.

| Case | GPUI implementation | GPUI case | Not covered |
| --- | --- | --- | --- |
| tabs-and-panes/chromium-tab-layout | `browser_tabs.rs` `observe`, `tab_transition.rs` | [chromium-tab-layout.py](e2e/cases/tabs-and-panes/chromium-tab-layout.py) | Windows and Linux. |
| tabs-and-panes/close-nearest-pane | `pane_close.rs` `nearest_survivor`, `pane_close.rs` `pan_after_close` | [close-nearest-pane.py](e2e/cases/tabs-and-panes/close-nearest-pane.py) | Windows and Linux. |
| tabs-and-panes/command-line | `palette.rs` `command_rows`, `crates/client-core/src/command_line.rs` | [command-line.py](e2e/cases/tabs-and-panes/command-line.py) | Windows and Linux. |
| tabs-and-panes/dialog-scaling | `rename/chrome.rs` `button_face_scaled` | [dialog-scaling.py](e2e/cases/tabs-and-panes/dialog-scaling.py) | Windows and Linux. |
| tabs-and-panes/fit-to-pane | `framing.rs` `fit_view`, `framing.rs` `frame_target` | [fit-to-pane.py](e2e/cases/tabs-and-panes/fit-to-pane.py) | Windows and Linux. |
| tabs-and-panes/main-area-tiling | `pane_drag.rs` `divider_hit`, `crates/workspace-core/src/tiling.rs` `resize_with_minima` | [main-area-tiling.py](e2e/cases/tabs-and-panes/main-area-tiling.py) | Windows and Linux. |
| tabs-and-panes/main-view-magnet | `crates/scene-core/src/main_detent.rs`, `framing.rs` | [main-view-magnet.py](e2e/cases/tabs-and-panes/main-view-magnet.py) | Windows and Linux. |
| tabs-and-panes/main-view-pane-close | `pane_close.rs` `finish_pane_close`, `framing.rs` | [main-view-pane-close.py](e2e/cases/tabs-and-panes/main-view-pane-close.py) | Windows and Linux. |
| tabs-and-panes/messages-copy | `messages.rs` `copy_messages`, `selectable.rs` `copy_selectable` | [messages-copy.py](e2e/cases/tabs-and-panes/messages-copy.py) | Windows and Linux. |
| tabs-and-panes/new-terminal-window | `pane_header.rs`, `commands.rs` `NewPaneRight` | [new-terminal-window.py](e2e/cases/tabs-and-panes/new-terminal-window.py) | Windows and Linux. |
| tabs-and-panes/pane-add-controls | `pane_header.rs`, `pane_settle.rs` `reconcile` | [pane-add-controls.py](e2e/cases/tabs-and-panes/pane-add-controls.py) | Windows and Linux. |
| tabs-and-panes/pane-edge-resize | `pane_drag.rs` `resize_bands`, `pane_drag.rs` `divider_hit` | [pane-edge-resize.py](e2e/cases/tabs-and-panes/pane-edge-resize.py) | Windows and Linux. |
| tabs-and-panes/pane-font-size | `commands.rs` `IncreaseFontSize` | [pane-font-size.py](e2e/cases/tabs-and-panes/pane-font-size.py) | Windows and Linux. |
| tabs-and-panes/pane-header-reachable | `pane_drag.rs` `reachable_x` | [pane-header-reachable.py](e2e/cases/tabs-and-panes/pane-header-reachable.py) | Windows and Linux. |
| tabs-and-panes/pane-hover-move | `pane_drag.rs` `track_tab_hover`, `pane_drag.rs` `transfer_request` | [pane-hover-move.py](e2e/cases/tabs-and-panes/pane-hover-move.py) | Windows and Linux. |
| tabs-and-panes/pane-icon-directions | `pane_header.rs` `NewPaneLeft` | [pane-icon-directions.py](e2e/cases/tabs-and-panes/pane-icon-directions.py) | Windows and Linux. |
| tabs-and-panes/pane-repulsion | `pane_settle.rs` `advance_pane_settle`, `crates/scene-core/src/pane_physics.rs` | [pane-repulsion.py](e2e/cases/tabs-and-panes/pane-repulsion.py) | Windows and Linux. |
| tabs-and-panes/pane-to-new-tab | `pane_drag.rs` `drop_pane_as_tab` | [pane-to-new-tab.py](e2e/cases/tabs-and-panes/pane-to-new-tab.py) | Windows and Linux. |
| tabs-and-panes/pane-working-directory | `commands.rs` `NewPaneRight`, `apps/server/src/spawn.rs` | [pane-working-directory.py](e2e/cases/tabs-and-panes/pane-working-directory.py) | Windows and Linux. |
| tabs-and-panes/per-tab-tiling | `commands.rs` `ToggleTiling`, `crates/workspace-core/src/state.rs` | [per-tab-tiling.py](e2e/cases/tabs-and-panes/per-tab-tiling.py) | Windows and Linux. |
| tabs-and-panes/prefix-shortcuts | `commands.rs` `TogglePrefix` | [prefix-shortcuts.py](e2e/cases/tabs-and-panes/prefix-shortcuts.py) | Windows and Linux. |
| tabs-and-panes/remote-access-startup | `remote_access.rs`, `apps/server/src/host_auth.rs` | [remote-access-startup.py](e2e/cases/tabs-and-panes/remote-access-startup.py) | Windows and Linux. |
| tabs-and-panes/remote-access | `remote_access.rs`, `apps/server/src/host_auth.rs` | [remote-access.py](e2e/cases/tabs-and-panes/remote-access.py) | Windows and Linux. |
| tabs-and-panes/shift-drag-selection | `pointer.rs`, `crates/terminal-core/src/selection_extend.rs` | [shift-drag-selection.py](e2e/cases/tabs-and-panes/shift-drag-selection.py) | Windows and Linux. |
| tabs-and-panes/single-tab-window-drag | `tab_bar.rs`, `pane_drag/window_drop.rs` | [single-tab-window-drag.py](e2e/cases/tabs-and-panes/single-tab-window-drag.py) | Windows and Linux. |
| tabs-and-panes/tab-bar-gap-drag | `window_frame.rs` | [tab-bar-gap-drag.py](e2e/cases/tabs-and-panes/tab-bar-gap-drag.py) | Windows and Linux. |
| tabs-and-panes/stash-navigation | `pane_drag.rs` `pan_move`, `framing.rs` `pan_by` | [stash-navigation.py](e2e/cases/tabs-and-panes/stash-navigation.py) | Windows and Linux. |
| tabs-and-panes/stash-outside-main-area | `pane_drag.rs`, `crates/workspace-core/src/tiling.rs` | [stash-outside-main-area.py](e2e/cases/tabs-and-panes/stash-outside-main-area.py) | Windows and Linux. |
| tabs-and-panes/status-strip-events | `mod_panel.rs` `pane_strips`, `resources.rs` | [status-strip-events.py](e2e/cases/tabs-and-panes/status-strip-events.py) | Windows and Linux. |
| tabs-and-panes/tab-hover-merge | `pane_drag/tab_join.rs`, `pane_drag/window_drop.rs` `join_plan` | [tab-hover-merge.py](e2e/cases/tabs-and-panes/tab-hover-merge.py) | Windows and Linux. |
| tabs-and-panes/tab-move-world-place | `tab_families.rs` `reorder_families`, `crates/world-core/src/slots.rs` | [tab-move-world-place.py](e2e/cases/tabs-and-panes/tab-move-world-place.py) | Windows and Linux. |
| tabs-and-panes/tab-new-window | `placement.rs` `detach_released_tab`, `tab_bar/live_tear.rs` | [tab-new-window.py](e2e/cases/tabs-and-panes/tab-new-window.py) | Windows and Linux. |
| tabs-and-panes/tab-overflow | `crates/world-core/src/slots.rs`, `crates/scene-core/src/tab_strip.rs` | [tab-overflow.py](e2e/cases/tabs-and-panes/tab-overflow.py) | Windows and Linux. |
| tabs-and-panes/tab-reorder | `tab_bar.rs`, `tab_motion.rs` `finish_drag` | [tab-reorder.py](e2e/cases/tabs-and-panes/tab-reorder.py) | Windows and Linux. |
| tabs-and-panes/tab-strip-layout | `tab_motion.rs` `observe`, `crates/scene-core/src/tab_strip.rs` | [tab-strip-layout.py](e2e/cases/tabs-and-panes/tab-strip-layout.py) | Windows and Linux. |
| tabs-and-panes/tab-titles | `rename.rs`, `apps/server/src/titles.rs` | [tab-titles.py](e2e/cases/tabs-and-panes/tab-titles.py) | Windows and Linux. |
| tabs-and-panes/tiling-cli | `frontend.rs`, `apps/server/src/tiling_api.rs` | [tiling-cli.py](e2e/cases/tabs-and-panes/tiling-cli.py) | Windows and Linux. |
| tabs-and-panes/tiling-drag-preview | `pane_drag.rs` `drop_preview_from_plan`, `pane_drag/window_drop.rs` `join_plan` | [tiling-drag-preview.py](e2e/cases/tabs-and-panes/tiling-drag-preview.py) | Windows and Linux. |
| tabs-and-panes/title-double-click | `pane_drag.rs`, `framing.rs` `fit_view` | [title-double-click.py](e2e/cases/tabs-and-panes/title-double-click.py) | Windows and Linux. |
| tabs-and-panes/window-close-policy | `close.rs` `request_close_window`, `close.rs` `close_local_server` | [window-close-policy.py](e2e/cases/tabs-and-panes/window-close-policy.py) | Windows and Linux. |
| windows/chromium-native | `browser.rs`, `chromium_gpu.rs` | [chromium-native.py](e2e/cases/windows/chromium-native.py) | Default Chrome-style pages, a separate Chrome window, and how many frames a real display shows. |
| windows/conpty-interactive | `terminal.rs`, `apps/server/src/session.rs` | [conpty-interactive.py](e2e/cases/windows/conpty-interactive.py) | A physical mouse wheel and keyboard. |
| windows/elevated-pane-titles | `title.rs`, `apps/server/src/titles.rs` | [elevated-pane-titles.py](e2e/cases/windows/elevated-pane-titles.py) | Rights gained through the Windows consent prompt. |
| windows/korean-ime-dpi | `ime.rs` | [korean-ime-dpi.py](e2e/cases/windows/korean-ime-dpi.py) | A physical keyboard with the Korean input method and its candidate window, and a display that really scales to 150%. |
| windows/pane-titles | `title.rs`, `apps/server/src/titles.rs` | [pane-titles.py](e2e/cases/windows/pane-titles.py) | A token from a real desktop login. |
| windows/powershell-51 | `commands.rs` `NewTab`, `apps/server/src/settings.rs` | [powershell-51.py](e2e/cases/windows/powershell-51.py) | A physical keyboard and Korean input method, and a display that really scales to 150%. |
| windows/powershell-7 | `commands.rs` `NewTab`, `apps/server/src/settings.rs` | [powershell-7.py](e2e/cases/windows/powershell-7.py) | A physical keyboard and Korean input method, and a display that really scales to 150%. |
| mac-trackpad/background-gestures | `tab_strip_macos.m`, `framing.rs` | [background-gestures.py](e2e/cases/mac-trackpad/background-gestures.py) | Windows and Linux. The native pinch monitor is not covered either (`_pinch.py`). |
| mac-trackpad/fractional-scrollbar | `scroll_bar.rs` `scroll_to_offset` | [fractional-scrollbar.py](e2e/cases/mac-trackpad/fractional-scrollbar.py) | Windows and Linux. |
| mac-trackpad/render-target-reuse | `terminal_cache.rs` | [render-target-reuse.py](e2e/cases/mac-trackpad/render-target-reuse.py) | Windows and Linux. |
| mac-trackpad/rubber-band | `scroll_bar.rs` `pull_rows`, `scroll_bar.rs` `tick_scroll_gestures` | [rubber-band.py](e2e/cases/mac-trackpad/rubber-band.py) | Windows and Linux. |
| mac-trackpad/scroll-row-continuity | `terminal.rs`, `scroll_bar.rs` `precise_scroll` | [scroll-row-continuity.py](e2e/cases/mac-trackpad/scroll-row-continuity.py) | Windows and Linux. |
| mac-trackpad/terminal-scrolling | `scroll_bar.rs` `precise_scroll` | [terminal-scrolling.py](e2e/cases/mac-trackpad/terminal-scrolling.py) | Windows and Linux. |
| mac-trackpad/zoom-and-pan | `framing.rs` `scroll_zoom`, `framing.rs` `pan_by` | [zoom-and-pan.py](e2e/cases/mac-trackpad/zoom-and-pan.py) | Windows and Linux. |
| mac-trackpad/zoom-only | `framing.rs`, `tab_strip_macos.m` | [zoom-only.py](e2e/cases/mac-trackpad/zoom-only.py) | Windows and Linux. |
| sessions/checkpoint-viewer | `checkpoints/form.rs`, `checkpoints/preview.rs`, `apps/server/src/checkpoint_commands.rs` | [checkpoint-viewer.py](e2e/cases/sessions/checkpoint-viewer.py) | Windows and Linux. A second server. |
| sessions/last-session-shutdown | `close.rs`, `apps/server/src/close_policy.rs` | [last-session-shutdown.py](e2e/cases/sessions/last-session-shutdown.py) | Windows and Linux. |
| sessions/launch-policy-and-limits | `rename.rs` `SessionDefaults`, `apps/server/src/spawn.rs` | [launch-policy-and-limits.py](e2e/cases/sessions/launch-policy-and-limits.py) | Windows and Linux. |
| sessions/live-session-switch | `sessions_panel.rs` `step_session`, `view_state.rs` | [live-session-switch.py](e2e/cases/sessions/live-session-switch.py) | Windows and Linux. |
| sessions/stopped-owner-restore | `checkpoints.rs` `restore_record`, `checkpoints/importer.rs` | [stopped-owner-restore.py](e2e/cases/sessions/stopped-owner-restore.py) | Windows and Linux. |
| filetree/title-toggle | `filetree.rs` `toggle_filetree`, `pane_header.rs` | [title-toggle.py](e2e/cases/filetree/title-toggle.py) | Windows and Linux. |
