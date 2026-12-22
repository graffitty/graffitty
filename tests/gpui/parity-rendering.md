# GPUI rendering checks

Use the last column to compare the corresponding [shared scenario](../llm-e2e/suites/shared/) in both frontends. Source paths are relative to `frontends/gpui/src`. The named checks cover parts of each scenario. None of the 25 shared scenarios has a full GPUI adapter.

| Case | Implementation | Existing check | Comparison still needed |
| --- | --- | --- | --- |
| bistro-world/night-lighting-tab-flight | `world_preview.rs` | `bistro_tabs_use_authored_destinations` | Inspect night lighting at all nine destinations after interrupted flights. |
| bistro-world/overview-pane-resources | `mod_panel.rs`, `resources.rs` | `strip_payload_publishes_its_label_cpu_and_memory` | Compare visible process statistics and backdrop opacity at overview zoom. |
| bistro-world/pinch-zoom-tab-flight | `world_preview.rs` | `retained_phone_pinch_keeps_the_visible_wall_with_the_terminal` | Inspect the first and last frame of a real pinch followed by a switch. |
| bistro-world/retained-terminal-crop | `terminal_cache.rs`, `world_preview.rs` | `grid_extent_rounds_once_and_enforces_both_texture_limits` | Check all edges of retained terminals after switching worlds with eleven tabs. |
| bistro-world/scrollbar-interactions | `scroll_bar.rs` | `track_sides_and_drag_follow_godot_scroll_bar` | Drag and hold on the projected wall. |
| bistro-world/terrace-square-flight | `world_preview.rs` | `bistro_consecutive_nine_view_flights_stay_within_turn_rate_and_detour_bounds` | Verify clearance from actual scenery throughout the route. |
| bistro-world/world-switch-keeps-tabs | `world_preview.rs`, `view_state.rs` | `custom_world_switch_sequence_discovers_turned_views_adopts_lighting_and_refuses_stale_pack` | Compare tab order, titles and windows on both sides of a switch. |
| flat-world/camera-zoom-tab-switch | `adaptive.rs`, `session_transition.rs` | `departing_ink_follows_godots_envelope_and_stays_sharp_at_rest` | Measure tint and brightness through Scatter during typing. |
| flat-world/global-camera-windows | `flat_world.rs`, `adaptive.rs` | `typing_in_another_pane_retargets_without_resetting_the_camera` | Check that all floating panes share the focus transform and blur. |
| flat-world/per-tab-camera-view | `view_state.rs` | `saved_overview_without_pan_only_restores_as_chosen_and_pan_only_round_trips_across_tabs` | Interrupt a real flight and compare the destination camera. |
| flat-world/render-on-demand | `main.rs`, `frame_limit.rs` | `inactive_rate_never_exceeds_max_fps` | Measure idle frames and each wake source, including Chromium. |
| flat-world/same-tab-sheet | `tab_transition.rs`, `main.rs` | `tests/gpui/tab_layout.py` exercises pane changes | Close the first pane and verify that refocusing never starts a transition. |
| flat-world/scrollbar-interactions | `scroll_bar.rs` | `thumb_hit_testing_tracks_the_drawn_span_and_release_ends_the_highlight` | Hold on the track and check for unintended selections and camera motion. |
| flat-world/status-strip-camera-effects | `mod_panel.rs`, `session_transition.rs` | `compensated_strip_crop_avoids_double_scaling_across_display_densities` | Measure projected strip positions and depth blur during typing. |
| flat-world/status-strip-navigation | `mod_panel.rs`, `tab_transition.rs` | `push_pull_departure_and_retired_layers_retain_strip_layout_and_mode_names` | Check placement through a full navigation path. |
| flat-world/status-strip-thresholds | `pane_header.rs`, `title.rs` | `title_size_ignores_the_main_area_fit` | Sweep both sides of 50% zoom and click hidden icon slots. |
| flat-world/tab-animation-handoff | `session_transition.rs` | `tests/gpui/fly_away_order.py` | Compare first and last Scatter frames across windows. |
| flat-world/tab-close-depth | `tab_transition.rs` | `interrupted_waiting_transition_retires_only_visible_layers_and_keeps_backward_order_and_cap` | Verify outgoing depth after closing the selected tab in all three worlds. |
| flat-world/tab-content-ready | `tab_transition.rs` | `the_clock_waits_for_the_arriving_panes_up_to_two_seconds` | Trace subscriptions, live output and final idle state. |
| flat-world/tab-transition | `tab_transition.rs` | `push_pull_runs_on_godot_clocks` | Compare camera arrival and pane timing on both renderers. |
| flat-world/tab-transition-headers | `pane_header.rs` | `push_pull_arrival_keeps_header_layout_stable_and_lands_within_quarter_pixel` | Check hidden actions throughout a phone transition. |
| flat-world/title-content-clipping | `session_transition.rs`, `pane_header.rs` | `title_and_body_bands_paint_only_rows_whose_ink_reaches_them` | Check the last terminal row through zoom and clipping. |
| terminal-effects/bell-overlay-alpha | `bell.rs` | `flash_tint_fades_over_duration_and_stops_when_expired` | Compare BEL pixels on transparent and opaque backgrounds. |
| text-quality/styled-variable-fallback-fonts | `terminal_fonts.rs`, `server_fonts.rs` | `fallbacks_follow_godots_order_per_cell` | Compare styled variable font glyphs, fallback and alignment. |
| text-quality/zoomed-text-stays-sharp | `effects.rs`, `terminal_cache.rs` | `transient_text_uses_the_retained_grid_only_at_native_density` | Measure text sharpness through continuous zoom on each display. |
