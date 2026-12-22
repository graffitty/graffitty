extends SceneTree
## Verifies that an authored 3D world opened on an empty workspace (e.g. a newly
## opened Multi-Monitor Subtabs slot with 0 panes) still frames its resting wall,
## mounts the workspace sheet, computes its UV projection, and renders workspace
## drag previews before the first pane arrives.
## godot --headless --path . --script tests/empty_3d_world_subtab_smoke.gd

const World := preload("res://scenes/SpatialTerminalWorld.gd")
const Surface := preload("res://scenes/TerminalSurface3D.gd")
const Layout := preload("res://scenes/WorkspaceLayout.gd")

var failures := 0


class FakeCanvas extends SubViewport:
	func _init() -> void:
		size = Vector2i(800, 600)


class FakeTabBar extends Control:
	var tabs := Control.new()
	func _init() -> void:
		add_child(tabs)


class FakeAgentLinks extends Control:
	var wire_layer: Node = null


class FakeView extends Control:
	var canvas := FakeCanvas.new()
	var overview := false
	var navigation_zoom := 1.0
	var navigation_center := Vector2(400, 300)
	var tab_bar := FakeTabBar.new()
	var panes := {}
	var boundary := Panel.new()
	var agent_links := FakeAgentLinks.new()
	var canvas_root := Control.new()
	var raster_region := Rect2(0, 0, 800, 600)
	var _region := preload("res://scenes/WorkspaceRegion.gd").new()
	func _init() -> void:
		size = Vector2(800, 600)
		boundary.visible = false
		agent_links.visible = false
		canvas.add_child(canvas_root)
		canvas_root.add_child(boundary)
		canvas_root.add_child(agent_links)
		add_child(canvas)
		add_child(tab_bar)
	func uses_navigation_camera() -> bool: return overview
	func is_overview() -> bool: return overview
	func workspace_region() -> RefCounted:
		_region.configure(size, Vector4(0, 34, 0, 0))
		return _region
	func main_frame() -> Dictionary: return {"center": Vector2(400, 300), "zoom": 1.0}
	func content_rect() -> Rect2: return Rect2(0, 34, 800, 566)
	func viewport_content_rect() -> Rect2: return Rect2(0, 34, 800, 566)
	func _foreground_rect() -> Rect2: return Rect2(0, 34, 800, 566)
	func canvas_size() -> Vector2: return Vector2(800, 600)
	func sync_canvas() -> void: pass
	func update_raster_region() -> void: pass
	func set_dock_insets(_v: Vector4) -> void: pass
	func set_connection_transition(_active: bool) -> void: pass


class FakeConnection extends Node:
	var url := "ws://local"
	var workspace := "$1"
	var available_sessions: Array = [{"id": "$1", "name": "one"}, {"id": "$2", "name": "two"}]


class FakeBackend extends RefCounted:
	var is_remote := true
	var connection: Node
	func sync_window_area(_host: Node) -> void: pass
	func note_activity(_host: Node) -> void: pass
	func transition_layout_ready(_host: Node) -> bool: return true


class FakeHost extends Node:
	var session_backend := FakeBackend.new()
	var workspace_layout := Layout.new()
	var workspace_view := FakeView.new()
	var sessions := {}
	var chromiums := {}
	var initial_surface: Node = null
	var initial_surfaces: Array = []
	var instant_workspace_switch := true
	var session_switch_in_progress := false
	var restoring_window := true
	var active_session_id := -1
	var pane_focus := ""
	var chromium_panel: Node = null
	var world_container: Control = Control.new()
	var terminal_config: RefCounted = preload("res://graffitty/terminal_config.gd").new()
	var effect_control := preload("res://scenes/EffectControl.gd").new()
	var ui := preload("res://scenes/TerminalUI.gd").new()
	signal session_requested(index: int)
	signal ui_changed
	func _init() -> void:
		ui.host = self
		var conn := FakeConnection.new()
		session_backend.connection = conn
		add_child(conn)
		add_child(workspace_view)
		add_child(world_container)
		workspace_layout.tabs.append({"id": -2, "title": "", "focused": "", "slot_anchor": 1, "slot": 1, "tree": {"windows": [], "tiling": true}})
		workspace_layout.active = -2
	func session_count() -> int: return 0
	func get_terminal_tabs() -> Array: return []
	func set_tabs(_defs: Array) -> void: pass
	func _sync_world_chrome_clip() -> void: pass
	func _refresh_workspace_layout() -> void: pass
	func session_model(_id: int) -> Node: return null
	func activate_session(_pair: Dictionary) -> void: pass
	func is_terminal_pane(_key: String) -> bool: return false
	func is_chromium_pane(_key: String) -> bool: return false


