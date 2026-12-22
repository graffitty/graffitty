extends "res://tests/unit/test_case.gd"
## WorkspaceView._animate_inspection samples scene-core `inspection` through
## SceneInspection. The curve itself is tested in Rust; this checks the binding.


func test_inspection_binding_matches_the_godot_tween() -> void:
	var inspection: RefCounted = ClassDB.instantiate("SceneInspection")
	expect(is_equal_approx(inspection.seconds(), 0.3), "Fits run 0.3 s")
	for progress in [0.0, 0.1, 0.25, 0.5, 0.75, 0.9, 1.0]:
		var godot := Tween.interpolate_value(0.0, 1.0, progress, 1.0, Tween.TRANS_CUBIC, Tween.EASE_IN_OUT) as float
		expect(absf(inspection.weight(progress) - godot) < 1e-6, "Weight matches TRANS_CUBIC EASE_IN_OUT at %s" % progress)


func test_inspection_camera_moves_centre_linearly_and_zoom_geometrically() -> void:
	var inspection: RefCounted = ClassDB.instantiate("SceneInspection")
	var start := Vector2(200, 100)
	var target := Vector2(125, 50)
	var half: Vector3 = inspection.sample(start, 1.0, target, 4.0, 0.5)
	expect(Vector2(half.x, half.y).is_equal_approx(Vector2(162.5, 75)), "Centre is halfway at half time")
	expect(absf(half.z - 2.0) < 1e-5, "Zoom is the geometric mean at half time")
	var done: Vector3 = inspection.sample(start, 1.0, target, 4.0, 1.0)
	expect(Vector2(done.x, done.y) == target and done.z == 4.0, "The fit lands exactly on its target")
	var begun: Vector3 = inspection.sample(start, 1.0, target, 4.0, 0.0)
	expect(Vector2(begun.x, begun.y) == start and begun.z == 1.0, "The fit starts exactly at its start")


func test_inspection_fades_are_linear_in_time_from_the_shown_opacity() -> void:
	var inspection: RefCounted = ClassDB.instantiate("SceneInspection")
	expect(is_equal_approx(inspection.fade(0.0, 1.0, 0.25), 0.25), "Fade in is linear")
	expect(is_equal_approx(inspection.fade(0.5, 0.0, 0.5), 0.25), "A reversed fit starts from the shown opacity")
	expect(is_equal_approx(inspection.fade(0.0, 1.0, 3.0), 1.0), "Fades clamp at the end")
