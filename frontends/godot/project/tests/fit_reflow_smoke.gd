extends SceneTree
## Cmd+Enter onto a reflowed Main View: the screen holds its frame until the
## server's layout_applied for the fit's claim, then the live reflowed
## workspace animates from the old main area's rectangle to its fitted one.
##
## Same stand-in host as dock_slide_backdrop_smoke.gd: Flat 2D's world
## viewport with its background on layer -1 and the workspace on layer 0.
## Headless runs check the mechanism; a rendering run also checks pixels.
const Transition := preload("res://scenes/FitReflowTransition.gd")
const Background := preload("../../../../tests/llm-e2e/replay/background.gd")
## The main area as on screen before the fit, and after the reflow (same
## centre, wider: the window's docks were hidden while away from Main View).
const OLD := Rect2(200, 140, 400, 300)
const NEW := Rect2(150, 140, 500, 300)
const BOUNDS := Rect2(0, 40, 800, 460)

class World extends Node:
	var background_2d := TextureRect.new()
	var foreground := ColorRect.new()
	func _ready() -> void:
		var background_layer := CanvasLayer.new()
		background_layer.layer = -1
		add_child(background_layer)
		background_2d.expand_mode = TextureRect.EXPAND_IGNORE_SIZE
		background_2d.stretch_mode = TextureRect.STRETCH_KEEP_ASPECT_COVERED
		background_2d.size = get_viewport().get_visible_rect().size
		background_layer.add_child(background_2d)
		var foreground_layer := CanvasLayer.new()
		add_child(foreground_layer)
		foreground.color = Color(1, 0, 1)
		foreground.position = OLD.position
		foreground.size = OLD.size
		foreground_layer.add_child(foreground)

## The camera draws canvas pixels unchanged.
class View extends Control:
	var host: Node
	func view_point(point: Vector2) -> Vector2: return point

class Backend extends RefCounted:
	var ready := false
	func layout_settled(_host: Node) -> bool: return ready

class Host extends Node:
	var session_backend := Backend.new()
	var layout_root := Control.new()
	var workspace_view := View.new()
	var world_container := SubViewportContainer.new()
	var world_viewport := SubViewport.new()
	var world := World.new()
	func _ready() -> void:
		add_child(layout_root)
		layout_root.set_anchors_and_offsets_preset(Control.PRESET_FULL_RECT)
		world_container.stretch = true
		world_container.mouse_filter = Control.MOUSE_FILTER_IGNORE
		var composite := ShaderMaterial.new()
		composite.shader = preload("res://scenes/linear_canvas_composite.gdshader")
		world_container.material = composite
		layout_root.add_child(world_container)
		world_container.set_anchors_and_offsets_preset(Control.PRESET_FULL_RECT)
		world_viewport.transparent_bg = true
		world_viewport.use_hdr_2d = true
		world_viewport.disable_3d = true
		world_container.add_child(world_viewport)
		world_viewport.add_child(world)
		workspace_view.host = self
		layout_root.add_child(workspace_view)
		workspace_view.set_anchors_and_offsets_preset(Control.PRESET_FULL_RECT)

var failures: Array[String] = []
func check(ok: bool, message: String) -> void:
	print("%s %s" % ["PASS" if ok else "FAIL", message])
	if not ok: failures.append(message)

func _initialize() -> void:
	Background.install(self)
	run.call_deferred()

func wallpaper() -> ImageTexture:
	var image := Image.create(64, 48, false, Image.FORMAT_RGBA8)
	for y in image.get_height():
		for x in image.get_width():
			image.set_pixel(x, y, Color(0.1 + x / 80.0, 0.6, 0.15 + y / 70.0))
	return ImageTexture.create_from_image(image)

func pixel_error(a: Color, b: Color) -> float:
	return maxf(maxf(absf(a.r - b.r), absf(a.g - b.g)), maxf(absf(a.b - b.b), absf(a.a - b.a)))

func frame() -> Image:
	await process_frame
	await RenderingServer.frame_post_draw
	return root.get_texture().get_image()

func at(image: Image, point: Vector2) -> Color:
	var scale := Vector2(image.get_size()) / root.get_visible_rect().size
	return image.get_pixelv(Vector2i(point * scale))

## Waits for the hold to end; returns the milliseconds it took.
func until_resumed(transition: Control, resumes: Array) -> int:
	var started := Time.get_ticks_msec()
	for i in 200:
		if resumes[0] > 0: break
		await process_frame
	return Time.get_ticks_msec() - started

