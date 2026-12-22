extends "res://tests/terminal_space_smoke.gd"
## Real workspace and camera integration; no GPU or native focus required.

class ObservedHost extends TestHost:
	func _configure_terminal_space(presenter: Node) -> void:
		presenter.terminal_space_scene = preload("res://tests/fixtures/ObservedTerminalSpace.tscn")
		super._configure_terminal_space(presenter)

func settle_layout() -> void:
	for i in 5: await process_frame

## Wait for the expansion motion to land. It eases toward rest and only snaps
## exactly on the view's first frame past 16 steps of 20 ms, so a timer of the
## same length can sample it a frame early. Returns false if it never lands.
func land_expansion(view: Control, key: String) -> bool:
	for i in 240:
		if not view.animating_expansion(key): return true
		await process_frame
	return false

## A real left click at the centre of `key`'s tile, pushed through the
## viewport as the OS delivers it to every pane's _input and the GUI.
func click_tile(view: Control, key: String) -> void:
	var centre: Vector2 = view.pane_rects[key].get_center()
	var at: Vector2 = view.get_viewport().canvas_transform * (view.canvas_root.get_global_transform() * centre)
	for pressed in [true, false]:
		var event := InputEventMouseButton.new()
		event.button_index = MOUSE_BUTTON_LEFT
		event.pressed = pressed
		event.button_mask = MOUSE_BUTTON_MASK_LEFT if pressed else 0
		event.position = at
		event.global_position = at
		view.get_viewport().push_input(event)
	await process_frame
	await process_frame

## Every input filter a covered tile gets (pane, header, Expand hit, status
## strip, canvas pick) is back to normal once nothing covers `key`.
func check_input_reset(view: Control, key: String, rect: Rect2, label: String) -> void:
	var pane: Control = view.panes[key]
	var header: Control = pane.header
	var strip: Control = view.status_strips.get(key)
	check(not view.covered_tile(key) and pane.mouse_behavior_recursive == Control.MOUSE_BEHAVIOR_INHERITED, "%s: the tile takes input" % label)
	check(not header.covered and header.mouse_behavior_recursive == Control.MOUSE_BEHAVIOR_INHERITED and header.view.mouse_filter == Control.MOUSE_FILTER_STOP
		and (header.expand_hit == null or not header.expand_hit.visible), "%s: its whole header is live again" % label)
	check(strip == null or (strip.mouse_behavior_recursive == Control.MOUSE_BEHAVIOR_INHERITED and not (strip.get_parent() is CanvasGroup)), "%s: its status strip takes input" % label)
	check(view.window_at(rect.get_center()) == key and pane.modulate.a == 1.0 and pane.texture.material.get_shader_parameter("tile_glass").y == 0.0, "%s: the canvas picks it, without glass" % label)

