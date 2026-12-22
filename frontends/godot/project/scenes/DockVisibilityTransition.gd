extends Control
## Slide live dock contents over the stretched final workspace. Only the
## final dock reservation reaches the session that owns the terminal grid.
##
## Never present a half-updated workspace: while the workspace takes a new
## reservation, the screen keeps the frame it shows, docks included, until
## the server's `layout_applied` for this window's edits has arrived (the
## stream is ordered, so the reflowed terminals are already here). The slide
## then starts (or continues) with the reflowed workspace. HOLD_SECONDS only
## guards against an unresponsive server; each expiry is counted. Inside the
## moving main rect a stretched capture shows the workspace; outside, only
## the world backdrop shows, as in a resting dock gap.
const Layout := preload("res://scenes/WorkspaceLayout.gd")
## Longest hold for the server's `layout_applied` before the slide moves anyway.
## Above the server's usual reply (62-227 ms measured on Windows, debug and
## release): a slide that starts early shows the old grid, then the reflow.
const HOLD_SECONDS := 0.300
## Holds that ended on HOLD_SECONDS rather than on `layout_applied`.
static var hold_timeouts := 0
## A sliding frame samples before the session transport: a topology update
## later in the frame then lays out the newest docks, and its refresh stands
## in for the view's queued dock refresh (one layout and graph sync per frame).
const SLIDE_PROCESS_PRIORITY := -1
var _panels := []
var _main: ColorRect
var _backdrop: TextureRect
var _workspace: SubViewport
var _view: Control
var _insets := Vector4.ZERO
var _visual := Vector4.ZERO
## The reservation the captured workspace is laid out for.
var _layout := Vector4.ZERO
var _path: RefCounted
var _started_usec := 0
var _captured := false
## The reservation the slide ends at: none when hiding, the panels' layout
## when showing, folding or unfolding.
var _target := Vector4.ZERO
## A fold changes one sidebar's width, not the docks' visibility: the world
## camera keeps its eye.
var _fold := false
## The folding sidebar, and its edge (as a reservation) at the width its
## panels are laid out for. Its panels stay at their side and are clipped at
## the moving edge, so the sidebar narrows and widens in place.
var _fold_side := ""
var _fold_edge := 0.0
## While held: when the workspace last took a reservation.
var _held_since := -1
var _held_frame := 0
var _generation := 0

## The first frame's capture of the workspace as displayed is kept. The
## owner gives the workspace its new reservation now.
signal captured
signal finished
## The docks' edges on screen changed.
signal moved(insets: Vector4)

## This layer stops the pointer for the whole slide, so nothing under the
## moving docks or the reflowing workspace takes a click. A zoom or pinch
## over the workspace is still the user's: pass it to the view, which shows
## the live workspace here (no capture). Everything else stays stopped.
func _gui_input(event: InputEvent) -> void:
	if not is_instance_valid(_view) or not _view.is_visible_in_tree(): return
	if forward_navigation(event): accept_event()

## Passes `event` (in this layer's coordinates) to the view if it zooms or
## pinches the live workspace between the moving docks; returns whether it
## did. The view drops Godot's second delivery of a trackpad gesture itself.
func forward_navigation(event: InputEvent) -> bool:
	if _main != null or not is_instance_valid(_view): return false
	if not (event is InputEventGesture or event is InputEventMouseButton): return false
	if not _main_rect(_visual).has_point(event.position): return false
	# In the view pointer's coordinates, as its own gui_input delivers them.
	var forwarded: InputEvent = event.duplicate()
	var at: Vector2 = _view.get_global_transform_with_canvas().affine_inverse() * (get_global_transform_with_canvas() * event.position)
	forwarded.position = _view.pointer.get_transform().affine_inverse() * at
	if forwarded is InputEventMouse: forwarded.global_position = forwarded.position
	if not navigation_gesture(forwarded, _view): return false
	_view._forward_pointer(forwarded)
	return true

