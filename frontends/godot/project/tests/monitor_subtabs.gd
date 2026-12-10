extends "res://tests/shared_chromium_gpu.gd"

func play() -> void:
	# Both native windows must be able to come forward during a drag.
	root.always_on_top = false
	var script := preload("res://scenes/MonitorSubtabs.gd")
	await open_tabs(5)
	var terminal: int = host.active_session_id
	var shell: int = host.sessions[terminal].term.get_shell_pid()
	var browser: Node = await host.create_chromium_session(OS.get_environment("GRAFFITTY_GPU_URL"))
	if not await until(func(): return browser != null and browser.texture != null, "Chromium renders before regroup"): return
	var browser_key := PaneAddress.key(browser.session_id)
	var key := PaneAddress.key(terminal)
	script.settings(host)
	var settings: Window = root.get_node("SubtabSettings")
	script.settings(host)
	check(root.get_node("SubtabSettings") == settings and not root.has_meta(&"monitor_subtabs"), "Opening settings twice preserves the single window until Apply")
	settings.enabled.button_pressed = true
	settings.canceled.emit()
	await process_frame
	check(not root.has_meta(&"monitor_subtabs"), "Cancel leaves the original window open on its own")
	script.settings(host)
	settings = root.get_node("SubtabSettings")
	settings.enabled.button_pressed = true
	settings.count.value = 2
	await settings.apply()
	var group: Node = root.get_meta(&"monitor_subtabs")
	if not await until(func(): return not group.starting, "Owner publishes initial monitor slots"): return
	var index := 1
	if not check(group.windows.has(index) and not is_instance_valid(group.dialog), "Multi-monitor opens usable windows without a setup dialog"): return
	var initial_family: int = group.active
	group.select_subtab(root, initial_family, index)
	script.settings(host)
	settings = group.dialog
	settings.enabled.button_pressed = false
	await settings.apply()
	await wait(.3)
	script.toggle(host)
	group = root.get_meta(&"monitor_subtabs")
	if not await until(func(): return not group.starting and group.clients.has(index) and is_instance_valid(group.clients[index].host), "Swapped monitor windows reopen"): return
	if not check(group.slot_for(0) == index and group.slot_for(index) == 0, "Toggling Multi-Monitor restores both swapped assignments"): return
	var showing_swapped := func():
		return (host.workspace_layout.active == group.view_id(group.active, index)
			and group.clients[index].host.workspace_layout.active == group.view_id(group.active, 0))
	if not await until(showing_swapped, "Both reopened windows display their assigned subtabs"): return
	var reopened_host: Node = group.clients[index].host
	group.windows[index].size = Vector2i(790, 550)
	var received: int = reopened_host.workspace_layout.active
	var receiver_fits := func():
		if not reopened_host.sessions.has(reopened_host.active_session_id): return false
		var term: Control = reopened_host.sessions[reopened_host.active_session_id].term
		var usable: Vector2 = term.size - Vector2.ONE * float(term.cell_padding) * 2.0
		var cells := Vector2i(usable / term.get_cell_size())
		return (reopened_host.session_backend.size_owner(received) == "self"
			and term.get_grid_size() == cells
			and reopened_host.workspace_view.content_rect().is_equal_approx(reopened_host.workspace_view.window_fit_rect()))
	if not await until(receiver_fits, "The receiving monitor fits its restored subtab and terminal grid without input", 4.0): return
	if not await until(func(): return root.title.contains(tr_monitor(0)) and group.windows[1].title.contains(tr_monitor(1)), "Swapping subtabs keeps each window’s monitor number"): return
	# A parked group's window may present an unrelated computer with the same pane number.
	var other_host := Node.new()
	root.add_child(other_host)
	var agents: Node = host.application.agents
	var separate_before: bool = agents._monitor_target(other_host, key) == other_host
	group.switching_session = true
	var separate_during: bool = agents._monitor_target(other_host, key) == other_host
	var waits_for_layout: bool = agents._monitor_target(host, key) == null
	group.switching_session = false
	other_host.free()
	if not check(separate_before and separate_during, "Agent focus bypasses the parked group when another client owns the host"): return
	if not check(waits_for_layout, "Agent focus waits for the final monitor layout even when its pane is already presented"): return
	if OS.get_environment("GRAFFITTY_TEST_MONITOR_SESSION_SWITCH") == "1":
		await verify_session_switch(group)
		return
	group.select_subtab(root, initial_family, 0)
	var peer: Node = group.clients[index]
	var showing_original := func():
		return (group.slot_for(0) == 0 and group.slot_for(index) == index
			and host.workspace_layout.active == group.view_id(initial_family, 0)
			and peer.host.workspace_layout.active == group.view_id(initial_family, index))
	if not await until(showing_original, "Restore original slots and tabs before the drag replay"): return
	if not await until(func(): return peer.connection.connected, "Secondary monitor attached to the same session"): return
	var output: Window = group.windows[index]
	if not await until(func(): return output.title.contains(tr_monitor(index)) and output.get_texture().get_image().get_pixel(8, 8).get_luminance() < .3, "Empty output paints a dark canvas and identifies its arrangement number"): return
	if not await until(func(): return vacant(peer.host), "Empty slot opens the normal Main View with its own tab strip"): return
	var empty_title := preload("res://scenes/remote/SubtabView.gd").titled_label(initial_family, index, "-")
	if not check(peer.host.get_tabs().any(func(tab): return tab.active and tab.title == "-") and group.slot_title(initial_family, index) == empty_title, "Empty tab and subtab menu show a dash"): return
	root.grab_focus()
	await wait(.2)
	host.focus_pane(key)
	await camera_at_rest()
	var pane: Control = host.workspace_view.panes[key]
	var handle_point := visible_point(pane.handle)
	if not check(handle_point.is_finite(), "Terminal header visible before drag"): return
	var usable := DisplayServer.screen_get_usable_rect(output.current_screen)
	output.size = Vector2i(usable.size.x / 3, usable.size.y / 2)
	output.position = usable.position + Vector2i(20, 30)
	await wait(.2)
	var canvas: Control = peer.host.workspace_view
	var target := preload("res://scenes/ScreenSpace.gd").of(canvas, canvas.viewport_content_rect().get_center())
	check(group.destination(pane, Vector2(-100000, -100000)) == -1, "Releasing on the desktop selects no subtab")
	var held := start_pane_drag(host.workspace_view, key, target)
	if not Background.requested() and not await until(output.has_focus, "Crossing focuses the receiving monitor before release"): return
	held._update_monitor_pointer(app.screen_point(root, handle_point), true)
	if not Background.requested() and not await until(root.has_focus, "Dragging back focuses the original monitor"): return
	held._update_monitor_pointer(target, true)
	if not Background.requested() and not await until(output.has_focus, "The same press can enter the receiving monitor again"): return
	held._update_monitor_pointer(target, false)
	if not check(not held._pressed and not held._dragging and app.drag.is_empty(), "One release ends the round-trip drag"): return
	if not await until(func(): return is_instance_valid(peer.host) and peer.host.workspace_layout.containing(key) >= 0, "Group appears on secondary monitor"): return
	if not Background.requested() and not await until(func(): return output.has_focus() and peer.host.pane_focus == key, "The dropped terminal has keyboard focus"): return
	peer.host.focus_pane(browser_key)
	if not check(peer.host.pane_focus == browser_key, "Receiving monitor starts focused on the attached browser"): return
	host.application.agents.focus_key(host.get_instance_id(), key)
	if not check(peer.host.pane_focus == key and peer.host.workspace_view.pane_rects.has(key), "Agents opens the transferred pane on its receiving monitor"): return
	var tab: int = peer.host.workspace_layout.containing(key)
	check(peer.host.workspace_layout.containing(browser_key) == tab, "Attached Chromium travels with terminal")
	check(vacant(host) and group.families[group.active].get(group.primary) == null, "Last group leaves primary subtab empty")
	check(group.windows[index].title.ends_with(preload("res://scenes/remote/SubtabView.gd").label(4, index)), "Destination window identifies the destination subtab of tab 5")
	var primary_canvas: Control = host.workspace_view
	var area: Rect2 = primary_canvas.content_rect()
	var pinch := InputEventMagnifyGesture.new()
	pinch.factor = 0.25
	pinch.position = primary_canvas.pointer.size * 0.5
	primary_canvas.pointer.gui_input.emit(pinch)
	if not check(primary_canvas.visible_canvas_rect().size.x > area.size.x * 2, "Empty primary zooms out through its pointer surface"): return
	var previous_center: Vector2 = primary_canvas.navigation_center
	var pan := InputEventPanGesture.new()
	pan.delta = Vector2(2, 1)
	pan.position = pinch.position
	primary_canvas.pointer.gui_input.emit(pan)
	if not check(not primary_canvas.navigation_center.is_equal_approx(previous_center), "Empty primary accepts trackpad pan"): return
	var empty_zoom: float = primary_canvas.navigation_zoom
	var exposed := Vector2.INF
	for corner in [Vector2(.85, .85), Vector2(.15, .85), Vector2(.85, .15), Vector2(.15, .15)]:
		var visible_area: Rect2 = primary_canvas.viewport_content_rect()
		var screen := preload("res://scenes/ScreenSpace.gd").of(primary_canvas, visible_area.position + visible_area.size * corner)
		if app._window_at(screen) == host and not area.has_point(primary_canvas.layout_point(screen)):
			exposed = screen
			break
	if not check(exposed.is_finite(), "Zoomed-out primary exposes canvas outside Main"): return
	if not await verify_live_drag(canvas, primary_canvas, key, browser_key, exposed): return
	var preview := release_on(canvas, key, exposed)
	if not check(preview.has_area() and not area.has_point(preview.position), "Secondary drag previews outside Main in empty primary"): return
	if not await until(func(): return host.workspace_layout.containing(key) >= 0 and host.layout_root.visible, "Dropping back restores the empty primary subtab"): return
	if not check(primary_canvas.content_rect().is_equal_approx(area) and primary_canvas.content_rect().is_equal_approx(primary_canvas.window_fit_rect()), "Receiving a group preserves the primary Main View dimensions"): return
	if not check(primary_canvas.pane_rects[key].is_equal_approx(preview), "Return drop commits the displayed group position"): return
	if not check(is_equal_approx(primary_canvas.navigation_zoom, empty_zoom), "Receiving a group preserves the empty primary zoom"): return
	primary_canvas.show_main()
	await group.move_group(host, key, index)
	if not await until(func(): return vacant(host) and canvas.panes.has(key), "Group is ready for a direct return to Main"): return
	var main_center := preload("res://scenes/ScreenSpace.gd").of(primary_canvas, primary_canvas.view_point(area.get_center()))
	var main_preview := release_on(canvas, key, main_center)
	if not await until(func(): return host.workspace_layout.containing(key) >= 0 and primary_canvas.pane_rects.has(key), "Group returns to Main in one drag"): return
	if not check(main_preview.has_area() and primary_canvas.pane_rects[key].is_equal_approx(main_preview), "Main drop commits its preview on release"): return
	check(host.sessions[terminal].term.get_shell_pid() == shell, "Same shell survives both transfers")
	var original: int = host.workspace_layout.containing(key)
	host.session_backend.create_pane(host, key, "h")
	if not await until(func(): return host.workspace_layout.keys(host.workspace_layout.tab(original).tree).size() == 3, "An independent pane splits the primary subtab"): return
	var independent: String = host.workspace_layout.keys(host.workspace_layout.tab(original).tree).filter(func(k): return k != key and k != browser_key)[0]
	host.focus_pane(key)
	await camera_at_rest()
	# Put a real receiving canvas under the release, independent of the edge threshold.
	var incoming: Control = peer.host.workspace_view
	var inside := preload("res://scenes/ScreenSpace.gd").of(incoming, incoming.viewport_content_rect().get_center())
	var source_handle: Control = host.workspace_view.panes[key]
	var start := visible_point(source_handle.handle)
	var end := root.get_screen_transform().affine_inverse() * (inside - Vector2(root.position))
	if not check(start.is_finite(), "Source pane is visible for a direct canvas drop"): return
	await drag(start, end)
	if not await until(func(): return peer.host.workspace_layout.containing(key) >= 0 and host.workspace_layout.containing(independent) == original, "Independent pane stays in 5_1"): return
	var occupied: int = peer.host.workspace_layout.containing(key)
	var primary_view: Control = host.workspace_view
	var other_view: Control = peer.host.workspace_view
	var panel_api := preload("res://scenes/mods/PanelWindow.gd")
	var panel := panel_api.open(peer.host, "agents")
	check(is_instance_valid(panel) and panel.get_parent() == root and panel_api.find(host, "agents") == panel, "Opening Agents from the secondary window uses the primary dock")
	check(not output.get_children().any(func(child): return child.is_in_group(&"panel_window")), "Secondary window has no duplicated dock panels")
	var second_strip: Control = other_view.tab_bar.tabs
	var vacant_id: int = group.view_id(0, index)
	await owner_at_rest()
	await peer.connection.request_action("sync")
	second_strip.moved.emit(vacant_id, 1)
	if not await until(func(): return group.family_of(vacant_id) == 1, "Secondary strip reorders an empty subtab and its whole family"): return
	var main_strip: Control = primary_view.tab_bar.tabs
	if not await until(func(): return main_strip.ids[1] == group.view_id(1, 0) and not main_strip._settling, "Primary tab strip shows the acknowledged reorder before the next drag"): return
	var moving: Button = main_strip.buttons[group.view_id(1, 0)]
	var first_button: Button = main_strip.buttons[group.view_id(0, 0)]
	# Leave the primary strip exposed when both native windows share one display.
	output.position.y = maxi(output.position.y, ceili(preload("res://scenes/ScreenSpace.gd").of(main_strip, main_strip.size).y) + 48)
	await wait(.2)
	await drag(moving.get_global_transform_with_canvas() * (moving.size * Vector2(.22, .5)),
		first_button.get_global_transform_with_canvas() * (first_button.size * Vector2(.1, .5)), .3)
	if not await until(func(): return group.family_of(vacant_id) == 0, "Both windows restore the original family order"): return
	group.select_family(4)
	await wait(.2)
	if not host.workspace_layout.tab(original).tree.get("tiling", false): primary_view.toggle_tiling()
	group.select_family(3)
	await wait(.25)
	# Compare exact post-drop rectangles in this tab. With collisions on, the
	# floating terminal overlaps a tile and correctly moves after the commit.
	if primary_view.physics_enabled(): primary_view.toggle_physics()
	host.session_backend.commit_workspace(host)
	await owner_at_rest()
	var fourth: int = primary_view.host.workspace_layout.active
	var base: String = host.pane_focus
	host.session_backend.create_pane(host, base, "h")
	if not await until(func(): return host.workspace_layout.keys(host.workspace_layout.tab(fourth).tree).size() == 2, "Fourth tab has a separate pane for cross-family dragging"): return
	var moving_key: String = host.workspace_layout.keys(host.workspace_layout.tab(fourth).tree).filter(func(k): return k != base)[0]
	var parent_id := PaneAddress.id(moving_key)
	var launch := "& $env:GRAFFITTY_BIN" if OS.get_name() == "Windows" else '"$GRAFFITTY_BIN"'
	host.sessions[parent_id].term.send_text(launch + " pane run --name drag-child --side right\r")
	var children := func(): return host.sessions.keys().filter(func(id): return host.sessions[id].term.get_meta("spawned_by", -1) == parent_id)
	if not await until(func(): return children.call().size() == 1, "Private shell spawns a child pane"): return
	var child := PaneAddress.key(children.call()[0])
	host.focus_pane(moving_key)
	var child_item: Dictionary = host.workspace_layout.find(host.workspace_layout.tab(fourth).tree, child)
	child_item.shown = false
	host.workspace_view.refresh()
	host.session_backend.commit_workspace(host)
	await owner_at_rest()
	if not await hover_drop(group, primary_view, primary_view, moving_key, 4, 0, "", child, true): return
	if not await hover_drop(group, primary_view, primary_view, moving_key, 4, 0, "", child): return
	if not await hover_drop(group, primary_view, other_view, moving_key, 3, index): return
	if not await hover_drop(group, other_view, primary_view, moving_key, 4, 0): return
	if not await hover_drop(group, primary_view, primary_view, moving_key, 3, 0): return
	if not await hover_drop(group, primary_view, other_view, moving_key, 4, index): return
	if not await hover_drop(group, other_view, primary_view, browser_key, 3, 0, key): return
	if not await hover_drop(group, primary_view, other_view, key, 4, index): return
	var drag_button: Button = primary_view.tab_bar.tabs.buttons[original]
	var tab_point: Vector2 = drag_button.get_global_transform_with_canvas() * (drag_button.size * 0.5)
	inside = preload("res://scenes/ScreenSpace.gd").of(incoming, incoming.viewport_content_rect().get_center())
	if not check(app._window_at(inside) == peer.host, "Receiving canvas is exposed for the tab-header drop"): return
	end = root.get_screen_transform().affine_inverse() * (inside - Vector2(root.position))
	await drag(tab_point, end)
	if not await until(func(): return peer.host.workspace_layout.containing(independent) == original, "Dragging a tab header onto the other window moves its entire view"): return
	group.select_subtab(root, 4, 0)
	if not await until(func(): return host.workspace_layout.containing(independent) == original, "Moving the tab back restores the primary view"): return
	other_view.tab_bar.tabs.selected.emit(group.view_id(1, index))
	await wait(.5)
	check(group.active == 1 and primary_view.host.workspace_layout.active == group.view_id(1, 0), "Secondary tab selection survives a refresh in the primary")
	primary_view.tab_bar.tabs.selected.emit(group.view_id(4, 0))
	await wait(.5)
	check(group.active == 4 and other_view.host.workspace_layout.active == group.view_id(4, index), "Primary tab selection remains active in both windows")
	var center: Vector2 = primary_view.size * 0.5
	primary_view.pinch_workspace(center, center, 0.58)
	primary_view.pan_workspace(Vector2(3, -2), center)
	var primary_pan: Vector2 = primary_view.navigation_center
	var primary_zoom: float = primary_view.navigation_zoom
	var other_center: Vector2 = other_view.size * 0.5
	other_view.pinch_workspace(other_center, other_center, 0.37)
	other_view.pan_workspace(Vector2(-4, 3), other_center)
	var other_pan: Vector2 = other_view.navigation_center
	var other_zoom: float = other_view.navigation_zoom
	check(primary_view.navigation_center.is_equal_approx(primary_pan) and is_equal_approx(primary_view.navigation_zoom, primary_zoom) and not primary_pan.is_equal_approx(other_pan) and not is_equal_approx(primary_zoom, other_zoom), "Pan and pinch on the second subtab leave the first camera untouched")
	group.select_family(0)
	group.select_family(4)
	check(primary_view.navigation_center.distance_to(primary_pan) < 1 and is_equal_approx(primary_view.navigation_zoom, primary_zoom), "Primary subtab restores its own pan and zoom")
	check(other_view.navigation_center.distance_to(other_pan) < 1 and is_equal_approx(other_view.navigation_zoom, other_zoom), "Secondary subtab retains independent pan and zoom")
	var bar: Control = primary_view.tab_bar
	bar._show_window_menu(original)
	var item_index: int = bar.window_menu.get_item_index(10 + index)
	var title: String = peer.host.get_tabs(true).filter(func(item): return item.id == occupied)[0].title
	check(bar.window_menu.get_item_text(item_index).ends_with(title), "Context menu shows the other subtab’s full tab title")
	preload("res://scenes/PopupChrome.gd").close(bar.window_menu)
	bar._choose_menu_item(10 + index)
	if not await until(func(): return host.workspace_layout.containing(key) == occupied and host.layout_root.visible, "Picker switches the occupied subtab into the invoking monitor"): return
	check(is_equal_approx(primary_view.navigation_zoom, other_zoom), "Subtab keeps its zoom when moved to another window")
	bar._show_window_menu(occupied)
	var close_index: int = bar.window_menu.get_item_index(3)
	check(close_index >= 0 and preload("res://scenes/PopupChrome.gd").is_danger(bar.window_menu, close_index)
		and bar.window_menu.get_item_icon(close_index) != null, "Close Tab is a destructive action with a trash icon")
	preload("res://scenes/PopupChrome.gd").close(bar.window_menu)
	bar.window_menu.id_pressed.emit(3)
	if not await until(func(): return is_instance_valid(host.close_dialog), "Close Tab asks before closing a tab containing Chromium"): return
	check(host.close_dialog.get_ok_button().icon == preload("res://scenes/PaneIcons.gd").trash(), "Close Tab confirms with the red trash, like Close Pane")
	host.close_dialog.hide()
	bar._show_window_menu(occupied)
	preload("res://scenes/PopupChrome.gd").close(bar.window_menu)
	bar._choose_menu_item(10)
	if not await until(func(): return host.workspace_layout.containing(independent) == original, "Picker swaps the primary subtab back"): return
	var group_first_tab := int(group.families[0][0])
	if not await until(func(): return bar.tabs.buttons.has(group_first_tab) and bar.tabs.buttons[group_first_tab].get_meta("item").ordinal == "1₁", "Monitor mode identifies the slot even without a populated sibling"): return
	group.stop()
	await wait(.3)
	host.select_workspace(original)
	bar._refresh()
	check(bar.tabs.buttons[group_first_tab].get_meta("item").ordinal == "1", "Single window hides the default subscript when no sibling has panes")
	check(bar.tabs.buttons[original].get_meta("item").ordinal == "5₁", "Single window identifies the first subtab when another contains panes")
	check(bar.tabs.buttons.has(original) and not bar.tabs.buttons.has(occupied), "Single window shows one tab per family")
	var button: Button = bar.tabs.buttons[original]
	var mouse := InputEventMouseButton.new()
	mouse.button_index = MOUSE_BUTTON_LEFT
	mouse.pressed = true
	mouse.device = InputEvent.DEVICE_ID_EMULATION
	bar.tabs._tab_input(original, button, mouse)
	var touch := InputEventScreenTouch.new()
	touch.pressed = true
	bar.tabs._tab_input(original, button, touch)
	if not await until(func(): return preload("res://scenes/PopupChrome.gd").is_open(bar.window_menu), "A half-second touch hold opens the subtab menu"): return
	touch.pressed = false
	bar.tabs._tab_input(original, button, touch)
	mouse.pressed = false
	bar.tabs._tab_input(original, button, mouse)
	preload("res://scenes/PopupChrome.gd").close(bar.window_menu)
	bar._choose_menu_item(10 + index)
	if not await until(func(): return host.workspace_layout.active == occupied and bar.tabs.buttons.has(occupied), "Single window switches to a sibling by title"): return
	check(bar.tabs.buttons[occupied].tooltip_text.contains(title), "Tooltip includes the full title")
	script.toggle(host)
	group = root.get_meta(&"monitor_subtabs")
	if not await until(func(): return not group.starting and group.clients.has(index) and is_instance_valid(group.clients[index].host), "Reopened monitor windows after context selection"): return
	peer = group.clients[index]
	group.select_family(4)
	await group.move_group(host, independent, index)
	if not await until(func(): return peer.host.workspace_layout.containing(independent) == occupied, "Second drop reuses the occupied destination subtab"): return
	group.select_family(0)
	check(vacant(peer.host) and host.layout_root.visible, "Switching to tab 1 selects its empty secondary subtab")
	group.select_family(4)
	check(peer.host.layout_root.visible and vacant(host), "Switching back shows the populated secondary and empty 5_1")
	host.workspace_view.tab_bar.tabs.new_tab.emit()
	if not await until(func(): return group.families.size() == 6 and group.active == 5 and host.active_session_id >= 0, "Primary plus creates and selects a tab after moving its last group"): return
	peer.host.workspace_view.tab_bar.tabs.new_tab.emit()
	if not await until(func(): return group.families.size() == 7 and group.active == 6 and peer.host.active_session_id >= 0, "Secondary plus creates a tab in its own subtab window"): return
	group.select_family(4)
	group.stop()
	await wait(.3)
	check(not root.has_meta(&"monitor_subtabs"), "Stopping restores single-window presentation")
	check(host.workspace_layout.containing(key) == occupied, "Leaving subtab mode keeps the populated tab accessible")
	script.toggle(host)
	group = root.get_meta(&"monitor_subtabs")
	peer = group.clients[index]
	group.select_family(4)
	if not await until(func(): return is_instance_valid(peer.host) and peer.host.workspace_layout.containing(key) == occupied, "Reopening subtab mode restores monitor assignment"): return
	group.arrange()
	var editor: Window = group.dialog
	await wait(.2)
	var count: int = group.window_count
	editor.count.value = count + 1
	await editor.apply()
	if not editor.error.text.is_empty():
		check(false, "Arrangement edit failed: " + editor.error.text)
		return
	if not await until(func(): return group.windows.size() == count + 1 and group.windows.has(count), "Adding a slot opens another window on an existing monitor"): return
	await process_frame
	group.arrange()
	editor = group.dialog
	editor.count.value = count
	await editor.apply()
	if not editor.error.text.is_empty():
		check(false, "Removing slot failed: " + editor.error.text)
		return
	if not await until(func(): return group.windows.size() == count and not group.windows.has(count), "Removing the empty slot closes just its window"): return
	await process_frame
	group.arrange()
	editor = group.dialog
	editor.count.value = 1
	await editor.apply()
	if not await until(func(): return group.windows.size() == 1 and group.families[4].get(index) == occupied, "Reducing the count preserves a populated subtab after its window closes"): return
	await process_frame
	group.arrange()
	group.dialog.count.value = 3
	await group.dialog.apply()
	if not await until(func(): return group.clients.has(2) and is_instance_valid(group.clients[2].host), "Three windows available for individual close and docking"): return
	var middle: Window = group.windows[1]
	var third: Window = group.windows[2]
	var live_panel: Window = panel_api.open(host, "agents")
	for receiver: Window in [middle, third]:
		var dock: Control = preload("res://scenes/ListDockSpace.gd").for_window(receiver)
		receiver.grab_focus()
		await wait(.2)
		var edge: Vector2 = dock.bounds().position + Vector2(5, dock.bounds().size.y * .5)
		app.scripted_pointer = false
		live_panel._update_drag_preview(dock.local_to_screen(edge))
		app.scripted_pointer = true
		if not check(live_panel._desktop.preview_space == dock and not live_panel._native_candidate.is_empty(), "Panel previews on the receiving window's edge"): return
		live_panel._finish_drag()
		if not check(live_panel._desktop.get_window() == receiver, "Same Agents panel docks in the receiving window"): return
	middle.close_requested.emit()
	if not await until(func(): return group.window_count == 2 and group.windows[1] == third and group.slot_for(1) == 2, "Closing the middle window keeps the third window and its subtab"): return
	group.arrange()
	check(group.dialog.count.value == 2, "Window count reflects the native close")
	settings = group.dialog
	root.close_requested.emit()
	if not await until(func(): return not root.has_meta(&"monitor_subtabs") and live_panel._desktop.get_window() == root, "Closing the original window leaves its survivor and dock in single-window mode"): return
	if not check(settings.visible and not settings.enabled.button_pressed and settings.count.value == 1, "Open settings show Multi-Monitor off with one remaining window"): return
	settings.enabled.button_pressed = true
	if not check(settings.count.value == 2, "Turning Multi-Monitor back on proposes two windows"): return
	await settings.apply()
	group = root.get_meta(&"monitor_subtabs")
	if not await until(func(): return not group.starting and group.windows.has(1), "Re-enabling Multi-Monitor opens the second window"): return
	group.windows[1].close_requested.emit()
	if not await until(func(): return not root.has_meta(&"monitor_subtabs"), "Closing the last secondary window turns off Multi-Monitor"): return
	script.settings(host)
	settings = root.get_node("SubtabSettings")
	if not check(not settings.enabled.button_pressed and settings.count.value == 1, "Reopened settings show Multi-Monitor off"): return
	settings.canceled.emit()
	await wait(.3)
	host.select_workspace(occupied)
	bar._choose_slot(occupied, 0)
	check(vacant(host), "Empty primary subtab opens the normal Main View on a single screen")
	var connection: Node = host.session_backend.connection
	var response: Dictionary = await connection.request_action("regroup", {"pane": independent, "subtab": 1})
	if not check(response.type != "error", "Two populated subtabs ready for a remote client"): return
	var remote_title := "Terminal with a full descriptive title that is wider than its compact tab"
	connection.remote_call(terminal, "tab.set_title", {"id": occupied, "title": remote_title})
	response = await connection.request_action("remote_access", {"enabled": true, "address": "127.0.0.1:0"})
	if not check(response.type != "error", "Private server accepts an ordinary remote connection"): return
	var descriptor: Dictionary = JSON.parse_string(FileAccess.get_file_as_string(OS.get_environment("GRAFFITTY_SERVER_DESCRIPTOR")))
	var remote_window := Window.new()
	root.add_child(remote_window)
	var client := preload("res://scenes/remote/RemoteClient.gd").new()
	client.federated = true
	client.managed = true
	client.connection.free()
	client.connection = preload("res://scenes/remote/FederatedConnection.gd").new()
	remote_window.add_child(client)
	var transport: Node = client.connection.attach({"url": descriptor.url, "token": descriptor.token,
		"name": "Fixture", "preferred_session": connection.workspace})
	if not await until(func(): return is_instance_valid(client.host) and client.host.workspace_layout.tabs.size() >= 6, "Remote client receives both subtabs"): return
	var remote_id: int = transport.local_id(connection.wire_id(occupied))
	var remote_bar: Control = client.host.workspace_view.tab_bar
	var info: Dictionary = remote_bar._subtab_info(remote_id)
	if not check(not info.is_empty() and info.slot == index, "Remote tab resolves its namespaced subtab ID"): return
	var first := int(info.row[0])
	client.host.select_workspace(first)
	remote_bar._refresh()
	var right := InputEventMouseButton.new()
	right.button_index = MOUSE_BUTTON_RIGHT
	right.pressed = true
	remote_bar.tabs._tab_input(first, remote_bar.tabs.buttons[first], right)
	check(preload("res://scenes/PopupChrome.gd").is_open(remote_bar.window_menu) and remote_bar.window_menu.get_item_text(remote_bar.window_menu.get_item_index(10 + index)).contains(remote_title), "Remote right-click menu includes the full pinned title")
	preload("res://scenes/PopupChrome.gd").close(remote_bar.window_menu)
	remote_bar._choose_menu_item(10 + index)
	if not await until(func(): return client.host.workspace_layout.active == remote_id and remote_bar.tabs.buttons.has(remote_id), "Remote picker selects the populated sibling"): return
	check(remote_bar.tabs.buttons[remote_id].tooltip_text.contains(remote_title), "Remote tooltip retains the full title")
	var first_family: Array = transport.topology.workspace_state.subtabs.families[0]
	var first_anchor := int(first_family[0])
	remote_bar._choose_slot(first_anchor, index)
	check(vacant(client.host) and client.host.session_tabs().size() >= 2, "Federated empty Main View keeps the server’s tab strip")
	remote_bar._choose_slot(client.host.workspace_layout.active, 0)
	check(client.host.workspace_layout.active == first_anchor, "Remote empty Main View returns to its populated sibling")
	remote_window.queue_free()

