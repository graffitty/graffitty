extends SceneTree
## SpatialTerminalWorld's two cameras (`_scenery_pass_camera`): terminals keep
## the full zoom and pan, the scenery camera keeps the terminal's orientation
## and lens but a bounded eye (`world_follow::scenery_eye`, REACH back 2,
## side 3 wall distances).
##
## - At rest both eyes match.
## - After a deep zoom-out and a long pan they differ, within the reach.
## - A flight starts from the scenery camera's own pose and lands on rest.
## - A session capture holds the scenery camera.
##
## Needs the tree (global poses) and the extension (scene-core math):
## godot --headless --path frontends/godot/project -s res://tests/spatial_scenery_camera_smoke.gd
const Motion := preload("res://scenes/CameraMotion.gd")
## World::REACH in crates/scene-core/src/world_follow.rs.
const REACH_BACK := 2.0
const REACH_SIDE := 3.0
const EPSILON := 1e-3
var failures := 0
var errors := preload("res://tests/run.gd").ErrorCapture.new()

class QuietWorld extends "res://scenes/SpatialTerminalWorld.gd":
	func _ready(): add_child(fx_camera)
	func _process(_dt): pass
	func _exit_tree(): pass

class QuietSurface extends TerminalSurface3D:
	func _ready(): pass

func check(ok: bool, message: String) -> void:
	print("PASS " if ok else "FAIL ", message)
	if not ok: failures += 1

func _initialize() -> void:
	OS.add_logger(errors)
	var scratch := OS.get_cache_dir().path_join("spatial-scenery-camera-%d" % OS.get_process_id())
	for kind in ["CONFIG", "STATE", "DATA", "CACHE"]:
		OS.set_environment("XDG_%s_HOME" % kind, scratch.path_join(kind))
	run.call_deferred()

## A wall at `x`, seen from 10 units in front along +Z, looking down -Z.
func _surface(world: Node3D, x: float) -> TerminalSurface3D:
	var surface := QuietSurface.new()
	world.add_child(surface)
	surface.global_position = Vector3(x, 0, 0)
	var pose := Camera3D.new()
	surface.add_child(pose)
	pose.position = Vector3(0, 0, 10)
	return surface

func _rest(world: Node3D, surface: TerminalSurface3D) -> Dictionary:
	return Motion.pose(surface.eye, surface.forward, surface.up, world.proj_rect)

## The wall's depth from its eye, as `_scenery_frame` measures it.
func _depth(surface: TerminalSurface3D) -> float:
	var centre := surface.to_global(Vector3(0, 0, surface.surface_lift))
	return (centre - surface.eye).dot(surface.forward)

func _same_lens(view: Camera3D, cam: Camera3D) -> bool:
	return view.global_basis.is_equal_approx(cam.global_basis) and view.near == cam.near \
		and is_equal_approx(view.size, cam.size) and view.frustum_offset.is_equal_approx(cam.frustum_offset) \
		and view.projection == cam.projection