## Whether `view` reads `event` (in its pointer's coordinates) as zooming or
## pinching the workspace rather than as input for what lies under the
## pointer: a pinch and its two-finger pan, and Cmd+scroll or Cmd+wheel
## (Ctrl off macOS) unless a terminal there takes the modified wheel. A plain
## scroll, a click or a drag is not.
static func navigation_gesture(event: InputEvent, view: Control) -> bool:
	if event is InputEventMagnifyGesture: return true
	if not (event is InputEventPanGesture or event is InputEventMouseButton): return false
	var command: bool = event.meta_pressed or (OS.get_name() != "macOS" and event.ctrl_pressed)
	if event is InputEventMouseButton:
		return command and event.button_index in [MOUSE_BUTTON_WHEEL_UP, MOUSE_BUTTON_WHEEL_DOWN] \
				and not view._terminal_owns_modified_wheel(event)
	if command: return true
	var anchor: Vector2 = view._pinch_anchor
	return anchor.is_finite() and Time.get_ticks_msec() - int(view._pinch_last_msec) < view.PINCH_IDLE_MSEC

func capture(space: Control, initially_shown: bool) -> void:
	var bounds: Rect2 = space.bounds()
	position = bounds.position
	size = bounds.size
	clip_contents = true
	mouse_filter = Control.MOUSE_FILTER_STOP
	_insets = space._reserved
	_visual = _insets if initially_shown else Vector4.ZERO
	_layout = _visual
	for host in space._window_hosts():
		if host.layout_root.is_visible_in_tree() and is_instance_valid(host.workspace_view):
			_view = host.workspace_view
			if not _view.overview and not _view.has_method("set_slide_insets"): _capture_main()
			break
	for panel in space.panels:
		if panel.side.is_empty() or not panel.is_visible_in_tree(): continue
		# Move only the drawing parent. Reparenting the Control itself would
		# unregister the dock and interrupt its live content and subscriptions.
		var motion := Node2D.new()
		add_child(motion)
		RenderingServer.canvas_item_set_parent(panel.get_canvas_item(), motion.get_canvas_item())
		_panels.append([panel, motion, panel.side])

## The pixels `viewport` draws: its visible rect times its stretch. A
## window's texture size is not that (ViewportTexture.get_size() scales the
## render target by the stretch again, twice the pixels on a 2x stretch): a
## capture that size, drawn back 2:1, softened every glyph and border edge.
static func drawn_pixels(viewport: Viewport) -> Vector2i:
	var drawn := viewport.get_visible_rect().size * viewport.get_stretch_transform().get_scale()
	if not drawn.is_finite(): return Vector2i.ONE
	return Vector2i(drawn.round()).max(Vector2i.ONE)

## `shader` draws the captured workspace into `_main`.
func _capture_main(shader: Shader = preload("res://scenes/dock_workspace_scale.gdshader")) -> void:
	_main = ColorRect.new()
	# Screen-texture copies force alpha to one. Draw the workspace canvas
	# into an RGBA viewport; the dock's separate CanvasLayer stays outside it.
	var window := get_viewport()
	var workspace := SubViewport.new()
	workspace.disable_3d = true
	workspace.gui_disable_input = true
	workspace.transparent_bg = window.transparent_bg
	workspace.use_hdr_2d = window.use_hdr_2d
	workspace.size = drawn_pixels(window)
	workspace.size_2d_override = Vector2i(window.get_visible_rect().size)
	workspace.size_2d_override_stretch = true
	workspace.world_2d = window.find_world_2d()
	workspace.render_target_update_mode = SubViewport.UPDATE_ALWAYS
	add_child(workspace)
	_workspace = workspace
	workspace.canvas_transform = window.canvas_transform
	_capture_backdrop()
	var shader_material := ShaderMaterial.new()
	shader_material.shader = shader
	shader_material.set_shader_parameter("workspace", workspace.get_texture())
	_main.material = shader_material
	_main.mouse_filter = Control.MOUSE_FILTER_IGNORE
	add_child(_main)

