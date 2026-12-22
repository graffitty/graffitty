extends "res://scenes/DockVisibilityTransition.gd"
## Fit to Pane / Fit to Main View that lands on Main View and makes this
## window claim a new main area: one smooth change, no flicker.
##
## The Cmd+B model: the first frame captures the workspace as displayed; the
## window then claims its area and that image stays until the server's
## `layout_applied` (HOLD_SECONDS at most, counted). Then `resumed` starts the
## camera animation over the live, reflowed workspace. The camera starts with
## the focused pane's top-left where the held frame showed it, at the same
## scale; the held frame keeps following it at one uniform scale and fades
## out over the first part of the animation. Nothing is stretched per axis,
## and the held frame is not rendered again.

## Holds that ended on HOLD_SECONDS rather than on `layout_applied`.
static var fit_timeouts := 0
## The hold ended: the live workspace has its reflowed layout.
signal resumed
## The point that stays registered: the focused pane's top-left (else Main
## View's centre) in the reflowed layout, in canvas pixels.
var anchor := Vector2.ZERO
## The focused pane `anchor` is the top-left of, else empty. While the docks
## slide its tile shows elsewhere (WorkspaceView.shown_rect): the held frame
## follows the pane as shown.
var anchor_key := ""
## Where the held frame shows `anchor` (global) and its scale there (screen
## pixels per canvas pixel).
var captured_point := Vector2.ZERO
var captured_scale := 1.0
## The animation's eased weight at which the held frame has faded out.
const FADE_WEIGHT := 0.4

## Covers `bounds` (global, below the tab bar) with `view`'s workspace as
## displayed, and holds it after this frame.
func begin(view: Control, bounds: Rect2) -> void:
	_view = view
	position = bounds.position
	size = bounds.size
	clip_contents = true
	# A fit never blocks input; the workspace keeps receiving it.
	mouse_filter = Control.MOUSE_FILTER_IGNORE
	_capture_main(preload("res://scenes/fit_capture_hold.gdshader"))
	_main.position = Vector2.ZERO
	_main.size = size
	_show(Rect2(_origin(), size), 1.0)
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

## The held frame stays (its viewport no longer renders); the live reflowed
## workspace shows beneath it as it fades, so the backdrop goes.
func _resume() -> void:
	_held_since = -1
	set_process(false)
	if is_instance_valid(_backdrop): _backdrop.hide()
	var fade := ShaderMaterial.new()
	fade.shader = preload("res://scenes/fit_capture_fade.gdshader")
	fade.set_shader_parameter("workspace", _workspace.get_texture())
	_main.material = fade
	resumed.emit()

## Whether the image on screen is still the capture.
func holding() -> bool:
	return _held_since >= 0

## The animation at eased `weight`: the held frame, scaled uniformly so its
## `captured_point` lies on `anchor` as the camera now draws it, fading out
## by FADE_WEIGHT.
func sample(weight: float) -> void:
	if not is_instance_valid(_view) or not (captured_scale > 0.0): return
	var point := anchor
	if not anchor_key.is_empty() and _view.pane_rects.has(anchor_key): point = _view.shown_rect(anchor_key).position
	var at: Vector2 = _view.view_point(point)
	var scale: float = (_view.view_point(point + Vector2(100, 0)) - at).length() / 100.0
	if not at.is_finite() or not (scale > 0.0): return
	var live: Vector2 = _view.get_global_rect().position + at
	var t := clampf(weight, 0.0, 1.0)
	_show(capture_source(captured_point, live, scale / captured_scale, _origin(), size), 1.0 - smoothstep(0.0, FADE_WEIGHT, t))

## The global rect of the held frame that an overlay at `origin` of `extent`
## shows when the frame's `captured` point is drawn at `live`, `scale` times
## larger: overlay point o shows captured + (o - live) / scale.
static func capture_source(captured: Vector2, live: Vector2, scale: float, origin: Vector2, extent: Vector2) -> Rect2:
	return Rect2(captured + (origin - live) / scale, extent / scale)

func _origin() -> Vector2:
	return get_global_transform_with_canvas().origin

## Draws the held frame's global rect `source` over the overlay.
func _show(source: Rect2, opacity: float) -> void:
	var viewport_size := get_viewport_rect().size.max(Vector2.ONE)
	var origin := _origin()
	_main.material.set_shader_parameter("source_rect", Vector4(
		source.position.x / viewport_size.x, source.position.y / viewport_size.y,
		source.size.x / viewport_size.x, source.size.y / viewport_size.y))
	_main.material.set_shader_parameter("bounds", Vector4(origin.x / viewport_size.x, origin.y / viewport_size.y, size.x / viewport_size.x, size.y / viewport_size.y))
	_main.material.set_shader_parameter("opacity", opacity)
	_main.visible = opacity > 0.0