class AuthoredWorld extends World:
	var authored_wall: Surface
	var second_wall: Surface
	func _build_world() -> void:
		# Place two authored 3D walls away from the origin so both initial
		# framing and cross-session 3D wall flights are verifiable.
		authored_wall = Surface.new()
		authored_wall.surface_id = "authored_wall_0"
		authored_wall.canvas = Vector2(3.2, 2.0)
		authored_wall.position = Vector3(4.0, 2.5, -6.0)
		var view_pose := Camera3D.new()
		view_pose.name = "ViewPose"
		view_pose.position = Vector3(0.0, 0.0, 2.4)
		view_pose.fov = 55.0
		authored_wall.add_child(view_pose)
		add_child(authored_wall)
		second_wall = Surface.new()
		second_wall.surface_id = "authored_wall_1"
		second_wall.canvas = Vector2(3.2, 2.0)
		second_wall.position = Vector3(-5.0, 3.0, -4.0)
		var view_pose_2 := Camera3D.new()
		view_pose_2.name = "ViewPose"
		view_pose_2.position = Vector3(0.0, 0.0, 2.4)
		view_pose_2.fov = 55.0
		second_wall.add_child(view_pose_2)
		add_child(second_wall)
		surfaces = [authored_wall, second_wall]
		_build_walls()


func _initialize() -> void:
	run.call_deferred()


func check(ok: bool, message: String) -> void:
	print(("PASS " if ok else "FAIL ") + message)
	if not ok: failures += 1