func verify_session_switch(group: Node) -> bool:
	var original_session: String = group.workspace
	var primary_peer: Node = group.clients[0].connection
	var windows: Dictionary = group.windows.duplicate()
	var slots: Dictionary = group.assignments.duplicate()
	var secondary: Window = windows[1]
	var bounds := Rect2i(secondary.position, secondary.size)
	var delayed: Node = group.clients[1].connection
	delayed.set_process(false)
	var created: Dictionary = await primary_peer.request_action("session_new", {"name":"monitor-switch-target"})
	if not check(created.type != "error", "Create another session with its default monitor layout"): return false
	var destination: String = primary_peer.workspace
	var primary_ready := await until(func():
		var current: Node = root.get_meta(&"monitor_subtabs") if root.has_meta(&"monitor_subtabs") else null
		return current != null and current.workspace == destination and not current.get("switching_session") and primary_peer.session_view_ready(destination),
		"The primary applies the destination layout while the secondary connection is delayed")
	if is_instance_valid(delayed): delayed.set_process(true)
	if not primary_ready: return false
	var follows := func(session: String):
		var current: Node = root.get_meta(&"monitor_subtabs") if root.has_meta(&"monitor_subtabs") else null
		if current == null or current.workspace != session or current.windows != windows: return false
		for i in current.clients:
			var client: Node = current.clients[i]
			if not client.connection.session_view_ready(session) or not is_instance_valid(client.host): return false
			if current.families.is_empty() or client.host.workspace_layout.active != current.view_id(current.active, current.slot_for(i)): return false
			if preload("res://scenes/remote/SubtabView.gd").layout(client.connection.topology.workspace_state).get("positions", []).size() < windows.size(): return false
		return current.assignments == slots
	if not await until(func(): return follows.call(destination), "Both monitor views follow the new session"): return false
	app.mods._publish_sessions()
	app.mods.run(group.clients[1].host, "SelectSession", {"server":primary_peer.url, "session":original_session})
	if not await until(func(): return follows.call(original_session), "Selecting a session from a secondary monitor brings all views back"): return false
	if not check(secondary.visible and Rect2i(secondary.position, secondary.size) == bounds and not group.clients[1].primary_presentation,
		"The same secondary window keeps its position, size and subtab"): return false
	if not await verify_remote_reattach(primary_peer, original_session, destination): return false
	var killed: Dictionary = await primary_peer.request_action("session_kill", {"name": original_session})
	if not check(killed.type == "ack", "Close the active fixture session while another session is available"): return false
	if not await until(func(): return follows.call(destination) and delayed.connected,
		"Both existing monitor windows move to the fallback session when their session ends"): return false
	if not check(await app.open_session_window(group.clients[0].host), "Open an independent local session beside the monitor group"): return false
	var owner: Node
	for peer in get_nodes_in_group("shared_presentations"):
		if peer != group.clients[0] and peer not in group.clients.values() and peer.settings.get("shared_local", false): owner = peer
	if not await until(func(): return is_instance_valid(owner) and is_instance_valid(owner.host) and owner.connection.workspace != destination, "Independent fixture session is presented"): return false
	var separate_window: Window = owner.get_window()
	preload("res://scenes/MonitorSubtabs.gd").toggle(owner.host)
	var closing: Node = separate_window.get_meta(&"monitor_subtabs")
	if not await until(func(): return closing.clients.has(1) and is_instance_valid(closing.clients[1].host), "The separate session also has two monitor windows"): return false
	var window_ref: WeakRef = weakref(separate_window)
	var companion_ref: WeakRef = weakref(closing.windows[1])
	# Hold the regroup reply until the session has closed, as on a slow connection.
	var source: Node = closing.clients[1]
	closing.select_subtab(closing.windows[1], closing.active, 0)
	if not await until(func(): return not source.host.pane_focus.is_empty(), "The secondary presents the pane to regroup"): return false
	source.connection.set_process(false)
	var source_key: String = source.host.pane_focus
	closing.move_group(source.host, source_key, 1)
	if not check(closing.transferring, "A regroup request is in flight when the monitor session ends"): return false
	await primary_peer.request_action("session_kill", {"name": owner.connection.workspace})
	if not await until(func(): return not owner.connection.connected, "Closing the session detaches its primary during the outstanding regroup"): return false
	source.connection.set_process(true)
	return await until(func(): return window_ref.get_ref() == null and companion_ref.get_ref() == null and follows.call(destination),
		"A group with no available fallback retires both windows after regroup finishes")

