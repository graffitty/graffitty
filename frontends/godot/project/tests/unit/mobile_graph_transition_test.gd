extends "res://tests/unit/test_case.gd"
## Regression tests for Godot mobile session-switch clipping, viewport capture,
## and graph transition jank fixes.

const TerminalWorldScript := preload("res://scenes/TerminalWorld.gd")
const Flat2DWorldScript := preload("res://scenes/Flat2DWorld.gd")
const WorkspaceViewScript := preload("res://scenes/WorkspaceView.gd")
const RetainedViewportScript := preload("res://scenes/RetainedViewport.gd")
const FlightOverlay3DScript := preload("res://scenes/FlightOverlay3D.gd")
const CameraMotionScript := preload("res://scenes/CameraMotion.gd")
const EffectsScript := preload("res://scenes/Effects.gd")


class MockWorld extends Node:
	var tab_fx_t := -1.0
	var fly_dur := 0.0
	var fx_mat: ShaderMaterial = null
	var sheet_origin := Vector2.ZERO
	var sheet_span := Vector2(1200.0, 800.0)
	func sheet_point_at(fraction: Vector2) -> Vector2:
		return sheet_origin + fraction * sheet_span


class MockHost extends Node:
	var world: Node
	var presentation_active := true
	var session_switch_in_progress := true
	var workspace_view: Node
	var sessions: Dictionary = {}
	func is_terminal_pane(key: String) -> bool:
		return key.begins_with("t")


class StubWorkspaceView extends WorkspaceViewScript:
	var raster_calls := 0
	var sync_links_calls := 0
	var header_calls := 0
	func _ready() -> void: pass
	func _sync_chromium_links() -> void:
		sync_links_calls += 1
	func _update_compact_headers(_force := false) -> void:
		header_calls += 1


class SpyFlatWorkspaceView extends Control:
	var raster_calls := 0
	var raster_seen_fly_dur := -1.0
	var raster_seen_tab_fx_t := 0.0
	var raster_seen_camera_moving := true
	var raster_seen_camera_pos := Vector2.ZERO
	var sync_calls := 0
	var header_calls := 0
	var connection_transitions: Array[bool] = []
	var world_ref: Node
	func update_raster_region() -> void:
		raster_calls += 1
		if world_ref != null:
			raster_seen_fly_dur = world_ref.fly_dur
			raster_seen_tab_fx_t = world_ref.tab_fx_t
			raster_seen_camera_moving = world_ref.camera_motion.moving
			raster_seen_camera_pos = world_ref.camera_2d.position
	func _update_compact_headers(_force := false) -> void:
		header_calls += 1
	func _sync_chromium_links() -> void:
		sync_calls += 1
	func set_connection_transition(transitioning: bool) -> void:
		connection_transitions.append(transitioning)


class TestFlat2DWorld extends Flat2DWorldScript:
	var target_frame: Dictionary = {}
	var displayed_frames: Array[Dictionary] = []
	var live_wait_generations: Array[int] = []
	func _ready() -> void: pass
	func _exit_tree() -> void: pass
	func _process(_dt: float) -> void: pass
	func _canvas_camera_target() -> Dictionary:
		return target_frame
	func _display_canvas_camera_frame(frame: Dictionary) -> void:
		displayed_frames.append(frame)
		var eye: Vector3 = frame.transform.origin
		camera_2d.position = Vector2(eye.x, eye.y)
		camera_2d.zoom = Vector2.ONE / (Vector2(frame.rect.z, frame.rect.w) * maxf(eye.z, 0.0001))
	func _wait_for_live_transition_frame(generation: int) -> void:
		live_wait_generations.append(generation)
	func _notify_workspace_projection_changed() -> void: pass


class BudgetWorld extends TerminalWorldScript:
	var shown_keys: Array = []
	var dest_rect := Rect2()
	func _ready() -> void: pass
	func _process(_dt: float) -> void: pass
	func _floating() -> bool: return true
	func _shown_panes() -> Array: return shown_keys.duplicate()
	func _destination_transition_rect() -> Rect2: return dest_rect


class MinimalPaneView extends Control:
	var panes: Dictionary = {}
	var pane_rects: Dictionary = {}


