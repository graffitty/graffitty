extends Node
## One workspace owns input, transport and the compositor. Each native output
## samples a rectangle of that compositor in the same logical coordinates.
const Paths := preload("res://graffitty/paths.gd")
const Dock := preload("res://scenes/ListDockSpace.gd")
const Scale := preload("res://scenes/WindowScale.gd")
var owner_window: Window
var host: Node
var windows := {}
var rectangles := {}
var bounds := Rect2()
var primary := -1
var config := ConfigFile.new()
var profile := ""
var placement_offsets := {}
var last_positions := {}
var editor: Window
var app: Node
var topology: Array
var timer := Timer.new()

static func open(source: Node) -> void:
	var source_window: Window = source.get_window()
	if source_window.has_meta(&"monitor_subtabs"):
		var subtabs: Node = source_window.get_meta(&"monitor_subtabs")
		var owner: Node = subtabs.clients[subtabs.primary].host
		if is_instance_valid(owner): subtabs.tree_exited.connect(open.bind(owner), CONNECT_ONE_SHOT | CONNECT_DEFERRED)
		subtabs.stop()
		return
	var existing := source.get_tree().get_first_node_in_group(&"monitor_extension_group")
	if is_instance_valid(existing) and not existing.is_queued_for_deletion():
		existing.arrange()
		return
	var window: Window = source.get_window()
	if window.has_meta(&"monitor_extension"):
		window.get_meta(&"monitor_extension").arrange()
		return
	var group: Node = load("res://scenes/MonitorExtension.gd").new()
	group.owner_window = window
	group.app = source.application
	group.host = source
	window.add_child(group)
	group.start()

func screens() -> Array:
	var result := []
	for index in DisplayServer.get_screen_count():
		result.append(Rect2i(DisplayServer.screen_get_position(index), DisplayServer.screen_get_size(index)))
	return result

func path() -> String:
	return Paths.stdpath("state").path_join("monitor-arrangement.cfg")

func start() -> void:
	topology = screens()
	if topology.size() < 2:
		queue_free()
		return
	preload("res://scenes/MonitorTitle.gd").watch(owner_window)
	primary = owner_window.current_screen
	profile = str(topology.hash()) + "-" + str(primary)
	config.load(path())
	placement_offsets = config.get_value(profile, "window_offsets", {})
	add_to_group(&"monitor_extension_group")
	owner_window.set_meta(&"monitor_extension", self)
	for index in topology.size():
		if index == primary: continue
		var window := Window.new()
		window.visible = false
		window.force_native = true
		window.title = tr("Monitor Extension")
		window.initial_position = Window.WINDOW_INITIAL_POSITION_ABSOLUTE
		var usable := DisplayServer.screen_get_usable_rect(index)
		window.size = (Vector2(usable.size) * 0.8).round()
		var origin := usable.position + (usable.size - window.size) / 2
		window.position = origin
		windows[index] = window
		window.set_meta(&"monitor_extension", self)
		window.set_meta(&"monitor_dock_state_path", Paths.stdpath("state").path_join("monitor-docks-%s-%d.json" % [profile, index]))
		add_child(window)
		window.current_screen = index
		window.position = origin
		if app.agent_attention != null: app.agent_attention.watch_window(window)
		window.show()
		preload("res://scenes/MonitorTitle.gd").watch(window).assigned_screen = index
		Scale.watch(window, app.ui_scale)
		var surface := Output.new()
		surface.group = self
		surface.index = index
		window.add_child(surface)
		surface.set_anchors_and_offsets_preset(Control.PRESET_FULL_RECT)
		window.close_requested.connect(stop)
		window.size_changed.connect(refresh.call_deferred)
		window.dpi_changed.connect(refresh.call_deferred)
	owner_window.size_changed.connect(refresh.call_deferred)
	timer.wait_time = 1.0
	timer.timeout.connect(_check_outputs)
	add_child(timer)
	timer.start()
	refresh_backdrops()
	refresh()
	for panel in Dock.for_window(owner_window).panels.duplicate(): restore_panel(panel)
	arrange.call_deferred()

func _check_outputs() -> void:
	if is_queued_for_deletion(): return
	if screens() != topology:
		stop()
		return
	var next: Node
	for candidate in app.hosts:
		if candidate.get_window() == owner_window and is_instance_valid(candidate.layout_root) and candidate.layout_root.is_visible_in_tree():
			next = candidate
			break
	if next != host:
		_reset_host()
		host = next
		refresh_backdrops()
		for window: Window in windows.values(): window.get_child(0).queue_redraw()
	refresh()