func verify_remote_reattach(local: Node, first: String, second: String) -> bool:
	var opened: Dictionary = await local.request_action("remote_access", {"enabled": true, "address": "127.0.0.1:0"})
	if not check(opened.type == "ack", "Enable remote access on the fixture server"): return false
	var descriptor: Dictionary = JSON.parse_string(FileAccess.get_file_as_string(OS.get_environment("GRAFFITTY_SERVER_DESCRIPTOR")))
	var window := Window.new()
	root.add_child(window)
	window.show()
	var client := preload("res://scenes/remote/RemoteClient.gd").new()
	client.managed = true
	client.settings = {"url": descriptor.url, "token": descriptor.token, "initial_session": first, "startup_world": "flat-2d"}
	window.add_child(client)
	if not await until(func(): return is_instance_valid(client.host) and client.connection.session_view_ready(first), "Remote primary attaches to the first session"): return false
	preload("res://scenes/MonitorSubtabs.gd").toggle(client.host)
	var group: Node = window.get_meta(&"monitor_subtabs")
	if not await until(func(): return group.clients.has(1) and group.clients[1].connection.session_view_ready(first), "Remote secondary attaches to the first session"): return false
	var secondary: Node = group.clients[1].connection
	await client.connection.request_action("session_switch", {"name": second})
	if not await until(func(): return not group.switching_session and secondary.session_view_ready(second), "Remote group visits the second session"): return false
	secondary.set_process(false)
	secondary._network_failed("fixture connection dropped")
	await client.connection.request_action("session_switch", {"name": first})
	if not await until(func(): return not group.switching_session and group.workspace == first, "Remote primary switches back while its secondary is offline"): return false
	secondary.set_process(true)
	var followed := await until(func(): return secondary.connected and secondary.session_view_ready(first) and group.workspace == first,
		"Reconnecting secondary follows the selected session without moving the primary back")
	if not followed: return false
	await client.connection.request_action("session_new", {"name": "temporary-monitor-session"})
	var temporary: String = client.connection.workspace
	if not await until(func(): return not group.switching_session and secondary.session_view_ready(temporary), "Both remote monitors visit a temporary session"): return false
	secondary.set_process(false)
	secondary._network_failed("fixture connection dropped")
	await client.connection.request_action("session_switch", {"name": second})
	await client.connection.request_action("session_kill", {"name": temporary})
	var restored: Array[String] = []
	secondary.session_switched.connect(func():
		if secondary.session_restored: restored.append(secondary.workspace))
	secondary.set_process(true)
	var redirected := await until(func(): return restored.has(first) and secondary.session_view_ready(second) and group.workspace == second,
		"An automatic fallback after the old session was deleted follows the group's selected session")
	group.stop()
	window.queue_free()
	await process_frame
	return redirected