## The live workspace has its final layout everywhere, so outside the moving
## main rect it would show terminals where the gaps between docks show the
## world backdrop at rest. The capture above renders that same world texture,
## so the workspace cannot be culled there. Instead, redraw Flat 2D's
## background alone, as its world viewport and composite draw it, and replace
## the workspace pixels under it. The stretched capture covers the main rect.
func _capture_backdrop() -> void:
	var host: Node = _view.get("host")
	if not is_instance_valid(host) or not is_instance_valid(host.world) or not "background_2d" in host.world: return
	var container: SubViewportContainer = host.world_container
	var world_viewport: SubViewport = host.world_viewport
	var backdrop := SubViewport.new()
	backdrop.disable_3d = true
	backdrop.gui_disable_input = true
	backdrop.transparent_bg = world_viewport.transparent_bg
	backdrop.use_hdr_2d = world_viewport.use_hdr_2d
	backdrop.size = world_viewport.size
	backdrop.size_2d_override = world_viewport.size_2d_override
	backdrop.size_2d_override_stretch = world_viewport.size_2d_override_stretch
	backdrop.render_target_update_mode = SubViewport.UPDATE_ALWAYS
	backdrop.add_child(host.world.background_2d.duplicate())
	add_child(backdrop)
	_backdrop = TextureRect.new()
	_backdrop.texture = backdrop.get_texture()
	_backdrop.expand_mode = TextureRect.EXPAND_IGNORE_SIZE
	_backdrop.stretch_mode = TextureRect.STRETCH_SCALE
	_backdrop.mouse_filter = Control.MOUSE_FILTER_IGNORE
	var shader_material := ShaderMaterial.new()
	shader_material.shader = preload("res://scenes/dock_backdrop.gdshader")
	_backdrop.material = shader_material
	_backdrop.position = get_global_transform_with_canvas().affine_inverse() * container.get_global_transform_with_canvas().origin
	_backdrop.size = container.size * container.get_global_transform_with_canvas().get_scale()
	add_child(_backdrop)

func release_panels() -> void:
	_path = null
	_generation += 1
	_held_since = -1
	set_process(false)
	if is_instance_valid(_view) and _view.has_method("set_slide_insets"):
		_view.set_slide_insets(null)
	elif _main and is_instance_valid(_view):
		_view.set_dock_camera_travel(Vector4.ZERO)
	for item in _panels:
		if not is_instance_valid(item[0]): continue
		var panel: Control = item[0]
		if panel.is_inside_tree():
			RenderingServer.canvas_item_set_parent(panel.get_canvas_item(), panel.get_parent().get_canvas_item())
	_panels.clear()

func _main_rect(insets: Vector4) -> Rect2:
	return Rect2(Vector2(insets.x, insets.z), (size - Vector2(insets.x + insets.y, insets.z + insets.w)).max(Vector2.ONE))

## Whether the workspace still waits for this slide's first frame before it
## takes the new reservation.
func capturing() -> bool:
	return _main != null and not _captured

func play(hidden: bool) -> void:
	_fold = false
	_target = Vector4.ZERO if hidden else _insets
	_play()

## A sidebar folds to its rail or unfolds (double-click on its gap): the
## panels already lay out for `insets`, which the slide ends at. As Cmd+B,
## the frame on screen holds until the reflow, then the edge moves.
func play_to(insets: Vector4, side := "", edge := 0.0) -> void:
	_fold = true
	_fold_side = side
	_fold_edge = edge
	_insets = insets
	_target = insets
	_play()

func _play() -> void:
	_path = null
	_generation += 1
	_draw_insets(_visual)
	if not _main:
		_slide()
		return
	_set_source(_layout)
	if _captured:
		# Reversed: the reservation changed again. Keep the frame on screen.
		_hold()
		return
	# Draw the workspace as it is on screen once, then keep that image.
	_workspace.render_target_update_mode = SubViewport.UPDATE_ALWAYS
	var generation := _generation
	if DisplayServer.get_name() != "headless":
		await RenderingServer.frame_post_draw
	if generation != _generation or not is_instance_valid(_workspace) or is_queued_for_deletion(): return
	_captured = true
	_hold()
	captured.emit()

## Freeze the capture at the frame on screen until the reflow is in.
func _hold() -> void:
	_workspace.render_target_update_mode = SubViewport.UPDATE_DISABLED
	_held_since = Time.get_ticks_msec()
	_held_frame = Engine.get_process_frames()
	# A hold reads layout_settled() after this frame's topology, as before.
	process_priority = 0
	set_process(true)

func _process(_delta: float) -> void:
	if _path != null:
		# A hitch advances the slide by at most one late frame (motion::SlideClock).
		_sample_slide(_path.tick(Time.get_ticks_usec() / 1000000.0))
		return
	if _held_since < 0:
		set_process(false)
		return
	match hold_step(Engine.get_process_frames() - _held_frame, Time.get_ticks_msec() - _held_since, layout_settled):
		"resume": _resume()
		"expired":
			_hold_expired()
			_resume()

