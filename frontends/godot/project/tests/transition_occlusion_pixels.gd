extends SceneTree
## Rendered pixels: a foreground 3D scenery object must not hide terminal or
## graph transition ink (authored-world session and tab transitions).
##
## Builds TerminalWorld's ink routing in miniature with the production pieces:
## scenery drawn by a world camera that excludes INK_MASK and TransitionInk.MASK,
## the live terminal wall in the ink pass (INK_MASK), one flying terminal
## fragment (TransitionInk slot 0, foreground) and one retained graph capture
## (slot 1), all composited over the scenery by terminal_ink_composite.gdshader.
## A magenta box sits in the scenery between the camera and every piece.
##
## Active ink (what TerminalWorld keeps during transitions): every piece shows
## over the box. Control: the same scene with the wall back in the scenery pass
## (ink inactive) shows the box over the wall, which is the reported failure.
## The control proves the probe can see that failure.
##
## Needs a real renderer: run with a window. The headless dummy renderer has no
## pixels, so the test reports SKIP there and proves nothing.
##   godot --path frontends/godot/project --script res://tests/transition_occlusion_pixels.gd
const SIZE := Vector2i(256, 256)
const MAGENTA := Color(1, 0, 1)
const GREEN := Color(0, 1, 0)
const BLUE := Color(0, 0, 1)
const ORANGE := Color(1, 0.5, 0)
const TransitionInk := preload("res://scenes/TransitionInk.gd")
var failures: Array[String] = []
var ink_mask := 0


func _initialize() -> void:
	_run.call_deferred()


func _run() -> void:
	if DisplayServer.get_name() == "headless" or RenderingServer.get_current_rendering_method() == "dummy":
		print("TRANSITION_OCCLUSION_SKIP headless dummy renderer has no pixels; nothing proven")
		quit(0)
		return
	var world_script: GDScript = load("res://scenes/TerminalWorld.gd")
	ink_mask = world_script.INK_MASK
	_check(ink_mask != 0 and ink_mask & 1 == 0 and ink_mask & TransitionInk.MASK == 0,
		"INK_MASK %d is separate from scenery layer 1 and TransitionInk %d" % [ink_mask, TransitionInk.MASK])
	root.size = SIZE
	var active := await _render(true)
	var inactive := await _render(false)
	var evidence := OS.get_environment("GRAFFITTY_TEST_EVIDENCE")
	if not evidence.is_empty():
		active.save_png(evidence.path_join("transition_occlusion_active.png"))
		inactive.save_png(evidence.path_join("transition_occlusion_inactive.png"))
	print("frame size %s" % [active.get_size()])
	# All inside the box's projection (about +-70 px): the live wall is a centre
	# strip (+-29 px), the fragment and graph capture sit at -+63 px, and the
	# upper-left gap has no ink at all.
	var left := Vector2i(SIZE.x / 2 - 63, SIZE.y / 2)
	var middle := Vector2i(SIZE.x / 2, SIZE.y / 2 - 24)
	var right := Vector2i(SIZE.x / 2 + 63, SIZE.y / 2)
	var gap := Vector2i(SIZE.x / 2 - 50, SIZE.y / 2 - 50)
	var corner := Vector2i(4, 4)
	_expect(active, left, BLUE, "active ink: flying terminal fragment (foreground slot) over the box")
	_expect(active, middle, GREEN, "active ink: live terminal wall over the box")
	_expect(active, right, ORANGE, "active ink: retained graph capture over the box where no live ink covers it")
	_expect(active, gap, MAGENTA, "active ink: the box still shows through an ink gap")
	_expect(inactive, middle, MAGENTA, "control, ink inactive: the box hides the wall (the reported failure is visible)")
	_expect(active, corner, inactive.get_pixelv(corner), "the scenery outside the pieces matches between modes")
	print("TRANSITION_OCCLUSION_PASS" if failures.is_empty() else "TRANSITION_OCCLUSION_FAIL %s" % [failures])
	quit(0 if failures.is_empty() else 1)


