# GPUI mobile parity map

**Start with the last column.** None of these 102 shared cases has a GPUI
adapter. Each case still runs only against Godot, so no row claims a GPUI pass.

- **Closest test** names existing checks of part of the case. They were not run for this map.
- **Not covered** names the most specific evidence still needed.
- Unit tests, simulated touch and builds do not count as physical-device passes.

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

These need an installed GPUI APK.

| Case | GPUI implementation | Closest test | Not covered |
| --- | --- | --- | --- |
| android-runtime/android-agent-attention | `attention.rs`<br>`agent_sounds.rs` | `client-core/agent_attention.rs::visible_event_is_read_on_first_observation_and_retries_after_looking_away`<br>`agent_sounds.rs::missing_audio_output_is_not_an_error` | Real agent listing and audio release on Android |
| android-runtime/android-agent-receipts | `attention.rs`<br>`client-core/agent_attention.rs` | `client-core/agent_attention.rs::two_clients_clear_after_a_shared_server_receipt` | Phone and desktop clients sharing one live server |
| android-runtime/android-agent-title-stream | `title.rs`<br>`tab_bar.rs` | `title.rs::panes_with_one_title_shape_it_once_and_tabs_shape_their_own` | Six animated PTY titles with frame times on Android |
| android-runtime/android-apk-runtime | `android/GraffittyActivity.java`<br>`framing.rs` | `framing.rs::pane_fit_matches_godot_inspection_target` | Taps, dialogs and Gboard editing in an installed APK |
| android-runtime/android-auth-recovery | `servers.rs`<br>`vault.rs` | `servers.rs::phone_sign_in_failures_say_what_to_do`<br>`servers.rs::changing_the_server_drops_the_password_and_invalidates_late_prefill` | Wrong then corrected password with other workspaces still connected |
| android-runtime/android-bracketed-paste | `attachments.rs` | `attachments.rs::terminal_modal_tools_route_search_paste_and_block_hidden_pty_paste` | Exact markers and payload bytes at a raw PTY |
| android-runtime/android-chromium-backend | `browser.rs`<br>`browser_tabs.rs` | `browser.rs::page_snapshot_captures_caption_fallback_icon_and_selected_state` | Native tabs and popups checked by rendered pixels on Android |
| android-runtime/android-chromium-clipboard | `browser/clipboard.rs` | `browser/clipboard.rs::only_plain_primary_c_x_v_are_bridged`<br>`browser/clipboard.rs::paste_limit_enforces_70kb_multibyte_rejection_and_repeats_stay_held` | Unicode round trip, password protection and cut events against a live browser |
| android-runtime/android-chromium-crash-recovery | `browser/failure.rs`<br>`notifications/app.rs` | `browser/failure.rs::the_panel_names_a_stopped_browser_a_crash_or_a_stuck_page`<br>`notifications/app.rs::chromium_stops_and_page_crashes_are_announced_once` | Killing the real host and renderer, then restarting in the same pane |
| android-runtime/android-chromium-find | `browser_find.rs` | `browser_find.rs::clicking_find_field_activates_pane_and_restores_desktop_focus` | Match count and selection from a live page; phone keyboard entry |
| android-runtime/android-chromium-hardware-backend | `video.rs`<br>`chromium_gpu.rs` | `video.rs::android_probe_parses_in_preference_order_and_deduplicates` | Hardware decoding and adaptive resolution on a physical phone |
| android-runtime/android-chromium-multi-stream | `video.rs`<br>`browser/stream_pause.rs` | `video.rs::stream_acks_stay_monotonic_preserve_datagram_held_ms_and_prune_arrivals` | Several moving browsers on one physical-phone connection |
| android-runtime/android-chromium-navigation | `browser.rs`<br>`browser_input.rs` | `browser/key.rs::navigation_editing_and_unicode_keys_preserve_cdp_identity`<br>`browser.rs::failed_navigation_and_new_tabs_show_godot_notices` | Click, Unicode DOM entry, Back/Forward and close against a live page |
| android-runtime/android-chromium-resume | `video.rs`<br>`main.rs` | `browser.rs::stopped_chromium_suppresses_picture_and_resets_media_across_lifecycle`<br>`main.rs::reconnect_defers_and_replays_unchanged_video_viewports` | Two background periods past the heartbeat deadline |
| android-runtime/android-chromium-scroll-stability | `browser.rs` | `browser.rs::wheel_phases_cover_all_pan_and_momentum_transitions_with_symmetric_deltas` | Repeated edge scrolling with decoded-frame checks |
| android-runtime/android-chromium-touch | `browser.rs`<br>`direct_touch.rs` | `browser.rs::wheels_trackpads_and_fingers_scroll_like_godot` | One-finger drag then tap on a live page |
| android-runtime/android-chromium-url | `browser.rs`<br>`address_field.rs` | `browser.rs::suggestions_show_title_then_url_like_godot` | Address updates after live navigation; the cited test covers suggestions only |
| android-runtime/android-client-controls | `main_menu.rs`<br>`touch.rs`<br>`dock.rs` | `touch.rs::a_short_landscape_keyboard_compacts_the_chrome`<br>`main_menu.rs::mobile_menu_items_keep_dividers_and_pressable_rows` | Bottom terminal status staying in place during zoom |
| android-runtime/android-close-nearest | `pane_close.rs`<br>`close.rs` | `pane_close.rs::closing_focuses_the_pane_whose_centre_was_closest`<br>`pane_close.rs::closing_far_end_of_three_floating_panes_picks_near_survivor_and_reveals_with_minimal_pan` | Live close with no zoom or typing effect |
| android-runtime/android-connections-scroll | `servers.rs`<br>`sessions_panel.rs` | `servers.rs::scrolling_a_held_server_to_the_last_gap_persists_its_new_neighbour` | Eight live connections, touch scrolling and detaching the last row |
| android-runtime/android-device-stress | `main.rs`<br>`terminal_cache.rs`<br>`tests/gpui/android_memory_trim.py` | `main.rs::android_memory_warnings_release_only_scenery_no_window_shows` | Sustained phone GPU memory, touch and suspend/resume together |
| android-runtime/android-direct-touch | `direct_touch.rs`<br>`scene-core/touch.rs` | `direct_touch.rs::a_genuine_divider_drag_commits_where_the_finger_lifts`<br>`graph/diagram.rs::wire_eighteen_points_away_is_in_touch_reach_only` | One run covering title touch, wire drag and pan with finger rejoin |
| android-runtime/android-dock-camera | `framing.rs`<br>`scene-core/typing_camera.rs` | `scene-core/typing_camera.rs::dock_changes_keep_cursor_visible_during_every_zoom_frame` | Live cursor with left, right and resized double sidebars on Android |
| android-runtime/android-entry-smoke | `android/GraffittyActivity.java`<br>`mobile_import.rs` | `gpui-mobile/android/platform.rs::platform_constructs_headless` | APK start, suspend/resume and private state after an update |
| android-runtime/android-filetree-layout | `filetree.rs`<br>`commands.rs` | `tests/server/filetree_e2e.py`<br>`commands.rs::filetree_prefix_shortcuts_and_bare_prefix_key_apply_to_terminal_and_chromium_panes` | Placement of a remote filetree and viewer on Android |
| android-runtime/android-fit-restore | `framing.rs`<br>`fit_reflow.rs` | `framing.rs::a_navigated_fallback_view_fits_the_pane_then_returns_to_it`<br>`framing.rs::fit_indicators_fade_both_ways_and_reverse_without_jumping` | Pinch interruption and the Android Fit control in one replay |
| android-runtime/android-fractional-scroll | `terminal.rs`<br>`client-core/mirror.rs` | `client-core/mirror.rs::fractional_frame_is_a_view_and_preserves_retained_history` | Server PTY size staying fixed during a rendered fractional scroll |
| android-runtime/android-gestures | `direct_touch.rs`<br>`scene-core/touch.rs` | `direct_touch.rs::a_pinch_abandons_the_press_once`<br>`graph/diagram.rs::wheel_pinch_and_direct_zoom_keep_port_anchors_aligned_for_120_frames` | Real contacts for title double tap, pane drag, wire drag and pinch |
| android-runtime/android-graph-editing | `graph/diagram.rs`<br>`graph/wire_menu.rs` | `graph/wire_menu.rs::compact_connections_choose_the_source_port_then_the_target_port`<br>`client-core/graph_state.rs::remote_graph_preserves_owner_manifest_edges_and_post_connect_status_updates` | CLI-registered nodes connected by touch and compared with the server graph |
| android-runtime/android-images | `graphics.rs`<br>`client-core/images.rs` | `client-core/scene.rs::scene_graphics_survive_reconnect_discard_and_delete_by_original_id`<br>`graphics.rs::refresh_visible_tracks_preexisting_inline_file_reconnect_delete_and_unicode_scrollback` | Pixels after first attachment and reconnect on Android |
| android-runtime/android-ime-resume | `ime.rs`<br>`mobile/keyboard_editor.rs`<br>`gpui-mobile/android/graffitty.rs` | `gpui-mobile/android/graffitty.rs::ime_hidden_finishes_recovery_even_after_epoch_advances` | Gboard Korean before and after visiting IME settings |
| android-runtime/android-ime | `ime.rs`<br>`mobile/keyboard_editor.rs`<br>`android/GraffittyActivity.java` | `ime.rs::two_set_typing_keeps_every_jamo`<br>`mobile/keyboard_editor.rs::keyboard_image_requires_live_terminal_ownership` | Native composition and insets reaching a live remote terminal |
| android-runtime/android-keystore | `vault.rs`<br>`gpui-mobile/android/platform.rs` | `vault.rs::vault_round_trip_and_error_classification_in_mock_store` | Real Keystore persistence and deletion across processes; the cited test uses a mock |
| android-runtime/android-lifecycle | `main.rs` | `main.rs::a_bare_android_focus_loss_keeps_the_world_until_a_real_pause`<br>`browser_input.rs::held_buttons_and_keys_are_released_like_godot` | Real Android pause/resume with inputs held |
| android-runtime/android-list-docking | `dock.rs`<br>`sessions_panel.rs` | `dock.rs::sidebar_touch_tracks_each_move_until_the_resizing_finger_lifts`<br>`dock.rs::folded_panel_fits_zoomed_header` | Server manager overlap after docking and folding by touch |
| android-runtime/android-main-area-keyboard | `framing.rs`<br>`fit_reflow.rs`<br>`scene-core/main_follow.rs` | `fit_reflow.rs::keyboard_retarget_keeps_the_capture_and_waits_for_the_latest_edit`<br>`framing.rs::a_keyboard_keeps_the_view_on_screen` | Row reflow and Main View through keyboard and rotation with a live server |
| android-runtime/android-messages-copy | `messages.rs`<br>`selectable.rs` | `selectable.rs::a_still_hold_selects_its_word_then_drags_by_words`<br>`messages.rs::dismiss_clears_messages_text_menu_without_clearing_other_views` | Unicode reaching the clipboard and no interception after dismissal |
| android-runtime/android-mouse-reporting | `direct_touch.rs`<br>`client-core/input.rs` | `client-core/input.rs::mouse_tracking_obeys_normal_drag_and_all_motion_modes`<br>`gpui-mobile/screen/gesture.rs::long_press_without_moving_is_a_right_click` | Actual SGR bytes from touch gestures at the server PTY |
| android-runtime/android-multiserver | `servers.rs`<br>`client-core/remote_state.rs` | `client-core/remote_state.rs::three_servers_with_colliding_wire_ids_keep_distinct_identities_across_detach` | Combined browser, graph, image and reattach run inside an APK |
| android-runtime/android-native-input | `android/FormField.java`<br>`servers.rs` | `servers.rs::server_fields_request_the_keyboard_for_their_contents`<br>`gpui-mobile/android/graffitty.rs::a_field_mounted_under_a_popup_takes_focus_when_uncovered` | Installed-IME typing and Back in the server form |
| android-runtime/android-native-shortcuts | `mobile/keyboard_editor.rs`<br>`gpui-mobile/android/graffitty.rs` | `gpui-mobile/android/graffitty.rs::hardware_chords_fall_back_when_keymap_suppresses_char`<br>`gpui-mobile/android/keyboard.rs::keystroke_ctrl_c` | PTY control bytes through an installed keyboard |
| android-runtime/android-pan-clipping | `terminal.rs`<br>`framing.rs` | `framing.rs::mobile_dock_hide_show_preserves_zoomed_out_off_center_canvas_across_modes` | No rendered check that off-screen cells clip without squeezing |
| android-runtime/android-pane-controls | `pane_header.rs` | `pane_header.rs::toolbar_hover_toggles_nonoverlapping_rasterized_icons_clear_of_title`<br>`pane_header.rs::compact_close_exact_ten_percent_boundary_and_narrow_touch_routing` | Splitting an unfocused pane by touch, then checking input isolation |
| android-runtime/android-pane-resize | `commands.rs`<br>`client-core/mirror.rs` | `tests/server/tiling_e2e.py`<br>`client-core/mirror.rs::a_resize_waits_for_output_at_the_new_size` | Three sizes through GPUI with neighbor grids unchanged |
| android-runtime/android-pane-tab-transfer | `pane_drag.rs`<br>`pane_drag/tab_join.rs` | `pane_drag/tab_join.rs::the_plan_finishes_only_on_the_same_panes` | Touch transfer, refused moves and later input |
| android-runtime/android-per-tab-tiling | `view_state.rs`<br>`frontend.rs` | `tests/server/tiling_e2e.py`<br>`frontend.rs::focus_moves_from_this_windows_pane_without_editing_the_layout` | Repeated switching between tiled and floating tabs with live terminals |
| android-runtime/android-prefix-shortcuts | `commands.rs`<br>`client-core/command_line.rs` | `client-core/key_bindings.rs::sequences_succeed_cancel_and_time_out`<br>`client-core/command_line.rs::number_mode_ranks_exact_prefix_preserves_titles_and_reports_no_matches` | External-keyboard sequence with invalid targets and focus loss |
| android-runtime/android-remote-notifications | `notifications/system.rs` | `client-core/mirror.rs::remote_osc9_and_osc99_notifications_traverse_mirror_without_error_or_corruption` | Android display from a remote PTY, then continued input |
| android-runtime/android-remote-state | `client-core/remote_state.rs`<br>`client-core/client.rs` | `client-core/mirror.rs::remote_ansi_color_unicode_cell_widths_and_combining_graphemes_survive_scene_commit`<br>`client-core/client.rs::layout_applied_follows_the_scenes_sent_before_it` | Combined reconnect, resize, latency and authentication replay in an APK |
| android-runtime/android-retained-transitions | `tab_transition.rs`<br>`terminal_cache.rs` | `main.rs::leaving_tab_layers_reuse_android_glyphs_during_motion`<br>`main.rs::push_pull_streams_the_leaving_tab_until_it_is_drawn_no_more` | Ctrl+D on a remote shell in both built-in worlds on mobile |
| android-runtime/android-row-continuity | `terminal.rs`<br>`client-core/mirror.rs` | `client-core/mirror.rs::extra_rows_cover_remainder_and_fraction_within_history` | Every rendered glyph row through a fractional scroll |
| android-runtime/android-scene-retention | `client-core/mirror.rs`<br>`client-core/tools.rs` | `client-core/mirror.rs::copy_mode_holds_scene_deltas_until_escape_and_retains_output_on_frame` | Inactive-tab restore without new output on Android |
| android-runtime/android-scrollback-search | `client-core/tools.rs` | `client-core/mirror.rs::scrollback_search_matches_copies_and_jumps_top_and_bottom` | The 180-line Unicode stream through the GPUI client |
| android-runtime/android-selection-copy | `touch_selection.rs`<br>`direct_touch.rs` | `touch_selection.rs::copying_takes_the_text_and_clears_the_selection`<br>`scene-core/touch.rs::a_jittery_terminal_tap_clicks_one_cell_and_a_quick_second_drag_selects_to_the_lift` | Multiline Korean and emoji copied from a live stream |
| android-runtime/android-sidebar-pinch | `direct_touch.rs`<br>`scene-core/touch.rs` | `scene-core/touch.rs::resting_sidebar_contact_joins_a_workspace_contact_as_a_pinch` | Real two-finger pinch across a docked sidebar |
| android-runtime/android-swiftkey-completion | `touch.rs`<br>`mobile/keyboard_editor.rs` | `mobile/keyboard_editor.rs::shared_key_fallback_applies_strip_modifiers_before_first_scene`<br>`tests/server/zsh_ime_commit_smoke.py` | SwiftKey Right Arrow accepting a suggestion during Korean composition |
| android-runtime/android-system-ui | `gpui-mobile/android/window.rs`<br>`android/GraffittyActivity.java` | `gpui-mobile/android/window.rs::safe_area_callback_fires_once_per_change_in_logical_pixels` | System bars, insets and Back on Android 15 or later |
| android-runtime/android-tab-reorder | `tab_bar.rs`<br>`tab_touch.rs` | `smoke/tab_reorder_touch.rs`<br>`tab_bar.rs::releases_on_the_strip_and_the_band_below_it_reorder` | Dragging to the end, server order and later input |
| android-runtime/android-tab-titles | `title.rs`<br>`tab_bar.rs` | `frontend.rs::tab_caption_localizes_builtin_titles_without_pane_ordinals` | CLI rename surviving OSC titles and tab changes |
| android-runtime/android-terminal-throughput | `terminal_cache.rs`<br>`terminal_bench.rs` | `tests/gpui/frame_bench.py` | Frame intervals from six live PTYs on Android |
| android-runtime/android-text-size | `touch.rs`<br>`browser.rs` | `touch.rs::the_text_size_face_marks_only_the_pressed_half`<br>`touch.rs::one_shot_ctrl_c_resets_the_editor_twice_and_preserves_release` | Resizing only the focused terminal or page, plus PTY control bytes |
| android-runtime/android-tiling-layout | `framing.rs`<br>`pane_drag.rs` | `tests/server/tiling_e2e.py`<br>`framing.rs::split_panes_fit_main_view_like_godot` | Nested split bounds, then float and retile in GPUI |
| android-runtime/android-touch-menus | `context_menu.rs`<br>`main_menu.rs` | `context_menu.rs::drag_off_scroll_cancel_disabled_and_extra_fingers_clear_without_selecting`<br>`main_menu.rs::back_climbs_one_level_then_closes`<br>`smoke/menu_press_touch.rs` | Physical menu scrolling and Android Back |
| android-runtime/android-touch-ui | `touch.rs`<br>`main_menu.rs`<br>`messages.rs` | `touch.rs::expanded_menu_and_floating_buttons_stay_inside_narrow_portrait_and_above_strip`<br>`smoke/expand_touch.rs` | Combined portrait replay inside an APK |
| android-runtime/android-typing-effects | `effects.rs`<br>`typing_pane.rs` | `effects.rs::typing_paints_sparks_and_a_wave_and_cursor_motion_adds_trail_geometry`<br>`effects.rs::all_particle_presets_stay_bounded_expire_to_idle_and_cancel_on_owner_switch` | Remote key input and cancellation across focus changes on Android |
| android-runtime/android-usability-regressions | `terminal.rs`<br>`resources.rs`<br>`client-core/remote_state.rs` | `resources.rs::delayed_terminal_sample_keeps_its_cpu_memory_and_original_stale_deadline`<br>`client-core/remote_state.rs::closed_session_falls_back_to_one_no_other_window_shows` | First-row Korean pixels and reconnect after the last detach |
| android-runtime/android-view-per-tab | `view_state.rs` | `view_state.rs::saved_overview_without_pan_only_restores_as_chosen_and_pan_only_round_trips_across_tabs` | Repeated touch switches without duplicate PTYs |
| android-runtime/android-visual-preferences | `effects.rs`<br>`terminal_fonts.rs` | `effects.rs::cursor_trail_menu_persists_selection_and_preserves_other_trail_fields` | Per-pane font change while remote output continues |
| android-runtime/android-working-directory | `commands.rs` | `tests/server/pane_cwd_e2e.py`<br>`rename.rs::source_session_omits_cwd_and_preserves_split_direction_on_local_and_remote` | GPUI split of an unfocused pane inheriting its own shell directory |

