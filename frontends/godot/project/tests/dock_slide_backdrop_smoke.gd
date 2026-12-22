extends SceneTree
## Cmd+B slide: the screen holds its frame until the server's layout_applied
## for the new reservation, then slides the reflowed workspace; dock gaps show
## the world backdrop, never workspace content.
##
## A stand-in host reproduces Flat 2D's composition: a transparent HDR world
## viewport with the background on layer -1 and the workspace foreground on
## layer 0, drawn into the window through linear_canvas_composite. Headless
## runs check the mechanism; a rendering run also compares mid-slide pixels
## with the resting backdrop, at full and partial background opacity.
const Transition := preload("res://scenes/DockVisibilityTransition.gd")
const Background := preload("../../../../tests/llm-e2e/replay/background.gd")
const RESERVED := Vector4(200, 0, 0, 60)
const MIDWAY := Vector4(100, 0, 0, 30)
## The left sidebar folded to its rail, and halfway there.
const FOLDED := Vector4(48, 0, 0, 60)
const FOLD_MIDWAY := Vector4(120, 0, 0, 60)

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
		# The final, dock-free layout: workspace content fills the window.
		foreground.color = Color(1, 0, 1)
		foreground.size = get_viewport().get_visible_rect().size
		foreground_layer.add_child(foreground)

class View extends Control:
	var overview := false
	var host: Node
	var camera_travel := Vector4.ZERO
	func set_dock_camera_travel(value: Vector4) -> void: camera_travel = value

## Reports whether the server's `layout_applied` is in, as RemoteSessionBackend does.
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

class Space extends Control:
	var _reserved := RESERVED
	var panels := []
	var hosts := []
	func bounds() -> Rect2:
		var extent := get_window().get_visible_rect().size
		return Rect2(Vector2(0, 40), extent - Vector2(0, 40))
	func _window_hosts() -> Array: return hosts

var failures: Array[String] = []
func check(ok: bool, message: String) -> void:
	print("%s %s" % ["PASS" if ok else "FAIL", message])
	if not ok: failures.append(message)

func _initialize() -> void:
	Background.install(self)
	run.call_deferred()

## A horizontal and vertical ramp: a misplaced backdrop changes its pixels.
func wallpaper() -> ImageTexture:
	var image := Image.create(64, 48, false, Image.FORMAT_RGBA8)
	for y in image.get_height():
		for x in image.get_width():
			image.set_pixel(x, y, Color(0.1 + x / 80.0, 0.6, 0.15 + y / 70.0))
	return ImageTexture.create_from_image(image)

func pixel_error(a: Color, b: Color) -> float:
	return maxf(maxf(absf(a.r - b.r), absf(a.g - b.g)), maxf(absf(a.b - b.b), absf(a.a - b.a)))

## Worst difference over the gap pixels: inside `bounds`, outside `main`.
func gap_error(actual: Image, expected: Image, bounds: Rect2, main: Rect2) -> float:
	var scale := Vector2(actual.get_size()) / Vector2(root.get_visible_rect().size)
	var worst := 0.0
	for y in range(int(bounds.position.y * scale.y) + 1, int(bounds.end.y * scale.y) - 1, 3):
		for x in range(1, int(bounds.end.x * scale.x) - 1, 3):
			var point := Vector2(x + 0.5, y + 0.5) / scale
			if main.grow(2).has_point(point): continue
			worst = maxf(worst, pixel_error(actual.get_pixel(x, y), expected.get_pixel(x, y)))
	return worst

func frame() -> Image:
	await process_frame
	await RenderingServer.frame_post_draw
	return root.get_texture().get_image()