func run() -> void:
	root.size = Vector2i(800, 600)
	await process_frame
	var host := FakeHost.new()
	root.add_child(host)
	var world := AuthoredWorld.new()
	world.host = host
	root.add_child(world)
	await process_frame

	var authored := world.authored_wall
	var second := world.second_wall
	check(world.active == -1 and world.surfaces.is_empty() and world.spare_places.size() == 2,
		"Empty subtab keeps authored 3D walls in spare_places without inventing a pane")
	check(world.pose_eye.is_equal_approx(authored.eye) and not world.pose_eye.is_equal_approx(Vector3.ZERO),
		"3D camera frames the authored wall immediately instead of sitting at Vector3.ZERO")
	check(world.uv_du != Vector3.ZERO and world.uv_dv != Vector3.ZERO,
		"3D sheet UV basis is computed on an empty subtab so pointer rays and drag previews work")
	var wall: MeshInstance3D = world.walls.get(authored.id)
	check(wall != null and wall.visible and wall.material_override != null,
		"Resting wall mesh is visible with the workspace sheet material mounted")
	check(world.ink_active and wall.layers == World.INK_MASK and world.ink_overlay != null and world.ink_overlay.visible,
		"Empty subtab renders the workspace sheet in the foreground ink pass (above 3D scenery, never occluded behind it)")
	world.set_workspace_render_region(Rect2(0.0, 0.0, 1.0, 1.0))
	check(world.fx_mat != null and bool(world.fx_mat.get_shader_parameter("workspace_canvas")),
		"Workspace render region updates shader uniforms on an empty subtab for drag previews")
	world.enter_empty_workspace()
	check(world.pose_eye.is_equal_approx(authored.eye) and world.uv_du != Vector3.ZERO and wall.visible,
		"enter_empty_workspace preserves framed wall, camera pose, and UV basis")

	# Zooming on an empty 3D subtab must step camera + ink_cam + render region smoothly every frame.
	var before_eye: Vector3 = world.proj_eye
	host.workspace_view.overview = true
	host.workspace_view.navigation_zoom = 0.65
	world._apply_camera_fx()
	world._process_body(0.016)
	world._prepare_ink_frame()
	check(not world.proj_eye.is_equal_approx(before_eye) and world.ink_cam.global_transform.is_equal_approx(world.cam.global_transform),
		"Zooming an empty 3D subtab smoothly updates both main and foreground ink cameras every frame")

	host.workspace_view.navigation_zoom = 0.25
	world._apply_camera_fx()
	world._process_body(0.016)
	world._prepare_ink_frame()
	var background := world.scenery_vp.get_camera_3d()
	var sheet_centre: Vector3 = world.uv_origin + (world.uv_du + world.uv_dv) * 0.5
	var depth := (sheet_centre - authored.eye).dot(authored.forward)
	var ink_depth := (sheet_centre - world.ink_cam.global_position).dot(authored.forward)
	var scene_depth := (sheet_centre - background.global_position).dot(authored.forward)
	check(background == world._scenery_cam and is_equal_approx(ink_depth / depth, 4.0)
		and absf(scene_depth / depth - 2.413) < 0.001,
		"At 25% zoom only scenery limits pullback, with ink at four sheet depths")
	check(world.ink_cam.global_basis.is_equal_approx(background.global_basis)
		and (background.cull_mask & World.INK_MASK) == 0,
		"Both passes keep the same orientation and independent visibility masks")

	# Session switch on an empty 3D subtab follows the new session's wall with a 3D flight.
	host.workspace_view.overview = false
	host.workspace_view.navigation_zoom = 1.0
	host.session_switch_in_progress = true
	world.begin_session_transition(true, 1.0)
	check(not world.session_transition_capture.is_empty(),
		"begin_session_transition captures departing camera even on an empty 3D subtab")
	host.session_backend.connection.workspace = "$2"
	world.enter_empty_workspace()
	world.finish_session_transition()
	host.session_switch_in_progress = false
	check(world.camera_motion.moving and world.fly_dur > 0.0,
		"finish_session_transition flies the empty 3D subtab to the new session's wall")
	check(world._display_surface() == second and world.pose_eye.is_equal_approx(second.eye),
		"Empty 3D subtab seats on the new session's authored wall instead of staying stale on wall 0")
	world._end_tab_transition()
	check(world.walls[second.id].visible and not world.walls[authored.id].visible,
		"Ending the session transition leaves the destination session's wall visible")
	world._prepare_ink_frame()
	var transition_mask: int = preload("res://scenes/TransitionInk.gd").MASK
	check(
		world.fly_dur > 0.0
		and world.ink_active
		and world.walls[second.id].layers == World.INK_MASK
		and (world.cam.cull_mask & (World.INK_MASK | transition_mask)) == 0
		and world.ink_overlay != null and world.ink_overlay.visible
		and world.ink_cam.global_transform.is_equal_approx(world.cam.global_transform),
		"3D session flight keeps the ink overlay active and isolated from scenery after tab transition ends while fly_dur > 0",
	)

	world._step_navigation(world.fly_dur * 0.5)
	world._prepare_ink_frame()
	check(world.camera_motion.moving and world._scenery_motion.moving
		and world.ink_cam.global_basis.is_equal_approx(background.global_basis)
		and not world.ink_cam.global_position.is_equal_approx(background.global_position),
		"Scenery and ink follow the flight on the same clock from different eyes")
	world._step_navigation(world.fly_dur + 0.1)
	world._prepare_ink_frame()
	check(not world.camera_motion.moving and not world._scenery_motion.moving
		and world.ink_cam.global_transform.is_equal_approx(background.global_transform),
		"Both views converge at the destination Main View")

	world.queue_free()
	host.queue_free()
	await process_frame
	print("empty_3d_world_subtab_smoke: %d failure(s)" % failures)
	quit(0 if failures == 0 else 1)