func _render(ink_active: bool) -> Image:
	var world := World3D.new()
	var environment := Environment.new()
	environment.tonemap_mode = Environment.TONE_MAPPER_LINEAR
	var scenery := _view(world, false)
	var scenery_camera := _camera(scenery, (0xFFFFF & ~(ink_mask | TransitionInk.MASK)) if ink_active else 0xFFFFF)
	scenery_camera.environment = environment
	var ink := _view(world, true)
	_camera(ink, ink_mask)
	var fragment := _view(world, true)
	_camera(fragment, 1 << 12)
	var graph := _view(world, true)
	_camera(graph, 1 << 13)
	var nodes: Array[Node] = [scenery, ink, fragment, graph]
	# The box is nearest the camera; every ink piece is behind it.
	_quad(scenery, MAGENTA, Vector3(0, 0, -3), Vector2(1.2, 1.2), 1, true)
	_quad(scenery, GREEN, Vector3(0, 0, -6), Vector2(1, 4), ink_mask if ink_active else 1, false)
	if ink_active:
		_quad(scenery, BLUE, Vector3(-0.9, 0, -5), Vector2(0.5, 0.5), 1 << 12, false)
		_quad(scenery, ORANGE, Vector3(0.9, 0, -5), Vector2(0.5, 0.5), 1 << 13, false)
	var overlay := TextureRect.new()
	overlay.texture = ink.get_texture()
	overlay.set_anchors_preset(Control.PRESET_FULL_RECT)
	overlay.stretch_mode = TextureRect.STRETCH_SCALE
	overlay.expand_mode = TextureRect.EXPAND_IGNORE_SIZE
	var composite := ShaderMaterial.new()
	composite.shader = load("res://scenes/terminal_ink_composite.gdshader")
	composite.set_shader_parameter("scenery_texture", scenery.get_texture())
	composite.set_shader_parameter("transition_count", 2 if ink_active else 0)
	# Slot 0 flies ahead (foreground); slot 1 is retained behind the live ink.
	composite.set_shader_parameter("transition_foreground_mask", 1)
	composite.set_shader_parameter("transition_0", fragment.get_texture())
	composite.set_shader_parameter("transition_1", graph.get_texture())
	overlay.material = composite
	var backdrop := TextureRect.new()
	backdrop.texture = scenery.get_texture()
	backdrop.set_anchors_preset(Control.PRESET_FULL_RECT)
	backdrop.stretch_mode = TextureRect.STRETCH_SCALE
	backdrop.expand_mode = TextureRect.EXPAND_IGNORE_SIZE
	root.add_child(backdrop)
	nodes.append(backdrop)
	if ink_active:
		root.add_child(overlay)
		nodes.append(overlay)
	for _frame in 6:
		await process_frame
	await RenderingServer.frame_post_draw
	var image := root.get_texture().get_image()
	for node in nodes:
		node.queue_free()
	if not ink_active:
		overlay.free()
	await process_frame
	return image


func _view(world: World3D, transparent: bool) -> SubViewport:
	var view := SubViewport.new()
	view.size = SIZE
	view.world_3d = world
	view.own_world_3d = false
	view.transparent_bg = transparent
	view.use_debanding = false
	view.render_target_update_mode = SubViewport.UPDATE_ALWAYS
	root.add_child(view)
	return view


func _camera(view: SubViewport, mask: int) -> Camera3D:
	var camera := Camera3D.new()
	camera.cull_mask = mask
	camera.fov = 40.0
	view.add_child(camera)
	camera.current = true
	return camera


func _quad(parent: Node, color: Color, at: Vector3, extent: Vector2, layers: int, box: bool) -> void:
	var mesh := MeshInstance3D.new()
	if box:
		var shape := BoxMesh.new()
		shape.size = Vector3(extent.x, extent.y, 0.2)
		mesh.mesh = shape
	else:
		var shape := QuadMesh.new()
		shape.size = extent
		mesh.mesh = shape
	var material := StandardMaterial3D.new()
	material.shading_mode = BaseMaterial3D.SHADING_MODE_UNSHADED
	material.albedo_color = color
	mesh.material_override = material
	mesh.layers = layers
	mesh.position = at
	parent.add_child(mesh)


func _expect(image: Image, at: Vector2i, want: Color, what: String) -> void:
	var got := image.get_pixelv(at)
	var near := absf(got.r - want.r) < 0.12 and absf(got.g - want.g) < 0.12 and absf(got.b - want.b) < 0.12
	print("%s at %s: got %s want %s" % ["ok" if near else "FAIL", at, got, want])
	_check(near, "%s (got %s at %s)" % [what, got, at])


func _check(ok: bool, what: String) -> void:
	if not ok: failures.append(what)