## What a hold does on a frame: "wait", "resume" (the reflow is in) or
## "expired" (no `layout_applied` within HOLD_SECONDS). The workspace refits
## and claims its area on the frame after the reservation changes; only then
## can readiness mean the new layout. `settled` is asked only after that.
static func hold_step(frames: int, elapsed_ms: int, settled: Callable) -> String:
	if frames <= 1: return "wait"
	if settled.call(): return "resume"
	return "expired" if elapsed_ms >= HOLD_SECONDS * 1000.0 else "wait"

## HOLD_SECONDS passed without `layout_applied`: count and log it.
func _hold_expired() -> void:
	hold_timeouts += 1
	print("Dock slide: no layout_applied within %d ms; sliding anyway (%d so far)" % [int(HOLD_SECONDS * 1000.0), hold_timeouts])

## The server has applied this window's edits for the new reservation.
func layout_settled() -> bool:
	if not is_instance_valid(_view): return true
	var host: Node = _view.get("host")
	if not is_instance_valid(host) or not "session_backend" in host or host.session_backend == null: return true
	return host.session_backend.layout_settled(host)

## Show the live, reflowed workspace from this frame on and move the docks.
func _resume() -> void:
	_held_since = -1
	set_process(false)
	_layout = _target
	_set_source(_layout)
	_workspace.render_target_update_mode = SubViewport.UPDATE_ALWAYS
	_slide()

func _set_source(insets: Vector4) -> void:
	var source := _main_rect(insets)
	var viewport_size := get_viewport_rect().size
	var origin := get_global_transform_with_canvas() * source.position
	_main.material.set_shader_parameter("source_rect", Vector4(origin.x / viewport_size.x, origin.y / viewport_size.y, source.size.x / viewport_size.x, source.size.y / viewport_size.y))

func _slide() -> void:
	_path = Layout._core().dock_slide(_visual, _target)
	_started_usec = Time.get_ticks_usec()
	_path.start_clock(_started_usec / 1000000.0)
	process_priority = SLIDE_PROCESS_PRIORITY
	set_process(true)


func _sample_slide(seconds: float) -> void:
	if _path.finished(seconds):
		_path = null
		set_process(false)
		_draw_insets(_target)
		finished.emit()
	else:
		_draw_insets(_path.sample(seconds))


func _draw_insets(value: Vector4) -> void:
	_visual = value
	if is_instance_valid(_view) and _view.has_method("set_slide_insets"):
		_view.set_slide_insets(value)
	if _main and _main.visible:
		if is_instance_valid(_view) and _view.is_visible_in_tree() and not _view.overview:
			_view.set_dock_camera_travel(Vector4.ZERO)
			var rect := _main_rect(value)
			_main.position = rect.position
			_main.size = rect.size
		else:
			if is_instance_valid(_view): _view.set_dock_camera_travel(Vector4.ZERO)
			_main.hide()
			if _backdrop: _backdrop.hide()
	var travel := Vector4.ZERO if _fold else _insets - value
	for item in _panels:
		_clip_fold(item, value)
		var offset := Vector2.ZERO
		match item[2]:
			"left": offset.x = -travel.x
			"right": offset.x = travel.y
			"top": offset.y = -travel.z
			"bottom": offset.y = travel.w
		item[1].position = offset - position
	moved.emit(value)

## A folding sidebar's panel shows up to the moving edge; others draw whole.
func _clip_fold(item: Array, value: Vector4) -> void:
	var motion: Node2D = item[1]
	var rid := motion.get_canvas_item()
	if not _fold or item[2] != _fold_side or item[2] not in ["left", "right"] or not is_instance_valid(item[0]):
		RenderingServer.canvas_item_set_clip(rid, false)
		RenderingServer.canvas_item_set_custom_rect(rid, false)
		return
	var panel: Control = item[0]
	var far := 100000.0
	var clip: Rect2
	if item[2] == "left":
		var inner := panel.position.x + panel.size.x - (_fold_edge - value.x)
		clip = Rect2(-far, -far, inner + far, 2 * far)
	else:
		clip = Rect2(panel.position.x + (_fold_edge - value.y), -far, far, 2 * far)
	RenderingServer.canvas_item_set_custom_rect(rid, true, clip)
	RenderingServer.canvas_item_set_clip(rid, true)