## Double-clicking a sidebar's gap folds it to its rail: the same hold, then
## the edge slides over the stretched, reflowed workspace; reversible.
func fold_case(host: Host, dock_layer: CanvasLayer, space: Space, rendering: bool) -> void:
	var world := host.world
	world.background_2d.modulate.a = 1.0
	world.foreground.color = Color(1, 0, 1)
	space._reserved = RESERVED
	var resting: Image = null
	if rendering:
		world.foreground.hide()
		resting = await frame()
		world.foreground.show()
		await frame()
	var slide := Transition.new()
	dock_layer.add_child(slide)
	slide.capture(space, true)
	var captures := [0]
	slide.captured.connect(func(): captures[0] += 1)
	host.session_backend.ready = false
	host.workspace_view.camera_travel = Vector4.ONE
	# ListDockSpace.toggle_fold: the panels lay out for the rail, then play_to.
	space._reserved = FOLDED
	slide.play_to(FOLDED)
	for i in 10:
		if slide._captured: break
		await process_frame
	check(captures[0] == 1 and slide._path == null and slide._workspace.render_target_update_mode == SubViewport.UPDATE_DISABLED, "Fold: after its first frame the workspace image holds and the edge waits")
	check(slide._target == FOLDED and slide._visual == RESERVED, "Fold: the slide shrinks from the wide sidebar to its rail")
	world.foreground.color = Color(0, 1, 0)
	if rendering:
		var held := await frame()
		var center := Vector2(slide._main_rect(RESERVED).get_center()) + slide.global_position
		check(pixel_error(at(held, center), Color(1, 0, 1)) < 0.03, "Fold: a held frame keeps the workspace as displayed, never a half-reflowed one")
	slide._held_since = Time.get_ticks_msec()
	for i in 3: await process_frame
	check(slide._held_since >= 0 and slide._path == null, "Fold: the hold lasts until layout_applied")
	host.session_backend.ready = true
	for i in 200:
		if slide._held_since < 0: break
		await process_frame
	check(slide._held_since < 0 and slide._path != null and slide._layout == FOLDED, "Fold: on layout_applied the edge moves over the live reflowed workspace")
	check(host.workspace_view.camera_travel == Vector4.ZERO, "Fold: the world camera keeps its eye")
	slide.set_process(false)
	slide._draw_insets(FOLD_MIDWAY)
	var main_rect: Rect2 = slide._main.get_global_rect()
	check(main_rect.is_equal_approx(Rect2(slide.global_position + Vector2(FOLD_MIDWAY.x, FOLD_MIDWAY.z), slide.size - Vector2(FOLD_MIDWAY.x + FOLD_MIDWAY.y, FOLD_MIDWAY.z + FOLD_MIDWAY.w))), "Fold: the workspace fills the area the moving edge leaves")
	if rendering:
		var sliding := await frame()
		var error := gap_error(sliding, resting, space.bounds(), main_rect)
		check(error < 3.0 / 255.0, "Fold: the gap shows the resting backdrop (worst %.4f)" % error)
		check(pixel_error(at(sliding, main_rect.get_center()), Color(0, 1, 0)) < 0.03, "Fold: the moving workspace shows the reflow")
	# Double-click again mid-fold: hold the frame on screen, no recapture, and
	# slide back to the wide sidebar from where the edge is.
	space._reserved = RESERVED
	slide.play_to(RESERVED)
	check(slide._path == null and slide._held_since >= 0 and captures[0] == 1 and slide._target == RESERVED and slide._visual == FOLD_MIDWAY, "Fold: a reversal mid-way holds the frame and turns back from the current edge")
	host.session_backend.ready = true
	for i in 200:
		if slide._held_since < 0: break
		await process_frame
	check(slide._path != null and slide._layout == RESERVED, "Fold: the reversal unfolds over the reflowed workspace")
	slide.release_panels()
	slide.free()

func at(image: Image, point: Vector2) -> Color:
	var scale := Vector2(image.get_size()) / root.get_visible_rect().size
	return image.get_pixelv(Vector2i(point * scale))

