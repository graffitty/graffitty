extends "res://scenes/DockVisibilityTransition.gd"
## Fit to Pane / Fit to Main Area that lands on Main View and makes this
## window claim a new main area: one smooth change, no flicker.
##
## The Cmd+B model: the first frame captures the workspace as displayed; the
## window then claims its area and that image stays until the server's
## `layout_applied` (HOLD_SECONDS at most, counted). Then `resumed` starts the
## camera animation over the live, reflowed workspace, which `sample()`
## stretches per axis: the new main area starts exactly where the old one was
## on screen and grows or shrinks into its fitted rectangle.

## Holds that ended on HOLD_SECONDS rather than on `layout_applied`.
static var fit_timeouts := 0
## The hold ended: the live workspace has its reflowed layout.
signal resumed
## Per-axis stretch at the animation's start.
var factor := Vector2.ONE
## The reflowed main area, in canvas pixels.
var area := Rect2()

## Covers `bounds` (global, below the tab bar) with `view`'s workspace as
## displayed, and holds it after this frame.
func begin(view: Control, bounds: Rect2) -> void:
	_view = view
	position = bounds.position
	size = bounds.size
	clip_contents = true
	# A fit never blocks input; the workspace keeps receiving it.
	mouse_filter = Control.MOUSE_FILTER_IGNORE
	_capture_main(preload("res://scenes/fit_workspace_stretch.gdshader"))
	_main.position = Vector2.ZERO
	_main.size = size
	_stretch(Vector2.ONE, Rect2(Vector2.ZERO, size))
	_workspace.render_target_update_mode = SubViewport.UPDATE_ALWAYS
	var generation := _generation
	if DisplayServer.get_name() != "headless":
		await RenderingServer.frame_post_draw
	if generation != _generation or not is_instance_valid(_workspace) or is_queued_for_deletion(): return
	_captured = true
	_hold()
	captured.emit()

func _hold_expired() -> void:
	fit_timeouts += 1
	print("Fit: no layout_applied within %d ms; animating anyway (%d so far)" % [int(HOLD_SECONDS * 1000.0), fit_timeouts])

func _resume() -> void:
	_held_since = -1
	set_process(false)
	_workspace.render_target_update_mode = SubViewport.UPDATE_ALWAYS
	resumed.emit()

## Whether the image on screen is still the capture.
func holding() -> bool:
	return _held_since >= 0

## The animation at eased `weight`: the reflowed area, where the camera now
## draws it, stretched by `factor` at 0 and not at all at 1.
func sample(weight: float) -> void:
	if not is_instance_valid(_view) or not area.has_area(): return
	var shown := screen_rect(_view, area)
	var t := clampf(weight, 0.0, 1.0)
	_stretch(Vector2(pow(factor.x, 1.0 - t), pow(factor.y, 1.0 - t)), Rect2(shown.position - position, shown.size))

## Where `view` draws the canvas rect `rect`, in global coordinates.
static func screen_rect(view: Control, rect: Rect2) -> Rect2:
	var origin: Vector2 = view.get_global_rect().position
	var a: Vector2 = view.view_point(rect.position)
	var b: Vector2 = view.view_point(rect.end)
	return Rect2(origin + a, b - a)

## What overlay point `p` shows: the workspace at `c + (p - c) / scale`, `c`
## being the centre of `shown` (overlay coordinates).
static func stretch_source(shown: Rect2, scale: Vector2, extent: Vector2) -> Rect2:
	var c := shown.get_center()
	return Rect2(c - c / scale, extent / scale)

func _stretch(scale: Vector2, shown: Rect2) -> void:
	var viewport_size := get_viewport_rect().size.max(Vector2.ONE)
	var origin := get_global_transform_with_canvas().origin
	var source := stretch_source(shown, scale, size)
	_main.material.set_shader_parameter("source_rect", Vector4(
		(origin.x + source.position.x) / viewport_size.x, (origin.y + source.position.y) / viewport_size.y,
		source.size.x / viewport_size.x, source.size.y / viewport_size.y))
	_main.material.set_shader_parameter("bounds", Vector4(origin.x / viewport_size.x, origin.y / viewport_size.y, size.x / viewport_size.x, size.y / viewport_size.y))