func test_filter_transition_panes_skips_offscreen_graph_panes_and_expands_for_dolly() -> void:
	var rects := {
		"t1": Rect2(100, 100, 400, 300),
		"t2": Rect2(950, 200, 400, 300),
		"t3": Rect2(1350, 200, 400, 300),
		"t4": Rect2(4500, 200, 400, 300),
		"t5": Rect2(-2200, -1800, 400, 300),
	}
	var shown := ["t1", "t2", "t3", "t4", "t5", "t6"]
	var view := Rect2(0, 0, 1000, 800)

	expect(
		TerminalWorldScript.filter_transition_panes(rects, shown, Rect2(), false) == shown,
		"Invalid/empty view rect preserves every shown pane",
	)

	var plain := TerminalWorldScript.filter_transition_panes(rects, shown, view, false)
	expect(
		plain == ["t1", "t2", "t6"],
		"Non-dolly transition keeps visible panes and unmeasured fallbacks while skipping off-screen graph panes (got %s)" % [plain],
	)

	var dolly := TerminalWorldScript.filter_transition_panes(rects, shown, view, true)
	expect(
		dolly == ["t1", "t2", "t3", "t6"],
		"Dolly transition expands cull bounds by 0.5x per side so 2x zoom-in edge panes are not clipped (got %s)" % [dolly],
	)


func test_displayed_capture_density_scales_down_for_zoomed_out_overview() -> void:
	var main_density := TerminalWorldScript.displayed_capture_density(
		Vector2(1080, 1200),
		Rect2(0, 0, 1080, 1200),
		2.625,
		2.625,
	)
	expect(
		is_equal_approx(main_density, 2.625),
		"Main View at 1.0x zoom keeps full high-DPI density (got %s)" % [main_density],
	)

	var overview_density := TerminalWorldScript.displayed_capture_density(
		Vector2(1080, 1200),
		Rect2(-1080, -1200, 3240, 3600),
		2.625,
		2.625,
	)
	expect(
		absf(overview_density - 0.875) < 0.01,
		"3x zoomed-out Overview scales capture density down to screen pixels instead of Main View density (got %s)" % [overview_density],
	)

	var scaled_pane := TerminalWorldScript.displayed_capture_density(
		Vector2(1080, 1200),
		Rect2(-1080, -1200, 3240, 3600),
		2.625,
		2.625,
		0.5,
	)
	expect(
		absf(scaled_pane - 0.4375) < 0.01,
		"Per-pane scale multiplies the displayed capture density (got %s)" % [scaled_pane],
	)


func test_retained_viewport_initial_size_recovers_released_terminal_extent() -> void:
	var vp := SubViewport.new()
	vp.size = Vector2i.ONE
	vp.set_meta("terminal_saved_size", Vector2i(960, 640))
	var recovered := RetainedViewportScript.initial_size(vp)
	expect(
		recovered == Vector2i(960, 640),
		"Released 1x1 terminal viewport recovers saved logical extent instead of 1x1 capture (got %s)" % [recovered],
	)

	var override_vp := SubViewport.new()
	override_vp.size = Vector2i.ONE
	override_vp.size_2d_override = Vector2i(800, 500)
	override_vp.size_2d_override_stretch = true
	var override_recovered := RetainedViewportScript.initial_size(override_vp)
	expect(
		override_recovered == Vector2i(800, 500),
		"Released 1x1 viewport without saved meta falls back to size_2d_override (got %s)" % [override_recovered],
	)

	vp.free()
	override_vp.free()


func test_flight_overlay_size_caps_high_dpi_mobile_preserving_aspect() -> void:
	var desktop := FlightOverlay3DScript.overlay_size(Vector2i(2560, 1440), false)
	expect(
		desktop == Vector2i(2560, 1440),
		"Desktop keeps full viewport resolution for 3D flight overlay (got %s)" % [desktop],
	)

	var foldable := Vector2i(1968, 2184)
	var capped := FlightOverlay3DScript.overlay_size(foldable, true)
	var capped_area := float(capped.x * capped.y)
	var expected_aspect := float(foldable.x) / float(foldable.y)
	var actual_aspect := float(capped.x) / float(capped.y)
	expect(
		capped_area <= FlightOverlay3DScript.MOBILE_PIXEL_BUDGET * 1.02,
		"High-DPI foldable mobile overlay stays within mobile pixel budget (got %s = %.0f px)" % [capped, capped_area],
	)
	expect(
		absf(actual_aspect - expected_aspect) < 0.01,
		"Capped mobile overlay preserves viewport aspect ratio for 1:1 2D/3D projection (got %.4f vs %.4f)" % [actual_aspect, expected_aspect],
	)

	var small_mobile := FlightOverlay3DScript.overlay_size(Vector2i(800, 1200), true)
	expect(
		small_mobile == Vector2i(800, 1200),
		"Mobile viewport already under budget is not shrunk (got %s)" % [small_mobile],
	)