func tr_monitor(index: int) -> String:
	return TranslationServer.translate("Monitor %d") % (index + 1)

func vacant(owner: Node) -> bool:
	return is_instance_valid(owner) and owner.layout_root.visible and owner.workspace_layout.tab(owner.workspace_layout.active).has("slot_anchor") and owner.workspace_view.tab_bar.is_visible_in_tree()

func start_pane_drag(canvas: Control, key: String, screen: Vector2) -> Control:
	var returning: Control = canvas.panes[key]
	returning.begin_header_drag(canvas.canvas_root.get_global_transform() * (returning.layout_rect().position + Vector2(30, 12)))
	returning._dragging = true
	canvas.moving = key
	returning._drag_to(screen, Vector2.ZERO)
	return returning

func hover_drop(group: Node, source: Control, receiver: Control, key: String, family: int, slot: int, companion := "", hidden := "", cancel := false) -> bool:
	var original_family: int = group.active
	var original_tab: int = source.host.workspace_layout.active
	var tab: int = group.view_id(family, slot)
	var button: Button = receiver.tab_bar.tabs.buttons[tab]
	var pane: Control = source.panes[key]
	var original_size := pane.layout_rect().size as Vector2
	pane.begin_header_drag(source.canvas_root.get_global_transform() * (pane.layout_rect().position + Vector2(30, 12)))
	pane._dragging = true
	source.moving = key
	await wait(.35)
	receiver.tab_bar.tabs.ensure_control_visible(button)
	await process_frame
	var screen := preload("res://scenes/ScreenSpace.gd").of(button, button.size * .5)
	pane._drag_to(screen, Vector2.ZERO)
	var deadline := Time.get_ticks_msec() + 4000
	while group.active != family and Time.get_ticks_msec() < deadline:
		await process_frame
		var center := preload("res://scenes/ScreenSpace.gd").of(button, button.size * .5)
		if center.distance_to(screen) > 1.0:
			screen = center
			pane._drag_to(screen, Vector2.ZERO)
	if not check(group.active == family, "Hover opens destination " + group.slot_title(family, slot)): return false
	var area: Rect2 = receiver.viewport_content_rect()
	for fraction in [Vector2(.8, .8), Vector2(.2, .8), Vector2(.5, .5)]:
		screen = preload("res://scenes/ScreenSpace.gd").of(receiver, area.position + area.size * fraction)
		if app._window_at(screen) == receiver.host: break
	pane._drag_to(screen, Vector2.ZERO)
	var live: Node2D = app.live_pane_drag
	if not check(is_instance_valid(live) and live.rectangles[key].size.is_equal_approx(original_size), "Held pane keeps its original dimensions over the destination"): return false
	var plan: Dictionary = app.drag.zone.layout_plan
	if not hidden.is_empty():
		if not check(hidden in plan.incoming and not live.rectangles.has(hidden), "Hidden child travels in the group and stays invisible during preview"): return false
	if cancel:
		var escape := InputEventKey.new()
		escape.keycode = KEY_ESCAPE
		escape.pressed = true
		pane._input(escape)
		return check(app.drag.is_empty() and group.active == original_family and source.host.workspace_layout.containing(key) == original_tab and source.host.workspace_layout.containing(hidden) == original_tab, "Escape after tab hover restores the original family and both group members")
	if not companion.is_empty():
		var tiled := preload("res://scenes/WorkspaceLayout.gd").tile_keys(plan.tree.tiles)
		if not check(tiled.size() == 2 and key in tiled and companion not in tiled, "Only the dragged group member joins the existing Main View tile"): return false
		var neighbor: Rect2 = plan.rectangles[tiled[0] if tiled[0] != key else tiled[1]]
		var anchor: Rect2 = plan.rectangles[key]
		if not check(anchor.size.is_equal_approx(neighbor.size), "The incoming and existing tiles each get half of Main View"): return false
		var offset: Vector2 = live.rectangles[companion].position - live.rectangles[key].position
		if not check((plan.rectangles[companion].position - anchor.position).is_equal_approx(offset), "Floating companion retains its offset from the snapped pane"): return false
	if plan.tree.get("tiling", false) and receiver.content_rect().has_point(plan.point):
		if not check(receiver.layout_preview.visible and receiver.layout_preview.rectangles.get(key, Rect2()).is_equal_approx(plan.rectangles[key]), "Blue tile highlight shows where the held pane will land"): return false
	source.pointer_screen = screen
	var release := InputEventMouseButton.new()
	release.button_index = MOUSE_BUTTON_LEFT
	pane._input(release)
	if not await until(func(): return not group.transferring and group.active == family and receiver.host.workspace_layout.containing(key) == group.view_id(family, slot) and receiver.pane_rects.has(key), "Dropped pane belongs to " + group.slot_title(family, slot)): return false
	if not hidden.is_empty():
		var dest: Dictionary = receiver.host.workspace_layout.tab(receiver.host.workspace_layout.containing(key))
		var child: Dictionary = receiver.host.workspace_layout.find(dest.tree, hidden)
		if not check(not child.is_empty() and not child.shown, "Hidden child arrives with its parent and remains hidden"): return false
	if not companion.is_empty():
		# Floating-pane physics may separate overlapping panes immediately after
		# the drop. Check the committed rectangles before that local simulation.
		var snapshot: Dictionary = receiver.host.session_backend.connection.topology.workspace_state
		var tab_id: int = receiver.host.workspace_layout.containing(key)
		var saved: Dictionary = preload("res://scenes/session/ServerWorkspace.gd").decode_tab(tab_id, snapshot.layout.tabs[str(tab_id)])
		var committed := {}
		preload("res://scenes/WorkspaceLayout.gd").arrange(saved.tree, receiver.content_rect(), committed)
		if not check(committed[key].is_equal_approx(plan.rectangles[key]) and committed[companion].is_equal_approx(plan.rectangles[companion]), "Server commits both rectangles from the group preview"): return false
		return await until(func(): return receiver.pane_rects.get(key, Rect2()).is_equal_approx(plan.rectangles[key]) and receiver.pane_rects.get(companion, Rect2()).is_equal_approx(plan.rectangles[companion]), "Committed group matches both the split and the floating companion preview")
	return true