## Simulated Android (33 cases)

These need a desktop GPUI replay with touch controls enabled.

| Case | GPUI implementation | Closest test | Not covered |
| --- | --- | --- | --- |
| android-simulated/android-client | `touch.rs`<br>`client-core/remote_state.rs` | `client-core/graph_state.rs::remote_graph_preserves_owner_manifest_edges_and_post_connect_status_updates` | Desktop GPUI touch profile against a remote server with resource sync |
| android-simulated/android-ui | `touch.rs`<br>`messages.rs` | `touch.rs::the_keyboard_slides_up_for_enter_and_ignores_other_swipes`<br>`touch.rs::a_quick_mic_press_never_shows_slide_to_cancel` | Full entry replay with dialogs, keyboard, microphone and return |
| android-simulated/auth-recovery | `servers.rs`<br>`vault.rs` | `servers.rs::phone_sign_in_failures_say_what_to_do`<br>`servers.rs::changing_the_server_drops_the_password_and_invalidates_late_prefill` | Wrong then corrected password with other workspaces still connected |
| android-simulated/bracketed-paste | `attachments.rs` | `attachments.rs::terminal_modal_tools_route_search_paste_and_block_hidden_pty_paste` | Exact markers and payload bytes at a raw PTY |
| android-simulated/chromium-navigation | `browser.rs`<br>`browser_input.rs` | `browser/key.rs::navigation_editing_and_unicode_keys_preserve_cdp_identity`<br>`browser.rs::failed_navigation_and_new_tabs_show_godot_notices` | Click, Unicode DOM entry, Back/Forward and close against a live page |
| android-simulated/client-controls | `main_menu.rs`<br>`touch.rs`<br>`dock.rs` | `touch.rs::a_short_landscape_keyboard_compacts_the_chrome`<br>`main_menu.rs::mobile_menu_items_keep_dividers_and_pressable_rows` | Bottom terminal status staying in place during zoom |
| android-simulated/close-nearest | `pane_close.rs`<br>`close.rs` | `pane_close.rs::closing_focuses_the_pane_whose_centre_was_closest`<br>`pane_close.rs::closing_far_end_of_three_floating_panes_picks_near_survivor_and_reveals_with_minimal_pan` | Live close with no zoom or typing effect |
| android-simulated/connections-scroll | `servers.rs`<br>`sessions_panel.rs` | `servers.rs::scrolling_a_held_server_to_the_last_gap_persists_its_new_neighbour` | Eight live connections, touch scrolling and detaching the last row |
| android-simulated/direct-touch | `direct_touch.rs`<br>`scene-core/touch.rs` | `direct_touch.rs::a_genuine_divider_drag_commits_where_the_finger_lifts`<br>`graph/diagram.rs::wire_eighteen_points_away_is_in_touch_reach_only` | One run covering title touch, wire drag and pan with finger rejoin |
| android-simulated/fit-restore | `framing.rs`<br>`fit_reflow.rs` | `framing.rs::a_navigated_fallback_view_fits_the_pane_then_returns_to_it`<br>`framing.rs::fit_indicators_fade_both_ways_and_reverse_without_jumping` | Pinch interruption and the Android Fit control in one replay |
| android-simulated/fractional-scroll | `terminal.rs`<br>`client-core/mirror.rs` | `client-core/mirror.rs::fractional_frame_is_a_view_and_preserves_retained_history` | Server PTY size staying fixed during a rendered fractional scroll |
| android-simulated/graph-editing | `graph/diagram.rs`<br>`graph/wire_menu.rs` | `graph/wire_menu.rs::compact_connections_choose_the_source_port_then_the_target_port`<br>`client-core/graph_state.rs::remote_graph_preserves_owner_manifest_edges_and_post_connect_status_updates` | CLI-registered nodes connected by touch and compared with the server graph |
| android-simulated/main-area-keyboard | `framing.rs`<br>`fit_reflow.rs`<br>`scene-core/main_follow.rs` | `fit_reflow.rs::keyboard_retarget_keeps_the_capture_and_waits_for_the_latest_edit`<br>`framing.rs::a_keyboard_keeps_the_view_on_screen` | Row reflow and Main View through keyboard and rotation with a live server |
| android-simulated/messages-copy | `messages.rs`<br>`selectable.rs` | `selectable.rs::a_still_hold_selects_its_word_then_drags_by_words`<br>`messages.rs::dismiss_clears_messages_text_menu_without_clearing_other_views` | Unicode reaching the clipboard and no interception after dismissal |
| android-simulated/mouse-reporting | `direct_touch.rs`<br>`client-core/input.rs` | `client-core/input.rs::mouse_tracking_obeys_normal_drag_and_all_motion_modes`<br>`gpui-mobile/screen/gesture.rs::long_press_without_moving_is_a_right_click` | Actual SGR bytes from touch gestures at the server PTY |
| android-simulated/pan-clipping | `terminal.rs`<br>`framing.rs` | `framing.rs::mobile_dock_hide_show_preserves_zoomed_out_off_center_canvas_across_modes` | No rendered check that off-screen cells clip without squeezing |
| android-simulated/pane-controls | `pane_header.rs` | `pane_header.rs::toolbar_hover_toggles_nonoverlapping_rasterized_icons_clear_of_title`<br>`pane_header.rs::compact_close_exact_ten_percent_boundary_and_narrow_touch_routing` | Splitting an unfocused pane by touch, then checking input isolation |
| android-simulated/pane-resize | `commands.rs`<br>`client-core/mirror.rs` | `tests/server/tiling_e2e.py`<br>`client-core/mirror.rs::a_resize_waits_for_output_at_the_new_size` | Three sizes through GPUI with neighbor grids unchanged |
| android-simulated/pane-tab-transfer | `pane_drag.rs`<br>`pane_drag/tab_join.rs` | `pane_drag/tab_join.rs::the_plan_finishes_only_on_the_same_panes` | Touch transfer, refused moves and later input |
| android-simulated/per-tab-tiling | `view_state.rs`<br>`frontend.rs` | `tests/server/tiling_e2e.py`<br>`frontend.rs::focus_moves_from_this_windows_pane_without_editing_the_layout` | Repeated switching between tiled and floating tabs with live terminals |
| android-simulated/prefix-shortcuts | `commands.rs`<br>`client-core/command_line.rs` | `client-core/key_bindings.rs::sequences_succeed_cancel_and_time_out`<br>`client-core/command_line.rs::number_mode_ranks_exact_prefix_preserves_titles_and_reports_no_matches` | External-keyboard sequence with invalid targets and focus loss |
| android-simulated/row-continuity | `terminal.rs`<br>`client-core/mirror.rs` | `client-core/mirror.rs::extra_rows_cover_remainder_and_fraction_within_history` | Every rendered glyph row through a fractional scroll |
| android-simulated/scrollback-search | `client-core/tools.rs` | `client-core/mirror.rs::scrollback_search_matches_copies_and_jumps_top_and_bottom` | The 180-line Unicode stream through the GPUI client |
| android-simulated/scrollbar-interactions | `scroll_bar.rs` | `scroll_bar.rs::touch_routing_owns_single_bar_contact_and_releases_on_cancel_or_pane_change` | Track clicks and held paging without world gestures |
| android-simulated/selection-copy | `touch_selection.rs`<br>`direct_touch.rs` | `touch_selection.rs::copying_takes_the_text_and_clears_the_selection`<br>`scene-core/touch.rs::a_jittery_terminal_tap_clicks_one_cell_and_a_quick_second_drag_selects_to_the_lift` | Multiline Korean and emoji copied from a live stream |
| android-simulated/tab-close-touch | `tab_motion.rs`<br>`tab_touch.rs` | `smoke/tab_close_touch.rs`<br>`scene-core/tab_strip.rs::close_exit_durations_match_pointer_and_touch_contract` | Two-second width hold followed by expansion in one touch replay |
| android-simulated/tab-reorder | `tab_bar.rs`<br>`tab_touch.rs` | `smoke/tab_reorder_touch.rs`<br>`tab_bar.rs::releases_on_the_strip_and_the_band_below_it_reorder` | Dragging to the end, server order and later input |
| android-simulated/tab-titles | `title.rs`<br>`tab_bar.rs` | `frontend.rs::tab_caption_localizes_builtin_titles_without_pane_ordinals` | CLI rename surviving OSC titles and tab changes |
| android-simulated/tiling-layout | `framing.rs`<br>`pane_drag.rs` | `tests/server/tiling_e2e.py`<br>`framing.rs::split_panes_fit_main_view_like_godot` | Nested split bounds, then float and retile in GPUI |
| android-simulated/usability-regressions | `terminal.rs`<br>`resources.rs`<br>`client-core/remote_state.rs` | `resources.rs::delayed_terminal_sample_keeps_its_cpu_memory_and_original_stale_deadline`<br>`client-core/remote_state.rs::closed_session_falls_back_to_one_no_other_window_shows` | First-row Korean pixels and reconnect after the last detach |
| android-simulated/view-per-tab | `view_state.rs` | `view_state.rs::saved_overview_without_pan_only_restores_as_chosen_and_pan_only_round_trips_across_tabs` | Repeated touch switches without duplicate PTYs |
| android-simulated/visual-preferences | `effects.rs`<br>`terminal_fonts.rs` | `effects.rs::cursor_trail_menu_persists_selection_and_preserves_other_trail_fields` | Per-pane font change while remote output continues |
| android-simulated/working-directory | `commands.rs` | `tests/server/pane_cwd_e2e.py`<br>`rename.rs::source_session_omits_cwd_and_preserves_split_direction_on_local_and_remote` | GPUI split of an unfocused pane inheriting its own shell directory |