func test_workspace_view_preserves_raster_region_and_pauses_canvas_during_transition() -> void:
	var root := (Engine.get_main_loop() as SceneTree).root
	var host := MockHost.new()
	var world := MockWorld.new()
	host.world = world
	var view := StubWorkspaceView.new()
	view.host = host
	view.size = Vector2(1080, 1200)
	view.raster_region = Rect2(-800, -400, 2800, 1900)
	root.add_child(host)
	root.add_child(world)
	root.add_child(view)

	# During an active transition, update_raster_region must keep the existing
	# Overview raster crop instead of collapsing to Main View (0, 0, canvas_size()).
	world.tab_fx_t = 0.25
	view.update_raster_region()
	expect(
		view.raster_region == Rect2(-800, -400, 2800, 1900),
		"update_raster_region keeps Overview crop during active transition instead of clipping to Main View (got %s)" % [view.raster_region],
	)

	# Per-frame camera interpolation flushes are gated while hidden behind transition.
	expect(
		view._presentation_paused_for_transition(),
		"Presentation updates pause while tab_fx_t >= 0",
	)
	view._raster_dirty = true
	view._links_dirty = true
	view._headers_dirty = true
	view._flush_presentation_updates()
	expect(
		view.sync_links_calls == 0 and view.header_calls == 0 and view._raster_dirty and view._links_dirty,
		"Presentation flush skips hidden chrome/graph sync while tab_fx_t >= 0",
	)

	# Hidden live canvas rendering is paused while transitioning and resumed on end.
	view.set_connection_transition(true)
	expect(
		view.canvas.render_target_update_mode == SubViewport.UPDATE_DISABLED,
		"set_connection_transition(true) disables hidden live canvas SubViewport updates",
	)
	expect(
		not view.agent_links.wire_layer.visible and not view.agent_links.marker_layer.visible and not view.chromium_links.wire_layer.visible,
		"set_connection_transition(true) hides live graph wire and marker layers",
	)

	world.tab_fx_t = -1.0
	view.set_connection_transition(false)
	expect(
		view.canvas.render_target_update_mode == SubViewport.UPDATE_ONCE,
		"set_connection_transition(false) re-enables and prepares live canvas for handoff",
	)
	expect(
		view.agent_links.wire_layer.visible and view.agent_links.marker_layer.visible and view.chromium_links.wire_layer.visible,
		"set_connection_transition(false) restores live graph wire and marker layers",
	)
	expect(
		not view._presentation_paused_for_transition(),
		"Presentation updates resume once transition ends (tab_fx_t < 0)",
	)

	view.free()
	world.free()
	host.free()