func run() -> void:
	var host := ObservedHost.new()
	root.add_child(host)
	await create_timer(0.5).timeout
	var view: Control = host.workspace_view
	var key: String = host.pane_focus
	host.session_model(host.active_session_id).pin_title("Stationary workspace")
	var group: Dictionary = host.workspace_layout.tab(host.workspace_layout.active)
	group.tree["physics"] = false
	host.world.fx_enabled = false
	host.world._settle_camera_at_rest()
	host.world._apply_camera_fx()
	await settle_layout()
	check(not view.is_processing(), "Workspace has no idle presentation polling loop")
	var before: Array = view.counters()
	for i in 20:
		host.world._apply_camera_fx()
		await process_frame
	check(view.link_updates == before[1] and view.raster_updates == before[2], "Stationary camera never reprojects links or reconciles the raster")
	# Resource samples may legitimately update the status text. Freeze just that
	# external source to isolate unchanged chrome from periodic telemetry.
	for source in view._status_sources.values():
		source.snapshot_changed.disconnect(view._resource_status_changed.bind(key))
	view._status_sources.clear()
	await settle_layout()
	before = view.counters()
	for i in 10: await process_frame
	check(view.counters() == before, "Unchanged workspace performs zero header/link/raster reconciliation")
	host.session_model(host.active_session_id).pin_title("Changed while the camera is still")
	await settle_layout()
	check(view.pane_titles[key].text == "Changed while the camera is still", "Session title event refreshes the projected title at rest")
	check(view.link_updates == before[1], "Title changes do not rebuild graph or chromium links")
	before = view.counters()
	view.overview = true
	view.navigation_center = view.size * 0.5
	view.navigation_zoom = 0.55
	view._apply_navigation()
	await settle_layout()
	check(view.link_updates > before[1] and view.status_strips.has(key), "Navigation updates projected links and compact resource strips")
	var decoration := Control.new()
	view.canvas_root.add_child(decoration)
	view.canvas_root.move_child(decoration, 0)
	var status_before: int = view.status_layout_updates
	view._invalidate_headers()
	await settle_layout()
	check(view.status_layout_updates == status_before, "Decorative siblings do not reflow status strips")
	view.raise_window(key)
	view._invalidate_headers()
	await settle_layout()
	check(view.status_layout_updates == status_before, "Raising the only pane past decoration does not reflow status strips")
	decoration.queue_free()
	var zoomed: Control = view.panes[key]
	view._pane_zoom.pulse(key, 10.0)
	view._pane_zoom.advance(1.0, key, 0.2, 0.8)
	view._pane_zoom.apply(zoomed, key, view.pane_rects[key], 1.1)
	var viewport := zoomed.get_viewport()
	var original_snap := viewport.gui_snap_controls_to_pixels
	for snap in [false, true]:
		viewport.gui_snap_controls_to_pixels = snap
		view._update_status_strips()
		var paint := zoomed.get_transform()
		if snap: paint.origin = (paint.origin + Vector2(.5, .5)).floor()
		var shown: Rect2 = paint * Rect2(Vector2.ZERO, zoomed.size)
		var owner: Rect2 = view._status_placements.get(key, {}).get("owner", Rect2())
		check(view.status_strips[key].visible and owner.is_equal_approx(view._status_navigation_transform() * shown), "Status follows painted pane during zoom with snapping %s" % snap)
	viewport.gui_snap_controls_to_pixels = original_snap
	view._reset_pane_zoom()
	view._update_status_strips()
	await settle_layout()
	before = view.counters()
	for i in 20: host.world.workspace_projection_changed.emit()
	await settle_layout()
	check(view.link_updates == before[1] + 1 and view.raster_updates == before[2] + 1, "Projection notifications in one frame coalesce into one reconciliation")
	before = view.counters()
	view.invalidate_during_header_update = true
	view._invalidate_headers()
	await settle_layout()
	check(view.link_updates == before[1] + 1 and not view._raster_dirty and not view._links_dirty, "Projection invalidation during a header pass is drained, not lost")
	var raster_before: Vector2i = view.canvas.size
	view.begin_navigation_render()
	view.navigation_zoom = 0.35
	view._apply_navigation()
	await settle_layout()
	check(view.canvas.size == raster_before, "Navigation holds its existing GPU allocation during the gesture")
	await create_timer(0.2).timeout
	check(view.canvas.size != raster_before and not view.holding_navigation_render_targets(), "Navigation expiry updates resolution once without continued camera motion")
	# Direct graph notifications must create provider sockets without a frame sync.
	var graph: Node = host.agent_api.graph
	graph.nodes[key] = {"node": key}
	graph.nodes[key]["manifest"] = preload("res://scenes/GraphPorts.gd").validate({"inputs": [{"id": "task"}], "outputs": [{"id": "result"}]}).manifest
	graph.changed.emit()
	check(view.agent_links.has_socket(key + "/task", false), "Graph changes immediately create advertised input sockets")
	var position: Vector2 = view.agent_links.port_center(key + "/task", false)
	view.navigation_center += Vector2(80, 35)
	view._apply_navigation()
	await settle_layout()
	check(not view.agent_links.port_center(key + "/task", false).is_equal_approx(position), "Camera movement reprojects existing graph sockets")
	position = view.agent_links.port_center(key + "/task", false)
	group.tree["tiling"] = false
	Layout.find(group.tree, key)["rect"] = Rect2(120, 180, 640, 400)
	view.refresh()
	await settle_layout()
	check(not view.agent_links.port_center(key + "/task", false).is_equal_approx(position), "Pane layout changes reproject graph sockets at rest")
	host.world.workspace_typed.emit()
	check(view.physics_typing and not view._typing_timer.is_stopped(), "Typing event pins its pane and starts an explicit expiry timer")
	await create_timer(0.5).timeout
	host.world.workspace_typed.emit()
	await create_timer(0.5).timeout
	check(view.physics_typing, "Later typing extends the pane hold")
	await create_timer(0.4).timeout
	check(not view.physics_typing and view._typing_timer.is_stopped(), "Typing expiry releases the pane without workspace frame polling")
	# The default or power-settings world can already be Flat 2D, and switching
	# to the current world replaces nothing: leave it first.
	if host.current_world_id() == "flat-2d":
		check(host.switch_world("flat-3d"), "Flat 3D installs before returning to Flat 2D")
		await create_timer(0.3).timeout
	var old_world: Node = host.world
	check(host.switch_world("flat-2d"), "Flat 2D installs with the same observed workspace")
	await create_timer(0.3).timeout
	check(view._projection_world == host.world and not is_instance_valid(old_world), "World replacement rebinds projection notifications")
	host.world.fx_enabled = false
	host.world._settle_camera_at_rest()
	host.world._apply_camera_fx()
	await settle_layout()
	before = view.counters()
	for i in 20:
		host.world._apply_camera_fx()
		await process_frame
	check(view.link_updates == before[1] and view.raster_updates == before[2], "Flat 2D also leaves stationary link/raster state asleep")
	position = view.agent_links.port_center(key + "/task", false)
	view.navigation_center += Vector2(90, 20)
	view._apply_navigation()
	await settle_layout()
	check(not view.agent_links.port_center(key + "/task", false).is_equal_approx(position), "Flat 2D camera changes update projected sockets")
	# A cancelled cross-tab transfer does not trigger a layout pass after it
	# clears moving. The tile must immediately release its temporary pane glass.
	view.show_main()
	view.toggle_tiling()
	var pane: Control = view.panes[key]
	var style: StyleBoxFlat = pane.get_theme_stylebox("panel")
	check(is_equal_approx(style.bg_color.a, host.world.terminal_config.background.alpha) and style.border_width_top == 0, "Flat main-area tile keeps configured glass and hides its outer frame")
	var before_transfer: Rect2 = pane.layout_rect()
	view.moving = key
	# _drag_to restores the original tiled rectangle before starting a transfer.
	view.set_window_rect(key, before_transfer)
	pane._pressed = true
	pane._dragging = true
	pane._transfer = true
	host.application.begin_pane_drag(host, pane, key)
	check(is_equal_approx(style.bg_color.a, host.world.terminal_config.background.alpha) and style.border_width_top == 1, "Moving tile gets its own glass and frame")
	host.application.cancel_drag()
	check(view.moving.is_empty() and not pane._dragging and is_equal_approx(style.bg_color.a, host.world.terminal_config.background.alpha) and style.border_width_top == 0, "Cancelling a transfer restores the tiled frame immediately without changing its glass")
	group = host.workspace_layout.tab(host.workspace_layout.active)
	host.ensure_workspace(987)
	group.tree = {"windows": [Layout.leaf(key), Layout.leaf("t987")], "tiling": true, "physics": false}
	view.refresh()
	await create_timer(0.35).timeout
	var tiled: Array[String] = Layout.main_keys(group.tree)
	check(tiled.size() == 2, "Two tiles ready for expansion")
	if tiled.size() == 2:
		var other: String = tiled[1] if key == tiled[0] else tiled[0]
		var before_expand: Rect2 = view.pane_rects[key]
		var other_rect: Rect2 = view.pane_rects[other]
		var font: int = pane._layout_font
		var socket: Vector2 = view.agent_links.port_center(key + "/result", true)
		pane._header_action(&"expand")
		await create_timer(0.32).timeout
		check(pane.size.x > before_expand.size.x and pane.scale == Vector2.ONE and pane._layout_font == font, "Expanded tile gains width without font magnification")
		check(view.window_at(other_rect.get_center()) == key and view.pane_rects[other] == other_rect, "Expansion wins input without rearranging siblings")
		# Covered tiles stay visible behind frosted glass (docs: everyday-use/workspaces.md#expand-a-tile).
		var covered: Control = view.panes[other]
		var covered_glass: Vector2 = covered.texture.material.get_shader_parameter("tile_glass")
		check(covered.visible and covered_glass.y > 0.0 and covered.modulate.a < 1.0 and covered.mouse_behavior_recursive == Control.MOUSE_BEHAVIOR_DISABLED and pane.modulate.a == 1.0, "Covered tile stays visible behind glass and cannot receive clicks")
		check(host.navigator.context(key).rects[key][2] == before_expand.size.x, "Navigation uses the unexpanded split")
		check(not view.agent_links.port_center(key + "/result", true).is_equal_approx(socket), "Expansion moves the graph endpoint")
		pane._header_action(&"expand")
		var restored: bool = await land_expansion(view, key)
		check(restored and Rect2(pane.position, pane.size).is_equal_approx(before_expand) and view.panes[other].texture.material.get_shader_parameter("tile_glass").y == 0.0, "Restore returns exact tile and clears blur")
		pane._header_action(&"expand")
		await create_timer(0.25).timeout
		host.focus_pane(other)
		# The restore runs the full expansion motion from wherever it was.
		var refocused: bool = await land_expansion(view, key)
		check(refocused and not group.tree.has("expanded") and view.panes[other].visible and view.panes[other].mouse_behavior_recursive == Control.MOUSE_BEHAVIOR_INHERITED and view.window_at(other_rect.get_center()) == other, "Selecting a different pane restores input and the split")
		check_input_reset(view, other, other_rect, "Selected mid-expansion")
		# Expand, then Restore with its button: the formerly covered tile takes a click.
		host.focus_pane(key)
		await settle_layout()
		pane._header_action(&"expand")
		await create_timer(0.1).timeout
		pane._header_action(&"expand")
		check(await land_expansion(view, key), "A restore interrupting the expansion lands")
		check_input_reset(view, other, other_rect, "Expanded then restored")
		await click_tile(view, other)
		check(host.pane_focus == other, "A click selects the formerly covered tile once restored")
		# Rapid interruptions, one frame apart: Expand, Restore, Expand again.
		host.focus_pane(key)
		await settle_layout()
		for i in 3:
			pane._header_action(&"expand")
			await process_frame
		check(group.tree.get("expanded", "") == key and view.covered_tile(other) and view.panes[other].mouse_behavior_recursive == Control.MOUSE_BEHAVIOR_DISABLED, "The third press expands again and covers the sibling")
		await click_tile(view, other)
		check(host.pane_focus == key and group.tree.get("expanded", "") == key, "A click on the covered tile neither selects it nor restores")
		# Cancel by selecting the covered tile mid-motion.
		host.focus_pane(other)
		check(await land_expansion(view, key), "The cancelled expansion lands")
		check_input_reset(view, other, other_rect, "Rapid expand, restore, expand, then select")
		host.focus_pane(key)
		await settle_layout()
		await click_tile(view, other)
		check(host.pane_focus == other, "After rapid interruptions a click still selects the formerly covered tile")
	host.queue_free()
	await process_frame
	await process_frame
	check(error_watch.errors.is_empty(), "No Godot lifecycle errors: %s" % [error_watch.errors])
	print("WORKSPACE_UPDATES_PASS" if failures.is_empty() else "WORKSPACE_UPDATES_FAIL")
	quit(0 if failures.is_empty() else 1)
