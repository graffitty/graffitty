extends "res://tests/unit/test_case.gd"
## The page bend: drawing and pointer lookup must agree everywhere on the page.
const Sheet := preload("res://scenes/SheetMath.gd")


func random_pane() -> Rect2:
	var size := Vector2(rng.randf_range(0.2, 1.0), rng.randf_range(0.2, 1.0))
	return Rect2(
		Vector2(rng.randf_range(0.0, 1.0 - size.x), rng.randf_range(0.0, 1.0 - size.y)),
		size,
	)


func random_point(pane: Rect2) -> Vector2:
	return pane.position + Vector2(rng.randf(), rng.randf()) * pane.size


func test_the_pointer_finds_what_the_bend_drew() -> void:
	for n in 1000:
		var pane := random_pane()
		var texture := Vector2(rng.randf_range(300, 4000), rng.randf_range(300, 4000))
		var degrees := rng.randf_range(0.0, 30.0)
		var uv := random_point(pane)
		var back := Sheet.saddle_unproject(
			Sheet.saddle_project(uv, pane, texture, degrees),
			pane,
			texture,
			degrees,
		)
		if not expect(
			back.distance_to(uv) < 1e-4,
			"case %d: %s comes back as %s at %.1f degrees" % [n, uv, back, degrees],
		):
			break


func test_no_bend_draws_the_page_as_it_is() -> void:
	for n in 200:
		var pane := random_pane()
		var uv := random_point(pane)
		expect(
			Sheet.saddle_project(uv, pane, Vector2(1600, 1000), 0.0).distance_to(uv) < 1e-6,
			"case %d: a flat page moves %s" % [n, uv],
		)


func test_the_bend_never_pushes_the_page_off_its_frame() -> void:
	for n in 300:
		var pane := random_pane()
		var texture := Vector2(rng.randf_range(300, 4000), rng.randf_range(300, 4000))
		var degrees := rng.randf_range(0.0, 30.0)
		for corner in [
			pane.position,
			pane.end,
			Vector2(pane.position.x, pane.end.y),
			Vector2(pane.end.x, pane.position.y),
		]:
			var drawn := Sheet.saddle_project(corner, pane, texture, degrees)
			expect(
				pane.grow(1e-5).has_point(drawn),
				"case %d: corner %s drawn outside the page at %.1f degrees" % [n, corner, degrees],
			)


func test_dock_parallax_keeps_the_sheet_and_pointer_aligned() -> void:
	var camera := preload("res://scenes/CameraMotion.gd")._core()
	var wall: Vector3 = camera.flat_wall(Vector2(1600, 1000))
	var u := Vector3.RIGHT * wall.x
	var v := Vector3.DOWN * wall.y
	var origin := -(u + v) * .5
	var frame: Dictionary = camera.sheet_camera(
		Vector3.BACK * wall.z, Vector3.FORWARD, origin, u, v, 1.6, Vector2(.1, -.2),
	)
	var pose: Transform3D = frame.transform
	for uv: Vector2 in [Vector2.ZERO, Vector2.ONE, Vector2(.12, .75)]:
		var local := pose.affine_inverse() * (origin + uv.x * u + uv.y * v)
		var fraction: Vector2 = camera.window_fraction(frame.rect, Vector3(local.x, local.y, -local.z))
		expect(fraction.distance_to(uv) < .00001, "Dock shift keeps the sheet anchored")
		var hit: Vector2 = camera.sheet_hit(fraction, frame.rect, pose.origin, pose.basis, origin, u, v)
		expect(hit.distance_to(uv) < .00001, "Pointer finds the drawn point")