func run() -> void:
	root.size = Vector2i(800, 500)
	root.transparent = true
	root.transparent_bg = true
	RenderingServer.set_default_clear_color(Color.TRANSPARENT)
	var host := Host.new()
	root.add_child(host)
	var layer := CanvasLayer.new()
	layer.layer = 24
	root.add_child(layer)
	await process_frame
	var world := host.world
	world.background_2d.texture = wallpaper()
	var rendering := DisplayServer.get_name() != "headless"
	var view: Control = host.workspace_view
	check(Transition.screen_rect(view, NEW) == NEW, "The overlay measures the main area where the camera draws it")
	# The stretch's source: overlay point p shows c + (p - c) / scale.
	var source := Transition.stretch_source(Rect2(100, 50, 200, 100), Vector2(0.5, 2.0), Vector2(800, 460))
	check(source.position.is_equal_approx(Vector2(200 - 200 / 0.5, 100 - 100 / 2.0)) and source.size.is_equal_approx(Vector2(1600, 230)), "The stretch scales the workspace about the main area's centre")

	for silent in [false, true]:
		var description := " (server silent)" if silent else ""
		world.foreground.color = Color(1, 0, 1)
		world.foreground.position = OLD.position
		world.foreground.size = OLD.size
		var transition := Transition.new()
		layer.add_child(transition)
		var captures := [0]
		var resumes := [0]
		transition.captured.connect(func(): captures[0] += 1)
		transition.resumed.connect(func(): resumes[0] += 1)
		host.session_backend.ready = false
		# The workspace as the window displays it before the fit.
		if rendering: await frame()
		transition.begin(view, BOUNDS)
		check(transition.position == BOUNDS.position and transition.size == BOUNDS.size, "The overlay covers the workspace below the tab bar" + description)
		check(transition.mouse_filter == Control.MOUSE_FILTER_IGNORE, "A held fit never blocks input" + description)
		if rendering: check(not transition._captured and transition._workspace.render_target_update_mode == SubViewport.UPDATE_ALWAYS, "The first frame draws the workspace as displayed" + description)
		for i in 10:
			if transition._captured: break
			await process_frame
		check(captures[0] == 1 and transition.holding() and transition._workspace.render_target_update_mode == SubViewport.UPDATE_DISABLED, "After its first frame the fit holds that image" + description)
		# The server reflows the workspace for the claimed area.
		world.foreground.color = Color(0, 1, 0)
		world.foreground.position = NEW.position
		world.foreground.size = NEW.size
		if rendering:
			var held := await frame()
			check(pixel_error(at(held, OLD.get_center()), Color(1, 0, 1)) < 0.03 and pixel_error(at(held, Vector2(175, 290)), Color(0, 1, 0)) > 0.3, "A held frame keeps the workspace as displayed, not the reflow" + description)
		transition._held_since = Time.get_ticks_msec()
		for i in 3: await process_frame
		check(transition.holding() and resumes[0] == 0, "The hold lasts until layout_applied" + description)
		var timeouts: int = Transition.fit_timeouts
		var dock_timeouts: int = Transition.hold_timeouts
		transition._held_since = Time.get_ticks_msec()
		if not silent: host.session_backend.ready = true
		var waited := await until_resumed(transition, resumes)
		if silent:
			check(resumes[0] == 1 and waited >= 50 and Transition.fit_timeouts == timeouts + 1 and Transition.hold_timeouts == dock_timeouts, "Without layout_applied the hold ends after HOLD_SECONDS and is counted as a fit's (%d ms)" % waited)
		else:
			check(resumes[0] == 1 and waited < 90 and Transition.fit_timeouts == timeouts, "The fit resumes on layout_applied (%d ms)" % waited)
		check(not transition.holding() and transition._workspace.render_target_update_mode == SubViewport.UPDATE_ALWAYS, "Resumed, the overlay shows the live reflowed workspace" + description)
		# The camera put the reflowed area's centre where the old one was; the
		# stretch restores the old shape at the start.
		transition.area = NEW
		transition.factor = OLD.size / NEW.size
		transition.sample(0.0)
		if rendering:
			var first := await frame()
			check(pixel_error(at(first, Vector2(OLD.position.x + 6, OLD.get_center().y)), Color(0, 1, 0)) < 0.03, "The first animated frame shows the reflow over the old area's left edge" + description)
			check(pixel_error(at(first, Vector2(175, 290)), Color(0, 1, 0)) > 0.3, "The reflowed area starts no wider than the old one" + description)
		transition.sample(0.5)
		var half: Vector4 = transition._main.material.get_shader_parameter("source_rect")
		transition.sample(1.0)
		var done: Vector4 = transition._main.material.get_shader_parameter("source_rect")
		var viewport_size := root.get_visible_rect().size
		var identity := Vector4(BOUNDS.position.x / viewport_size.x, BOUNDS.position.y / viewport_size.y, BOUNDS.size.x / viewport_size.x, BOUNDS.size.y / viewport_size.y)
		check(done.is_equal_approx(identity), "At the end of the animation nothing is stretched" + description)
		check(half.z > done.z + 0.0001 and half.z < identity.z * NEW.size.x / OLD.size.x - 0.0001, "Midway the stretch is between the old shape and none" + description)
		if rendering:
			var last := await frame()
			check(pixel_error(at(last, Vector2(175, 290)), Color(0, 1, 0)) < 0.03, "The last frame shows the reflowed area at its fitted size" + description)
		transition.queue_free()
		await process_frame
	host.queue_free()
	layer.queue_free()
	await process_frame
	print("FIT_REFLOW_PASS" if failures.is_empty() else "FIT_REFLOW_FAIL")
	quit(0 if failures.is_empty() else 1)