func run() -> void:
	var world := QuietWorld.new()
	root.add_child(world)
	world.scenery_vp = SubViewport.new()
	world.add_child(world.scenery_vp)
	world.cam = Camera3D.new()
	world.cam.near = 0.05
	world.scenery_vp.add_child(world.cam)
	var a := _surface(world, 0.0)
	var b := _surface(world, 30.0)
	world.surfaces = [a, b]
	world.active = 0
	world.ink_active = true
	var depth := _depth(a)

	# Without the ink pass the terminal camera draws scenery itself.
	world.ink_active = false
	check(world._scenery_pass_camera() == world.cam and world.cam.current, "Without ink the terminal camera draws scenery")
	world.ink_active = true

	# At rest both passes share one eye.
	Motion.apply(world.cam, _rest(world, a))
	var view: Camera3D = world._scenery_pass_camera()
	check(view != world.cam and view.current and not world.cam.current, "Ink worlds render scenery from their own camera")
	check(view.get_viewport() == world.scenery_vp, "The scenery camera lives in the scenery viewport")
	check(view.global_position.distance_to(world.cam.global_position) < EPSILON, "At rest the scenery eye is the terminal eye")
	check(_same_lens(view, world.cam), "At rest both cameras share orientation and lens")

	# A deep zoom-out: the terminal backs off 6 wall distances, the scenery at most 2.
	var zoomed := _rest(world, a)
	zoomed.transform.origin = a.eye - a.forward * depth * 6.0
	Motion.apply(world.cam, zoomed)
	view = world._scenery_pass_camera()
	var back: float = (a.eye - view.global_position).dot(a.forward)
	var off_axis: float = (view.global_position - (a.eye - a.forward * back)).length()
	check(back > 0.0 and back < REACH_BACK * depth + EPSILON, "A deep zoom-out pulls scenery back within its reach (%.3f of %.3f)" % [back, REACH_BACK * depth])
	check(back < 6.0 * depth - EPSILON, "The scenery stops short of the terminal's full zoom-out")
	check(off_axis < EPSILON, "A centred zoom-out stays on the wall's axis")
	check(_same_lens(view, world.cam), "A bounded eye keeps the terminal's orientation and lens")

	# A long pan on top of it: sideways travel is bounded too.
	var panned: Dictionary = zoomed.duplicate()
	panned.transform.origin += Vector3.RIGHT * depth * 20.0
	Motion.apply(world.cam, panned)
	view = world._scenery_pass_camera()
	var side: float = (view.global_position - a.eye).dot(Vector3.RIGHT)
	check(side > 0.0 and side < REACH_SIDE * depth + EPSILON, "A long pan moves scenery sideways within its reach (%.3f of %.3f)" % [side, REACH_SIDE * depth])
	var start := view.global_position
	check(start.distance_to(world.cam.global_position) > depth, "After zoom and pan the two passes start from distinct eyes")

	# A flight to the second wall starts from the scenery camera's own pose.
	var destination := _rest(world, b)
	world.camera_motion.reset({"transform": world.cam.global_transform, "rect": world.proj_rect})
	world.camera_motion.retarget(destination, 1.0)
	world.active = 1
	world._start_scenery_flight(b, destination, PackedVector3Array(), false)
	check(world._scenery_motion.moving, "The scenery flight starts with the terminal flight")
	check(world._scenery_motion.frame.transform.origin.distance_to(start) < EPSILON, "The scenery flight departs from its own eye, not the terminal's")
	var dt := 1.0 / 60.0
	var mid_checked := false
	for step in 240:
		if not world.camera_motion.moving and not world._scenery_motion.moving: break
		world.camera_motion.advance(dt)
		world._advance_scenery_flight(dt)
		Motion.apply(world.cam, world.camera_motion.frame)
		view = world._scenery_pass_camera()
		if world.camera_motion.moving and not mid_checked:
			mid_checked = true
			check(view.global_position.distance_to(world._scenery_motion.frame.transform.origin) < EPSILON, "In flight the scenery eye follows its own motion")
			check(view.global_basis.is_equal_approx(world.cam.global_basis), "In flight the scenery keeps the terminal's orientation")
	check(mid_checked, "The flight took more than one frame")
	check(not world.camera_motion.moving and not world._scenery_motion.moving, "Both flights land")
	view = world._scenery_pass_camera()
	check(view.global_position.distance_to(b.eye) < EPSILON and world.cam.global_position.distance_to(b.eye) < EPSILON, "Both passes land on the second wall's rest eye")
	check(_same_lens(view, world.cam), "After landing both cameras share orientation and lens")

	# A session capture holds the scenery camera while the terminal moves.
	var held := view.global_transform
	world.session_transition_capture = {"camera": {"transform": world.cam.global_transform, "rect": world.proj_rect}}
	var nudged := _rest(world, b)
	nudged.transform.origin -= b.forward * depth * 3.0
	Motion.apply(world.cam, nudged)
	view = world._scenery_pass_camera()
	check(view.global_transform.is_equal_approx(held), "A session capture holds the scenery camera")
	world.session_transition_capture = {}
	view = world._scenery_pass_camera()
	check(not view.global_transform.is_equal_approx(held), "Ending the capture lets scenery follow again")

	world.queue_free()
	await process_frame
	for message in errors.take():
		print("FAIL engine error: ", message)
		failures += 1
	print("SPATIAL_SCENERY_CAMERA failures=", failures)
	quit(0 if failures == 0 else 1)
