extends "res://tests/unit/test_case.gd"
## The kit loads a world's surfaces and navigation graph from scene
## data (`asset_directory`, `navigation_graph`), so world scripts need no loader.
const Kit := preload("res://scenes/TerminalWorld3D.gd")


func _write(path: String, value: Dictionary) -> void:
	DirAccess.make_dir_recursive_absolute(path.get_base_dir())
	FileAccess.open(path, FileAccess.WRITE).store_string(JSON.stringify(value))


## A kit world with two authored screens under "Surfaces". Front-facing
## views need the scene tree; they are covered by terminal_world_kit_smoke.gd.
func _world() -> Node:
	var world: Node = Kit.new()
	world.front_facing_views = false
	var container := Node3D.new()
	container.name = "Surfaces"
	world.add_child(container)
	for id in ["gate", "hall"]:
		var surface := TerminalSurface3D.new()
		surface.name = id
		surface.visit_order = 1 if id == "gate" else 0
		container.add_child(surface)
	return world


func _graph() -> Dictionary:
	return {"walls": ["gate", "hall"], "nodes": [[0, 0, 0], [5, 0, 0], [2, 0, 4]], "edges": [[0, 2, 4.5], [1, 2, 5.0]]}


func test_asset_directory_loads_navigation_and_preserves_world_lighting() -> void:
	var directory := cache_directory().path_join("graffitty-kit-loader-%d/assets" % OS.get_process_id())
	_write(directory.path_join("lighting.json"), {"terminal_shade": 0.42, "key_lux": 7.0})
	_write(directory.path_join("navgraph.json"), _graph())
	_write(directory.path_join("camera_routes.json"), {"routes": [{"from": "gate", "to": "hall", "points": [[1, 2, 3]]}]})
	var world := _world()
	world.asset_directory = directory
	world.wall_shade = 0.25
	var light: Dictionary = world._load_world()
	expect(light.is_empty(), "The kit leaves lighting to the world")
	expect(is_equal_approx(world.wall_shade, 0.25), "The authored shade survives navigation loading")
	expect(world.surfaces.map(func(s): return s.id) == ["hall", "gate"], "Surfaces follow visit_order")
	expect(world.authored_surface_count == 2, "Both authored screens count as places")
	expect(world.nav_nodes.size() == 3 and world.nav_node_for_surface == {"gate": 0, "hall": 1}, "navgraph.json loads by surface name")
	expect(world.authored_routes.has(Vector2i(0, 1)) and world.authored_routes.has(Vector2i(1, 0)), "camera_routes.json beside the graph loads both ways")
	world.free()


func test_navigation_graph_may_live_elsewhere() -> void:
	var root := cache_directory().path_join("graffitty-kit-graph-%d" % OS.get_process_id())
	_write(root.path_join("baked/graph.json"), _graph())
	_write(root.path_join("baked/camera_routes.json"), {"routes": [{"from": "hall", "to": "gate", "points": [[0, 1, 0]], "bidirectional": false}]})
	var world := _world()
	world.asset_directory = root.path_join("assets")
	world.navigation_graph = root.path_join("baked/graph.json")
	world._load_world()
	expect(world.nav_nodes.size() == 3, "navigation_graph overrides asset_directory/navgraph.json")
	expect(world.authored_routes.keys() == [Vector2i(1, 0)], "Routes come from the graph's own folder")
	world.free()


func test_launch_directory_wins_and_no_data_keeps_defaults() -> void:
	var world := _world()
	var shade: float = world.wall_shade
	expect(world._load_world().is_empty(), "No asset_directory: kit lighting")
	expect(world.nav_nodes.is_empty() and world.wall_shade == shade, "No asset_directory: straight flights and default shade")
	world.free()
	var directory := cache_directory().path_join("graffitty-kit-launch-%d" % OS.get_process_id())
	_write(directory.path_join("navgraph.json"), _graph())
	world = _world()
	world.asset_directory = "res://missing"
	world.world_dir = directory
	world._load_world()
	expect(world.nav_nodes.size() == 3, "A --world-dir style world_dir wins over asset_directory")
	world.free()
	world = _world()
	world.asset_directory = directory
	world.use_navgraph = false
	world._load_world()
	expect(world.nav_nodes.is_empty(), "use_navgraph = false skips the graph")
	world.free()


func test_front_facing_view_keeps_depth_along_the_normal() -> void:
	# 4 sideways and 3 in front: the view moves onto the normal, 3 in front.
	var screen := Transform3D.IDENTITY
	var view: Transform3D = Kit.front_facing_view(screen, Vector3(4, 0, 3))
	expect(view.origin.is_equal_approx(Vector3(0, 0, 3)), "Depth along the normal is kept, not the 5 unit eye distance (%s)" % view.origin)
	expect((-view.basis.z).is_equal_approx(Vector3.FORWARD) and view.basis.y.is_equal_approx(Vector3.UP), "The view looks straight at the page, upright")
	# A turned, raised, scaled screen and an eye behind its plane.
	screen = Transform3D(Basis(Vector3.UP, 0.6).scaled(Vector3(2, 2, 2)), Vector3(10, 2, -5))
	var normal := screen.basis.z.normalized()
	view = Kit.front_facing_view(screen, screen.origin - normal * 7.0 + screen.basis.x.normalized() * 3.0 + Vector3.UP)
	expect(view.origin.is_equal_approx(screen.origin + normal * 7.0), "The page faces the view at the same depth, from its front")
	expect((-view.basis.z).is_equal_approx(-normal), "The view looks along the screen's inward normal")


## From the retired terminal_world_kit_smoke.gd: scene-only worlds need no glue.
func test_scene_only_worlds_load_without_world_script() -> void:
	var starter: Node = load("res://tests/fixtures/StarterWorld.tscn").instantiate()
	starter.front_facing_views = false
	starter._load_world()
	expect(starter.authored_surface_count == 2 and starter.surfaces.map(func(s): return str(s.name)) == ["Desk", "SecondDesk"], "Nested spaces are discovered in visit order (%s)" % [starter.surfaces.map(func(s): return str(s.name))])
	expect(starter.get_node_or_null("Floor") != null, "Authored scenery remains in the world")
	expect(starter.nav_nodes.is_empty(), "No asset_directory: straight flights")
	starter.free()
	var custom: Node = load("res://tests/fixtures/CustomWorldKit.tscn").instantiate()
	expect(custom.terminal_space_scene == load("res://tests/fixtures/CustomTerminalSpace.tscn"), "A scene-authored terminal space replaces the default")
	expect(custom._find_environment(custom) == custom.get_node("Environment"), "The authored WorldEnvironment is found for adoption")
	custom.free()
