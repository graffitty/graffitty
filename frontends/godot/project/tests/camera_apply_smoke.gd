extends SceneTree
## CameraMotion.apply against cameras in the tree, where a global pose reads
## back (tests/unit/camera_apply_test.gd's check_ cases).
var errors := preload("res://tests/run.gd").ErrorCapture.new()
func _initialize() -> void:
	OS.add_logger(errors)
	run.call_deferred()
func run() -> void:
	var case := preload("res://tests/unit/camera_apply_test.gd").new()
	case.check_sub_epsilon_pose_corrections_reach_the_camera(root)
	case.check_an_unchanged_frame_writes_nothing(root)
	case.check_an_unchanged_frame_under_a_rotated_scaled_parent_writes_nothing(root)
	await process_frame
	case.failures.append_array(errors.take())
	for failure in case.failures: print("FAIL ", failure)
	print("CAMERA_APPLY failures=", case.failures.size())
	quit(0 if case.failures.is_empty() else 1)