func _reset_host() -> void:
	if not is_instance_valid(host) or not is_instance_valid(host.world_container): return
	host.monitor_bounds = Rect2()
	host.world_container.position = Vector2.ZERO
	host._fit_world_viewport()
	if is_instance_valid(host.workspace_view):
		var previous: Rect2 = host.workspace_view.get_global_rect()
		host.workspace_view.set_anchors_and_offsets_preset(Control.PRESET_FULL_RECT)
		host.workspace_view.keep_screen_position(previous)
		_anchor_chrome(host.workspace_view, Rect2(Vector2.ZERO, host.layout_root.size))

func _anchor_chrome(view: Control, area: Rect2) -> void:
	var bar: Control = view.tab_bar
	bar.offset_left = area.position.x
	bar.offset_right = area.end.x - view.size.x
	bar.position.y = area.position.y
	view.toolbar.position.x = area.position.x + 8
	view._sync_foreground_clip()

# Godot reports resizes and DPI changes, but a native window can move without either.
func _process(_delta: float) -> void:
	if not is_instance_valid(owner_window) or is_queued_for_deletion(): return
	var moved := false
	for index in topology.size():
		var window := window_for(index)
		if window == null: continue
		if last_positions.get(index) != window.position:
			last_positions[index] = window.position
			moved = true
	if moved: refresh()

func refresh_backdrops() -> void:
	if not is_instance_valid(host) or host.desktop_blur == null: return
	for window: Window in windows.values():
		window.transparent = owner_window.transparent
		window.transparent_bg = owner_window.transparent_bg
		host.desktop_blur.apply_to(window)

## Align touching display edges in workspace units, including a lower-density
## display to the left or above the main display.
func desktop_origin(window: Window) -> Vector2:
	var screen := window.current_screen
	var base := DisplayServer.screen_get_position(owner_window.current_screen)
	var origin := DisplayServer.screen_get_position(screen)
	var extent := DisplayServer.screen_get_size(screen)
	var relative := Vector2(origin - base) / owner_window.content_scale_factor
	for axis in 2:
		if origin[axis] + extent[axis] <= base[axis]:
			relative[axis] += extent[axis] * (1.0 / owner_window.content_scale_factor - 1.0 / window.content_scale_factor)
	return relative + Vector2(window.position - origin) / window.content_scale_factor

func refresh() -> void:
	if is_queued_for_deletion() or not owner_window.has_meta(&"monitor_extension"): return
	if not is_instance_valid(host) or not is_instance_valid(host.workspace_view): return
	var current := {}
	var primary_size: Vector2 = host.layout_root.size
	current[primary] = Rect2(Vector2.ZERO, primary_size)
	var main_origin := desktop_origin(owner_window)
	for index in windows:
		var window: Window = windows[index]
		var surface: Control = window.get_child(0)
		surface.material = host.world_container.material
		var origin := desktop_origin(window) - main_origin
		if DisplayServer.get_name() == "Wayland":
			# Wayland leaves top-level positions to the compositor.
			origin = Vector2(topology[index].position - topology[primary].position) / owner_window.content_scale_factor
		current[index] = Rect2(origin + Vector2(placement_offsets.get(index, Vector2.ZERO)), window.get_visible_rect().size)
	var total := Rect2(Vector2.ZERO, primary_size)
	for rect: Rect2 in current.values(): total = total.merge(rect)
	var view: Control = host.workspace_view
	if current == rectangles and host.monitor_bounds == total and view.position == total.position and view.size == total.size: return
	rectangles = current
	bounds = total
	host.monitor_bounds = total
	host.world_container.position = total.position
	var previous := view.get_global_rect()
	view.position = total.position
	view.size = total.size
	view.keep_screen_position(previous)
	_anchor_chrome(view, Rect2(-total.position, primary_size))
	host._fit_world_viewport()
	host._refresh_workspace_layout()
	for window: Window in windows.values(): window.get_child(0).queue_redraw()
	if is_instance_valid(editor): editor.board.queue_redraw()

func arrange() -> void:
	if is_queued_for_deletion(): return
	if is_instance_valid(editor):
		editor.grab_focus()
		return
	editor = preload("res://scenes/MonitorArrangement.gd").new()
	editor.group = self
	owner_window.add_child(editor)
	editor.popup_centered_clamped(Vector2i(Vector2(760, 420) * editor.content_scale_factor), 0.9)

func window_for(index: int) -> Window:
	return owner_window if index == primary else windows[index]

func output_at(screen_point: Vector2) -> Control:
	var top := DisplayServer.get_window_at_screen_position(Vector2i(screen_point))
	if top == owner_window.get_window_id(): return null
	for window: Window in windows.values():
		if window.get_window_id() == top: return window.get_child(0)
	# A floating dock being dragged can cover the destination.
	for index in windows:
		var window: Window = windows[index]
		if window.visible and window.mode != Window.MODE_MINIMIZED and Rect2(Vector2(window.position), Vector2(window.size)).has_point(screen_point):
			return window.get_child(0)
	return null

