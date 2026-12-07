extends Control
## Slide live dock contents over the live workspace. Only the final dock
## reservation reaches the session that owns the terminal grid.
const STEP_SECONDS := 0.020
var _panels := []
var _main: ColorRect
var _view: Control
var _insets := Vector4.ZERO
var _visual := Vector4.ZERO
var _tween: Tween

signal finished

func capture(space: Control, initially_shown: bool) -> void:
	var bounds: Rect2 = space.bounds()
	position = bounds.position
	size = bounds.size
	clip_contents = true
	mouse_filter = Control.MOUSE_FILTER_STOP
	_insets = space._reserved
	_visual = _insets if initially_shown else Vector4.ZERO
	for host in space._window_hosts():
		if host.layout_root.is_visible_in_tree() and is_instance_valid(host.workspace_view):
			_view = host.workspace_view
			if not _view.overview: _capture_main()
			break
	for panel in space.panels:
		if panel.side.is_empty() or not panel.is_visible_in_tree(): continue
		# Move only the drawing parent. Reparenting the Control itself would
		# unregister the dock and interrupt its live content and subscriptions.
		var motion := Node2D.new()
		add_child(motion)
		RenderingServer.canvas_item_set_parent(panel.get_canvas_item(), motion.get_canvas_item())
		_panels.append([panel, motion, panel.side])

func _capture_main() -> void:
	_main = ColorRect.new()
	# Screen-texture copies force alpha to one. Draw the workspace canvas
	# into an RGBA viewport; the dock's separate CanvasLayer stays outside it.
	var window := get_viewport()
	var workspace := SubViewport.new()
	workspace.disable_3d = true
	workspace.gui_disable_input = true
	workspace.transparent_bg = window.transparent_bg
	workspace.use_hdr_2d = window.use_hdr_2d
	workspace.size = Vector2i(window.get_texture().get_size()).max(Vector2i.ONE)
	workspace.size_2d_override = Vector2i(window.get_visible_rect().size)
	workspace.size_2d_override_stretch = true
	workspace.world_2d = window.find_world_2d()
	workspace.render_target_update_mode = SubViewport.UPDATE_ALWAYS
	add_child(workspace)
	workspace.canvas_transform = window.canvas_transform
	var shader_material := ShaderMaterial.new()
	shader_material.shader = preload("res://scenes/dock_workspace_scale.gdshader")
	shader_material.set_shader_parameter("workspace", workspace.get_texture())
	_main.material = shader_material
	_main.mouse_filter = Control.MOUSE_FILTER_IGNORE
	add_child(_main)

func release_panels() -> void:
	if _tween: _tween.kill()
	if _main and is_instance_valid(_view): _view.set_dock_camera_travel(Vector4.ZERO)
	for item in _panels:
		if not is_instance_valid(item[0]): continue
		var panel: Control = item[0]
		if panel.is_inside_tree():
			RenderingServer.canvas_item_set_parent(panel.get_canvas_item(), panel.get_parent().get_canvas_item())
	_panels.clear()

func _main_rect(insets: Vector4) -> Rect2:
	return Rect2(Vector2(insets.x, insets.z), (size - Vector2(insets.x + insets.y, insets.z + insets.w)).max(Vector2.ONE))

func play(hidden: bool) -> void:
	if _tween: _tween.kill()
	var target := Vector4.ZERO if hidden else _insets
	if _main:
		var source := _main_rect(target)
		var viewport_size := get_viewport_rect().size
		var origin := get_global_transform_with_canvas() * source.position
		_main.material.set_shader_parameter("source_rect", Vector4(origin.x / viewport_size.x, origin.y / viewport_size.y, source.size.x / viewport_size.x, source.size.y / viewport_size.y))
	_draw_insets(_visual)
	_tween = create_tween()
	# Brood War glue menu timing. Interpolate between the 20 ms positions
	# so high-refresh displays preserve the motion without repeating frames.
	var start := _visual
	var outward_step := 1.0
	while start != target:
		var next := target
		for edge in 4:
			var distance := absf(target[edge] - start[edge])
			var step := outward_step if hidden else (distance if distance <= 3.0 else floorf(distance / 4.0))
			next[edge] = move_toward(start[edge], target[edge], maxf(step, 1.0))
		_tween.tween_method(_draw_insets, start, next, STEP_SECONDS)
		start = next
		outward_step *= 2.0
	_tween.tween_callback(func(): finished.emit())
	# Draw the new workspace at the old visual extent before moving the docks.
	if _main and DisplayServer.get_name() != "headless":
		var pending := _tween
		pending.pause()
		await RenderingServer.frame_post_draw
		if pending == _tween and pending.is_valid() and not is_queued_for_deletion():
			pending.play()

func _draw_insets(value: Vector4) -> void:
	_visual = value
	if _main and _main.visible:
		if is_instance_valid(_view) and _view.is_visible_in_tree() and not _view.overview:
			_view.set_dock_camera_travel(value * (_insets - value) / _insets.max(Vector4.ONE))
			var rect := _main_rect(value)
			_main.position = rect.position
			_main.size = rect.size
		else:
			if is_instance_valid(_view): _view.set_dock_camera_travel(Vector4.ZERO)
			_main.hide()
	var travel := _insets - value
	for item in _panels:
		var offset := Vector2.ZERO
		match item[2]:
			"left": offset.x = -travel.x
			"right": offset.x = travel.y
			"top": offset.y = -travel.z
			"bottom": offset.y = travel.w
		item[1].position = offset - position