func run() -> void:
	root.size = Vector2i(800, 500)
	root.transparent = true
	root.transparent_bg = true
	RenderingServer.set_default_clear_color(Color.TRANSPARENT)
	var host := Host.new()
	root.add_child(host)
	var dock_layer := CanvasLayer.new()
	dock_layer.layer = 25
	root.add_child(dock_layer)
	var space := Space.new()
	space.hosts = [host]
	dock_layer.add_child(space)
	await process_frame
	var world := host.world
	world.background_2d.texture = wallpaper()
	var rendering := DisplayServer.get_name() != "headless"
	for opacity in [1.0, 0.35]:
		var description := " (opacity %s)" % opacity
		world.background_2d.modulate.a = opacity
		world.foreground.hide()
		var resting: Image = await frame() if rendering else null
		world.foreground.show()
		var live: Image = await frame() if rendering else null
		var slide := Transition.new()
		dock_layer.add_child(slide)
		slide.capture(space, true)
		var captures := [0]
		slide.captured.connect(func(): captures[0] += 1)
		host.session_backend.ready = false
		var old_center := Vector2(slide._main_rect(RESERVED).get_center()) + slide.global_position
		slide.play(true)
		# Headless runs have no frame to draw; they capture at once.
		if rendering: check(slide.capturing() and slide._workspace.render_target_update_mode == SubViewport.UPDATE_ALWAYS, "The first frame draws the workspace as displayed" + description)
		for i in 10:
			if slide._captured: break
			await process_frame
		check(captures[0] == 1 and slide._path == null and slide._workspace.render_target_update_mode == SubViewport.UPDATE_DISABLED, "After its first frame the slide holds that image and the docks wait" + description)
		# The server reflows the workspace for the new reservation.
		world.foreground.color = Color(0, 1, 0)
		if rendering:
			var held := await frame()
			var scale := Vector2(held.get_size()) / root.get_visible_rect().size
			check(pixel_error(held.get_pixelv(Vector2i(old_center * scale)), Color(1, 0, 1)) < 0.03, "A held frame keeps the workspace as displayed, not the reflow" + description)
		# Restart the hold clock: a rendered frame above may take a while.
		slide._held_since = Time.get_ticks_msec()
		for i in 3: await process_frame
		check(slide._held_since >= 0 and slide._path == null, "The hold lasts until layout_applied" + description)
		var timeouts: int = Transition.hold_timeouts
		slide._held_since = Time.get_ticks_msec()
		if opacity == 1.0:
			host.session_backend.ready = true
		var waited := Time.get_ticks_msec()
		while slide._held_since >= 0 and Time.get_ticks_msec() - waited < 2000:
			await process_frame
		waited = Time.get_ticks_msec() - waited
		if opacity == 1.0:
			check(slide._held_since < 0 and waited < 90 and Transition.hold_timeouts == timeouts, "The slide resumes on layout_applied (%d ms)%s" % [waited, description])
		else:
			check(slide._held_since < 0 and waited >= 50 and Transition.hold_timeouts == timeouts + 1, "Without layout_applied the hold ends after HOLD_SECONDS and is counted (%d ms)%s" % [waited, description])
		check(slide._path != null and slide.is_processing() and slide._workspace.render_target_update_mode == SubViewport.UPDATE_ALWAYS and slide._layout == Vector4.ZERO, "Resumed, the docks move over the live final workspace" + description)
		if rendering:
			var moving := await frame()
			var scale := Vector2(moving.get_size()) / root.get_visible_rect().size
			var center: Vector2 = slide._main.get_global_rect().get_center()
			check(pixel_error(moving.get_pixelv(Vector2i(center * scale)), Color(0, 1, 0)) < 0.03, "The first moving frame already shows the reflowed workspace" + description)
		world.foreground.color = Color(1, 0, 1)
		slide.set_process(false)
		slide._draw_insets(MIDWAY)
		var main_rect: Rect2 = slide._main.get_global_rect()
		var bounds := space.bounds()
		var backdrop: TextureRect = slide._backdrop
		check(backdrop != null, "Flat 2D gets a backdrop under the sliding workspace" + description)
		if backdrop != null:
			var copy: TextureRect = null
			for child in slide.get_children():
				if child is SubViewport and child.get_child_count() == 1 and child.get_child(0) is TextureRect: copy = child.get_child(0)
			check(copy != null and copy.texture == world.background_2d.texture and is_equal_approx(copy.modulate.a, opacity) and copy.stretch_mode == world.background_2d.stretch_mode and copy.size == world.background_2d.size, "The backdrop redraws the world background alone" + description)
			check(backdrop.get_index() < slide._main.get_index(), "The stretched workspace draws over the backdrop" + description)
			check(backdrop.get_global_rect().encloses(bounds) and not main_rect.encloses(bounds), "The backdrop covers every gap outside the moving main rect" + description)
			check(backdrop.material.shader.code.contains("blend_disabled"), "The backdrop replaces the workspace pixels under it" + description)
		if rendering:
			var sliding := await frame()
			var scale := Vector2(sliding.get_size()) / root.get_visible_rect().size
			var corner := Vector2i((Vector2(MIDWAY.x / 2, bounds.end.y - MIDWAY.w / 2)) * scale)
			check(pixel_error(live.get_pixelv(corner), Color(1, 0, 1)) < 0.03, "The final layout draws workspace content in the gap" + description)
			var error := gap_error(sliding, resting, bounds, main_rect)
			check(error < 3.0 / 255.0, "Mid-slide gaps match the resting backdrop (worst %.4f)%s" % [error, description])
			var center := Vector2i(main_rect.get_center() * scale)
			check(pixel_error(sliding.get_pixelv(center), Color(1, 0, 1)) < 0.03, "The moving main rect still shows the workspace" + description)
			var above := Vector2i(Vector2(20, 20) * scale)
			check(pixel_error(sliding.get_pixelv(above), live.get_pixelv(above)) < 1.0 / 255.0, "Pixels above the dock bounds stay live" + description)
		# Cmd+B again mid-slide: hold the frame on screen for the new edit,
		# without a second capture.
		slide.play(false)
		check(slide._path == null and slide._held_since >= 0 and slide._workspace.render_target_update_mode == SubViewport.UPDATE_DISABLED and captures[0] == 1 and slide._layout == Vector4.ZERO, "A reversal holds the frame on screen without recapturing" + description)
		slide.release_panels()
		slide.free()
	await fold_case(host, dock_layer, space, rendering)
	host.workspace_view.overview = true
	var overview := Transition.new()
	dock_layer.add_child(overview)
	overview.capture(space, true)
	check(overview._main == null and overview._backdrop == null, "Overview keeps the live workspace and moves only the docks")
	overview.free()
	host.queue_free()
	space.queue_free()
	await process_frame
	print("DOCK_SLIDE_BACKDROP_PASS" if failures.is_empty() else "DOCK_SLIDE_BACKDROP_FAIL")
	quit(0 if failures.is_empty() else 1)