func test_flat_2d_world_holds_departure_camera_and_settles_before_handoff() -> void:
	var root := (Engine.get_main_loop() as SceneTree).root
	var host := MockHost.new()
	var spy_view := SpyFlatWorkspaceView.new()
	var world := TestFlat2DWorld.new()
	world.host = host
	host.world = world
	host.workspace_view = spy_view
	spy_view.world_ref = world
	world.add_child(world.camera_2d)
	root.add_child(host)
	root.add_child(spy_view)
	root.add_child(world)

	var departing := Flat2DWorldScript._canvas_camera_frame(Vector2(-300, -150), Vector2(0.5, 0.5))
	var incoming := Flat2DWorldScript._canvas_camera_frame(Vector2(1800, 900), Vector2(0.4, 0.4))
	world.target_frame = incoming
	world.session_transition_capture = {"camera": departing, "layers": [], "retiring": []}

	# While switching, _target_canvas_camera_frame must keep the departing camera.
	host.session_switch_in_progress = true
	var held_frame := world._target_canvas_camera_frame()
	expect(
		Vector2(held_frame.transform.origin.x, held_frame.transform.origin.y).is_equal_approx(Vector2(-300, -150)),
		"Flat2DWorld holds departing camera while session_switch_in_progress is true (got %s)" % [held_frame.transform.origin],
	)
	expect(
		not world.session_transition_capture.is_empty(),
		"Capture stays alive while session switch is still in progress",
	)

	# Empty-session switch ends without finish_session_transition; stale capture releases.
	host.session_switch_in_progress = false
	var released_frame := world._target_canvas_camera_frame()
	expect(
		world.session_transition_capture.is_empty(),
		"Flat2DWorld drops stale session capture when session switch ends without flight",
	)
	expect(
		Vector2(released_frame.transform.origin.x, released_frame.transform.origin.y).is_equal_approx(Vector2(1800, 900)),
		"Flat2DWorld resumes displaying target camera after stale capture drops (got %s)" % [released_frame.transform.origin],
	)

	# At handoff, _finish_transition_2d must settle camera_motion and clear fly_dur
	# BEFORE calling update_raster_region so off-canvas graph panes are never clipped.
	var in_flight := Flat2DWorldScript._canvas_camera_frame(Vector2(600, 300), Vector2(0.75, 0.75))
	world.camera_motion.reset(in_flight)
	world.camera_motion.retarget(incoming, 0.5)
	world.fly_dur = 0.5
	world.fly_t = 0.6
	world.tab_fx_t = 0.4
	world._finish_transition_2d()

	expect(
		spy_view.raster_calls == 1,
		"_finish_transition_2d calls update_raster_region once before live handoff",
	)
	expect(
		spy_view.raster_seen_fly_dur == 0.0 and spy_view.raster_seen_tab_fx_t < 0.0 and not spy_view.raster_seen_camera_moving,
		"update_raster_region runs with settled camera and fly_dur == 0 so Overview crop is measured, not clipped to Main View",
	)
	expect(
		spy_view.raster_seen_camera_pos.is_equal_approx(Vector2(1800, 900)),
		"update_raster_region observes the final destination camera position (got %s)" % [spy_view.raster_seen_camera_pos],
	)
	expect(
		world.live_wait_generations.size() == 1,
		"_finish_transition_2d schedules live transition frame wait",
	)

	world.free()
	spy_view.free()
	host.free()


func test_dust_particle_budget_splits_across_visible_panes_not_offscreen_graph() -> void:
	var host := MockHost.new()
	var view := MinimalPaneView.new()
	view.pane_rects = {
		"t1": Rect2(0, 0, 400, 300),
		"t2": Rect2(450, 0, 400, 300),
		"t3": Rect2(3000, 0, 400, 300),
		"t4": Rect2(4000, 0, 400, 300),
		"t5": Rect2(5000, 0, 400, 300),
		"t6": Rect2(6000, 0, 400, 300),
		"c7": Rect2(100, 100, 300, 200),
	}
	for key in view.pane_rects:
		var pane := Control.new()
		var rect: Rect2 = view.pane_rects[key]
		pane.position = rect.position
		pane.size = rect.size
		view.panes[key] = pane
	host.workspace_view = view
	var world := BudgetWorld.new()
	world.host = host
	world.fx_cfg = EffectsScript.new()
	world.fx_cfg.set_option("scene.session_switch", "dust_particles", 16000)
	world.shown_keys = ["t1", "t2", "t3", "t4", "t5", "t6", "c7"]
	world.dest_rect = Rect2(0, 0, 1000, 800)

	var expected_total := mini(16000, TerminalWorldScript.MOBILE_DUST_PARTICLES) if (OS.has_feature("android") or OS.has_feature("ios")) else 16000
	var expected_per_pane := expected_total / (2 * 2)
	var actual := world.dust_particle_budget()
	expect(
		actual == expected_per_pane,
		"Dust particle budget splits across the 2 visible terminal panes, ignoring off-screen graph panes and non-terminals (got %d, expected %d)" % [actual, expected_per_pane],
	)

	for pane in view.panes.values():
		pane.free()
	world.free()
	view.free()
	host.free()