func has_focused_output() -> bool:
	for window: Window in windows.values():
		if window.visible and window.has_focus(): return true
	return false

func visible_areas() -> Array[Rect2]:
	var result: Array[Rect2] = []
	for index in windows:
		var window: Window = windows[index]
		if not window.visible or window.mode == Window.MODE_MINIMIZED: continue
		var area: Rect2 = rectangles.get(index, Rect2())
		area.position -= bounds.position
		if window.has_meta(&"list_dock_space"):
			var inset: Vector4 = window.get_meta(&"list_dock_space")._reserved
			area = area.grow_individual(-inset.x, -inset.z, -inset.y, -inset.w)
		if area.has_area(): result.append(area)
	return result

func owns_window(id: int) -> bool:
	for window: Window in windows.values():
		if window.get_window_id() == id: return true
	return false

func move_panel(panel: Control, target: Window, remember := true, plan := {}) -> bool:
	var dest := Dock.for_window(target)
	var source: Control = panel.space
	if source == dest: return true
	var side: String = panel.side if not panel.side.is_empty() else panel.dialog.default_dock_side()
	if plan.is_empty(): plan = dest.plan(panel, dest.bounds().get_center(), side)
	if plan.is_empty(): return false
	panel.transfer_to(dest)
	dest.commit(panel, plan)
	if remember and not panel.dialog.persistence_key.is_empty():
		var index := primary if target == owner_window else int(windows.find_key(target))
		config.set_value(profile, "panel-" + panel.dialog.persistence_key, index)
		config.save(path())
	return true

func restore_panel(panel: Control) -> void:
	if is_queued_for_deletion() or not is_instance_valid(panel) or panel.dialog.persistence_key.is_empty(): return
	var index = config.get_value(profile, "panel-" + panel.dialog.persistence_key, primary)
	if windows.has(index): move_panel(panel, windows[index], false)

func stop() -> void:
	if is_queued_for_deletion(): return
	timer.stop()
	owner_window.remove_meta(&"monitor_extension")
	queue_free()
	for window: Window in windows.values():
		if window.has_meta(&"list_dock_space"):
			for panel in window.get_meta(&"list_dock_space").panels.duplicate():
				if not move_panel(panel, owner_window, false):
					# A display can disappear after the principal window was squeezed.
					# Keep ownership on the surviving window even when a slot cannot fit.
					var destination := Dock.for_window(owner_window)
					panel.transfer_to(destination)
					if not destination.dock_default(panel, panel.dialog.default_dock_side()):
						panel.dialog.float_native()
		window.hide()
	if is_instance_valid(editor): editor.queue_free()
	_reset_host()

class Output extends Control:
	var group: Node
	var index: int
	func _ready() -> void:
		focus_mode = Control.FOCUS_CLICK
		mouse_force_pass_scroll_events = false

	func _draw() -> void:
		if not is_instance_valid(group.host) or not group.host.presentation_active or not group.rectangles.has(index): return
		var vp: SubViewport = group.host.world_viewport
		var rect: Rect2 = group.rectangles[index]
		var factor: Vector2 = Vector2(vp.size) / group.bounds.size.max(Vector2.ONE)
		var src := Rect2((rect.position - group.bounds.position) * factor, rect.size * factor)
		draw_texture_rect_region(vp.get_texture(), Rect2(Vector2.ZERO, size), src)

	func view_point(local: Vector2) -> Vector2:
		return group.rectangles[index].position - group.bounds.position + local

	func _gui_input(event: InputEvent) -> void:
		if not is_instance_valid(group.host) or not group.host.presentation_active or not group.rectangles.has(index): return
		var view: Control = group.host.workspace_view
		if not is_instance_valid(view): return
		if event is InputEventKey:
			group.owner_window.push_input(event.duplicate(), true)
			accept_event()
		elif event is InputEventMouse or event is InputEventGesture:
			if event is InputEventMouseButton and event.pressed: grab_focus()
			var forwarded := event.duplicate()
			forwarded.set_meta(&"monitor_screen_point", preload("res://scenes/ScreenSpace.gd").of(self, event.position))
			forwarded.position = view.pointer.get_transform().affine_inverse() * view_point(event.position)
			if forwarded is InputEventMouse: forwarded.global_position = forwarded.position
			if not view.tile_resize.is_empty():
				forwarded.position = view.get_global_transform_with_canvas() * view_point(event.position)
				view._input(forwarded)
			else:
				view._forward_pointer(forwarded)
			mouse_default_cursor_shape = view.pointer.mouse_default_cursor_shape
			accept_event()