func release_on(canvas: Control, key: String, screen: Vector2) -> Rect2:
	var returning := start_pane_drag(canvas, key, screen)
	var plan: Dictionary = app.drag.get("zone", {}).get("layout_plan", {})
	if not plan.has("rectangles"): return Rect2()
	var preview: Rect2 = plan.rectangles[key]
	canvas.pointer_screen = screen
	var release := InputEventMouseButton.new()
	release.button_index = MOUSE_BUTTON_LEFT
	returning._input(release)
	return preview

func canvas_pixel(view: Control, point: Vector2) -> Color:
	var texel: Vector2 = view.canvas.get_final_transform() * (view.canvas_root.get_global_transform_with_canvas() * point)
	var image: Image = view.canvas.get_texture().get_image()
	if not Rect2(Vector2.ZERO, image.get_size()).has_point(texel): return Color.TRANSPARENT
	return image.get_pixelv(Vector2i(texel))

func verify_live_drag(source: Control, target: Control, key: String, browser: String, pointer: Vector2) -> bool:
	if not await until(func(): return source.panes.has(key) and source.panes.has(browser) and source.host.sessions.has(PaneAddress.id(key)), "Source has drawn both pane surfaces before the live drag"): return false
	var pane: Control = source.panes[key]
	var term: Control = source.host.sessions[PaneAddress.id(key)].term
	var sample: Vector2 = pane.body.position + Vector2(56, 98)
	for cancel in ["escape", "desktop"]:
		var held := start_pane_drag(source, key, pointer)
		await wait(.12)
		var live: Node2D = app.live_pane_drag
		if not check(is_instance_valid(live) and live.carried.has(pane) and live.carried.has(source.panes[browser]), "Both live pane surfaces follow the drag"): return false
		if not check(live.carried.keys().any(func(item): return item.has_meta(&"wire_pane")), "Connected group carries its rendered wire"): return false
		var rect: Rect2 = live.rectangles[key]
		var at := rect.position + rect.size * sample / pane.size
		for color in [Color.MAGENTA, Color.GREEN]:
			var rgb := "255;0;255" if color == Color.MAGENTA else "0;255;0"
			term.send_text("printf '\\033[48;2;" + rgb + "m\\033[2J\\033[0m\\033[H'\r")
			if not await until(func(): return same_ink(canvas_pixel(target, at), color), "Held destination renders changed pane pixels %s" % color): return false
			if not check(not same_ink(canvas_pixel(source, pane.get_transform() * sample), color), "Source has no second copy during drag"): return false
		if cancel == "escape":
			var escape := InputEventKey.new()
			escape.keycode = KEY_ESCAPE
			escape.pressed = true
			held._input(escape)
		else:
			var desktop := Vector2(-100000, -100000)
			held._drag_to(desktop, Vector2.ZERO)
			source.pointer_screen = desktop
			var up := InputEventMouseButton.new()
			up.button_index = MOUSE_BUTTON_LEFT
			held._input(up)
		await wait(.12)
		if not check(not pane.in_drag_preview and app.drag.is_empty() and source.host.workspace_layout.containing(key) >= 0 and vacant(target.host), "Cancel on %s leaves the group in its source" % cancel): return false
		if not check(same_ink(canvas_pixel(source, pane.get_transform() * sample), Color.GREEN), "Cancel on %s redraws the original surface" % cancel): return false
	var desktop := Vector2(-100000, -100000)
	var direct := start_pane_drag(source, key, desktop)
	if not check(pane.in_drag_preview and not app.live_pane_drag.visible, "Crossing directly onto the desktop hides the source group"): return false
	direct.abort_drag()
	if not check(not pane.in_drag_preview and app.drag.is_empty(), "Cancelling on the desktop restores the source"): return false
	term.send_text("printf '\\033[2J\\033[H'\r")
	return true

func same_ink(actual: Color, expected: Color) -> bool:
	return actual.a > .7 and Vector3(actual.r, actual.g, actual.b).distance_to(Vector3(expected.r, expected.g, expected.b)) < .4
