# GPUI rendering checks

Run a case with `uv run tests/gpui/e2e/run.py SUITE/NAME`. Its video and checks
appear in `build/gpui-e2e/index.html`. See the [guide](e2e/README.md).

- **GPUI case** is the script that replays the scenario. A link is not a pass result.
- **Not covered** starts with the platforms or devices the script never ran on.

Source paths are relative to `frontends/gpui/src`.

| Case | Implementation | GPUI case | Not covered |
| --- | --- | --- | --- |
| bistro-world/night-lighting-tab-flight | `world_preview.rs` | [night-lighting-tab-flight.py](e2e/cases/bistro-world/night-lighting-tab-flight.py) | Windows and Linux. |
| bistro-world/overview-pane-resources | `mod_panel.rs`, `resources.rs` | [overview-pane-resources.py](e2e/cases/bistro-world/overview-pane-resources.py) | Windows and Linux. |
| bistro-world/pinch-zoom-tab-flight | `world_preview.rs` | [pinch-zoom-tab-flight.py](e2e/cases/bistro-world/pinch-zoom-tab-flight.py) | Windows and Linux. |
| bistro-world/retained-terminal-crop | `terminal_cache.rs`, `world_preview.rs` | [retained-terminal-crop.py](e2e/cases/bistro-world/retained-terminal-crop.py) | Windows and Linux. |
| bistro-world/scrollbar-interactions | `scroll_bar.rs` | [scrollbar-interactions.py](e2e/cases/bistro-world/scrollbar-interactions.py) | Windows and Linux. |
| bistro-world/terrace-square-flight | `world_preview.rs` | [terrace-square-flight.py](e2e/cases/bistro-world/terrace-square-flight.py) | Windows and Linux. |
| bistro-world/world-switch-keeps-tabs | `world_preview.rs`, `view_state.rs` | [world-switch-keeps-tabs.py](e2e/cases/bistro-world/world-switch-keeps-tabs.py) | Windows and Linux. |
| flat-world/camera-zoom-tab-switch | `adaptive.rs`, `session_transition.rs` | [camera-zoom-tab-switch.py](e2e/cases/flat-world/camera-zoom-tab-switch.py) | Windows and Linux. |
| flat-world/global-camera-windows | `flat_world.rs`, `adaptive.rs` | [global-camera-windows.py](e2e/cases/flat-world/global-camera-windows.py) | Windows and Linux. |
| flat-world/per-tab-camera-view | `view_state.rs` | [per-tab-camera-view.py](e2e/cases/flat-world/per-tab-camera-view.py) | Windows and Linux. |
| flat-world/render-on-demand | `main.rs`, `frame_limit.rs` | [render-on-demand.py](e2e/cases/flat-world/render-on-demand.py) | Windows and Linux. |
| flat-world/typing-tilt-rows | `crates/scene-core/src/adaptive_projection.rs` (`native_page_region`), `flat_world.rs` | [typing-tilt-rows.py](e2e/cases/flat-world/typing-tilt-rows.py) | Linux and phones. Windows has [its own case](e2e/cases/windows/typing-tilt-rows.py). |
| flat-world/typing-zoom-rows | `frontends/gpui/src/effects.rs` (`whole_rows`), `fork/gpui/src/window.rs` (`glyph_row`) | [typing-zoom-rows.py](e2e/cases/flat-world/typing-zoom-rows.py) | Linux and phones. Windows has [its own case](e2e/cases/windows/typing-zoom-rows.py). |
| flat-world/zoom-memory | `fork/gpui/src/platform.rs` (`AtlasState::trim`) | [zoom-memory.py](e2e/cases/flat-world/zoom-memory.py) | Windows and Linux. |
| flat-world/same-tab-sheet | `tab_transition.rs`, `main.rs` | [same-tab-sheet.py](e2e/cases/flat-world/same-tab-sheet.py) | Windows and Linux. |
| flat-world/scrollbar-interactions | `scroll_bar.rs` | [scrollbar-interactions.py](e2e/cases/flat-world/scrollbar-interactions.py) | Windows and Linux. |
| flat-world/status-strip-camera-effects | `mod_panel.rs`, `session_transition.rs` | [status-strip-camera-effects.py](e2e/cases/flat-world/status-strip-camera-effects.py) | Windows and Linux. |
| flat-world/status-strip-tab-switch | `main.rs`, `mod_panel.rs` | [status-strip-tab-switch.py](e2e/cases/flat-world/status-strip-tab-switch.py) | Windows and Linux. |
| flat-world/status-strip-navigation | `mod_panel.rs`, `tab_transition.rs` | [status-strip-navigation.py](e2e/cases/flat-world/status-strip-navigation.py) | Windows and Linux. |
| flat-world/status-strip-thresholds | `pane_header.rs`, `title.rs` | [status-strip-thresholds.py](e2e/cases/flat-world/status-strip-thresholds.py) | Windows and Linux. |
| flat-world/tab-animation-handoff | `session_transition.rs` | [tab-animation-handoff.py](e2e/cases/flat-world/tab-animation-handoff.py) | Windows and Linux. |
| flat-world/tab-close-depth | `tab_transition.rs` | [tab-close-depth.py](e2e/cases/flat-world/tab-close-depth.py) | Windows and Linux. |
| flat-world/tab-content-ready | `tab_transition.rs` | [tab-content-ready.py](e2e/cases/flat-world/tab-content-ready.py) | Windows and Linux. |
| flat-world/tab-transition | `tab_transition.rs` | [tab-transition.py](e2e/cases/flat-world/tab-transition.py) | Windows and Linux. |
| flat-world/tab-transition-headers | `pane_header.rs` | [tab-transition-headers.py](e2e/cases/flat-world/tab-transition-headers.py) | Windows and Linux. |
| flat-world/title-content-clipping | `session_transition.rs`, `pane_header.rs` | [title-content-clipping.py](e2e/cases/flat-world/title-content-clipping.py) | Windows and Linux. |
| terminal-effects/bell-overlay-alpha | `bell.rs` | [bell-overlay-alpha.py](e2e/cases/terminal-effects/bell-overlay-alpha.py) | Windows and Linux. |
| text-quality/styled-variable-fallback-fonts | `terminal_fonts.rs`, `server_fonts.rs` | [styled-variable-fallback-fonts.py](e2e/cases/text-quality/styled-variable-fallback-fonts.py) | Windows and Linux. |
| text-quality/zoomed-text-stays-sharp | `effects.rs`, `terminal_cache.rs` | [zoomed-text-stays-sharp.py](e2e/cases/text-quality/zoomed-text-stays-sharp.py) | Windows and Linux. |
