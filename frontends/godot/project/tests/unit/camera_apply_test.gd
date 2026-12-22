extends "res://tests/unit/test_case.gd"
## CameraMotion.apply draws exactly the frame the workspace projection uses,
## and an unchanged frame writes nothing; the camera eases it follows finish.
##
## A global pose reads back only inside the tree, and tests/run.gd runs before
## its root enters it: tests/camera_apply_smoke.gd runs the check_ cases.
const Motion := preload("res://scenes/CameraMotion.gd")
const Controller := preload("res://scenes/TerminalCameraController.gd")

## A pose with no axis-aligned component, so rounding shows.
func _pose() -> Transform3D:
	return Transform3D(Basis.from_euler(Vector3(0.31, -0.72, 0.19)), Vector3(0.38763258, 1.0966077, 43.84208))

func _frame(pose: Transform3D, rect := Vector4(-0.25105694, -0.11427815, 0.5021174, 0.22896554)) -> Dictionary:
	return {"transform": pose, "rect": rect}

## A camera in the tree, so its global pose reads back, under `parent` if given.
func _camera(root: Node, parent: Node3D = null) -> Camera3D:
	var camera := Camera3D.new()
	camera.near = 0.05
	if parent != null:
		root.add_child(parent)
		parent.add_child(camera)
	else:
		root.add_child(camera)
	return camera

func _drop(node: Node) -> void:
	node.get_parent().remove_child(node)
	node.free()

func check_sub_epsilon_pose_corrections_reach_the_camera(root: Node) -> void:
	var camera := _camera(root)
	var first := _frame(_pose())
	Motion.apply(camera, first)
	# A held camera jumped 1.01e-5 after the approximate check held -0.000012 while
	# the projection moved on. Each of these is below is_equal_approx.
	var moved := _pose()
	moved.origin.x += 2e-6
	var rect: Vector4 = first.rect
	var nudged := Vector4(rect.x + 1e-6, rect.y, rect.z + 1e-6, rect.w)
	expect(moved.is_equal_approx(first.transform) and nudged.is_equal_approx(rect), "The corrections are below is_equal_approx")
	var wrote := Motion.apply(camera, _frame(moved, nudged))
	expect(wrote == (Motion.WROTE_TRANSFORM | Motion.WROTE_SIZE | Motion.WROTE_OFFSET),
			"A sub-epsilon correction writes the pose, size and offset (wrote %d)" % wrote)
	# Node3D keeps its pose orthonormalized, so a pose reads back to f32
	# roundoff of what was set. A camera given the projection's pose directly
	# is that exact reference.
	var reference := _camera(root)
	reference.global_transform = moved
	expect(camera.global_transform == reference.global_transform,
			"The drawn pose is exactly what the projection's pose shows: %s, expected %s" % [
			var_to_str(camera.global_transform), var_to_str(reference.global_transform)])
	expect(camera.global_transform.origin == moved.origin, "The drawn translation is the projection's exactly")
	_drop(reference)
	expect(camera.size == Vector2(nudged.z * camera.near, 0.0).x, "The drawn size is the projection's exactly")
	expect(camera.frustum_offset == Vector2(nudged.x + nudged.z * .5, nudged.y + nudged.w * .5) * camera.near,
			"The drawn offset is the projection's exactly")
	_drop(camera)

func check_an_unchanged_frame_writes_nothing(root: Node) -> void:
	var camera := _camera(root)
	var frame := _frame(_pose())
	expect(Motion.apply(camera, frame) != 0, "The first frame writes")
	for repeat in 3:
		var wrote := Motion.apply(camera, frame.duplicate(true))
		expect(wrote == 0, "Repeat %d of an identical frame writes nothing (wrote %d)" % [repeat, wrote])
	_drop(camera)

func check_an_unchanged_frame_under_a_rotated_scaled_parent_writes_nothing(root: Node) -> void:
	var parent := Node3D.new()
	parent.transform = Transform3D(
			Basis.from_euler(Vector3(0.13, 0.41, -0.27)).scaled(Vector3(1.3, 0.8, 1.1)), Vector3(2.0, -1.0, 3.0))
	var camera := _camera(root, parent)
	var frame := _frame(_pose())
	Motion.apply(camera, frame)
	expect(camera.global_transform.is_equal_approx(frame.transform), "The parent's camera shows the pose")
	for repeat in 3:
		var wrote := Motion.apply(camera, frame)
		expect(wrote == 0, "Repeat %d under a rotated parent writes nothing (wrote %d)" % [repeat, wrote])
	# The parent moving changes what the camera shows; the same frame then writes.
	parent.rotate_y(0.05)
	expect((Motion.apply(camera, frame) & Motion.WROTE_TRANSFORM) != 0, "A moved parent rewrites the same pose")
	expect(camera.global_transform.is_equal_approx(frame.transform), "and the camera shows it again")
	expect(Motion.apply(camera, frame) == 0, "then rests")
	_drop(parent)

## An ease that only approached its target kept moving the drawn camera
## by ulps for seconds after typing, so the scenery never slept.
func test_camera_eases_finish_exactly_at_their_target() -> void:
	for ease in [[1.0, 3.0, 10.0], [3.0, 1.0, 1.5], [0.0124, 0.0, 0.25], [812.5, -40.25, 0.4], [-0.000012, 0.0, 0.25]]:
		var value: float = ease[0]
		var target: float = ease[1]
		var frames := 0
		while value != target and frames < 60 * 120:
			value = Controller.decay_step(value, target, 1.0 / 60.0, ease[2])
			frames += 1
		expect(value == target, "%s eases exactly to %s (got %s after %d frames)" % [ease[0], target, var_to_str(value), frames])
		expect(frames < 60 * 120, "%s reaches %s within two minutes of frames (%d)" % [ease[0], target, frames])
	# Far from the target the ease still takes its usual step.
	var step := Controller.decay_step(1.0, 3.0, 1.0 / 60.0, 1.5)
	expect(step == 1.0 + 2.0 * (1.0 - pow(2.0, -10.0 * (1.0 / 60.0) / 1.5)), "A step far from the target is unchanged")
	expect(Controller.decay_step(1.0, 3.0, 0.0, 1.5) == 1.0, "No time, no step")
