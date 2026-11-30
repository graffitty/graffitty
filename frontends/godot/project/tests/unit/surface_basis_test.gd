extends "res://tests/unit/test_case.gd"
## One rendered-sheet basis: uv_basis() is the plane the mesh draws, lift
## included, so every caller (camera fit, rays, overlays) meets the visible page.
## uv_basis() is local_uv_basis() under the node's global transform.


func _surface(lift: float) -> TerminalSurface3D:
	var surface := TerminalSurface3D.new()
	surface.canvas = Vector2(16, 10)
	surface.surface_lift = lift
	return surface


func _basis_point(surface: TerminalSurface3D, uv: Vector2) -> Vector3:
	var frame := surface.local_uv_basis()
	return frame.origin + frame.du * uv.x + frame.dv * uv.y


func test_basis_is_the_drawn_quad() -> void:
	for lift in [0.0, 0.06, 0.5]:
		var surface := _surface(lift)
		var quad := surface.mesh as QuadMesh
		var half := quad.size * 0.5
		var corners := {
			Vector2(0, 0): Vector3(-half.x, half.y, 0), Vector2(1, 0): Vector3(half.x, half.y, 0),
			Vector2(0, 1): Vector3(-half.x, -half.y, 0), Vector2(1, 1): Vector3(half.x, -half.y, 0),
		}
		for uv in corners:
			var drawn: Vector3 = corners[uv] + quad.center_offset
			expect(_basis_point(surface, uv).distance_to(drawn) < 1e-5, "lift %s: uv %s lands on the drawn quad corner" % [lift, uv])
		surface.free()


func test_basis_is_the_drawn_render_region() -> void:
	for lift in [0.0, 0.06, 0.5]:
		var surface := _surface(lift)
		surface.set_render_region(Rect2(-0.25, -0.5, 1.75, 2.0))
		var arrays: Array = (surface.mesh as ArrayMesh).surface_get_arrays(0)
		var vertices: PackedVector3Array = arrays[Mesh.ARRAY_VERTEX]
		var uvs: PackedVector2Array = arrays[Mesh.ARRAY_TEX_UV]
		for i in vertices.size():
			expect(_basis_point(surface, uvs[i]).distance_to(vertices[i]) < 1e-5, "lift %s: render-region vertex %d is on the basis plane" % [lift, i])
		surface.free()


func test_render_region_survives_a_lift_set_and_restored() -> void:
	var surface := _surface(0.06)
	var region := Rect2(-0.25, -0.5, 1.75, 2.0)
	surface.set_render_region(region)
	# Changed and restored in one frame: the world's refit sees no change.
	surface.surface_lift = 0.3
	surface.surface_lift = 0.06
	expect(surface.mesh is ArrayMesh and surface.get_meta("render_region", Rect2()) == region, "The expanded region is still drawn")
	var arrays: Array = (surface.mesh as ArrayMesh).surface_get_arrays(0)
	var vertices: PackedVector3Array = arrays[Mesh.ARRAY_VERTEX]
	var uvs: PackedVector2Array = arrays[Mesh.ARRAY_TEX_UV]
	for i in vertices.size():
		expect(_basis_point(surface, uvs[i]).distance_to(vertices[i]) < 1e-5, "Vertex %d sits on the restored plane" % i)
	surface.canvas = Vector2(20, 12)
	expect(surface.mesh is ArrayMesh and surface.get_meta("render_region", Rect2()) == region, "A new canvas keeps the expanded region too")
	surface.free()
