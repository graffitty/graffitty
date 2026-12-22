extends "res://tests/unit/test_case.gd"
const World := preload("res://scenes/TerminalWorld.gd")
const Effects := preload("res://scenes/Effects.gd")

func test_skipped_tab_flight_reveals_destination_and_releases_departure_layers() -> void:
	var world := World.new()
	var wall := MeshInstance3D.new()
	var terminal := Control.new()
	var viewport := SubViewport.new()
	for missing_terminal in [true, false]:
		wall.visible = false
		var graph := Node3D.new()
		var layer := Node3D.new()
		world._start_tab_transition(Vector3.ZERO, Vector3.RIGHT, Vector3.UP, wall, Vector3.BACK,
			null if missing_terminal else terminal, viewport if missing_terminal else null,
			[], {}, [graph], [layer])
		expect(wall.visible, "Skipping a flight reveals the destination when either departure source is missing")
		expect(graph.is_queued_for_deletion() and layer.is_queued_for_deletion(), "Both unused departure layers are released")
		expect(world.tab_fx_wall == null and world.tab_fx_t < 0.0, "The skipped flight leaves no active transition")
	terminal.free()
	viewport.free()
	wall.free()
	world.free()

func test_session_request_keeps_departing_adaptive_tilt_until_topology_arrives() -> void:
	var world := World.new()
	world.fx_cfg = Effects.new()
	var reference := {"transform": Transform3D(Basis.IDENTITY, Vector3(0, 0, 4)), "rect": Vector4(-.5, -.5, 1, 1)}
	var fitted := {"transform": Transform3D(Basis.from_euler(Vector3(.12, -.18, 0)), Vector3(.4, .2, 3)), "rect": Vector4(-.6, -.4, 1.2, .8)}
	world.fx_camera._projection_dt = .25
	var before: Dictionary = world.fx_camera.project(reference, fitted)
	expect(not before.transform.basis.is_equal_approx(reference.transform.basis), "Fixture begins with visible adaptive tilt")
	world.begin_session_transition()
	# A rendered frame may fall between the switch event and its new topology.
	# A query must still return the departing pose, with no neutral-pose flash.
	var waiting: Dictionary = world.fx_camera.project(reference, fitted)
	expect(waiting.transform.is_equal_approx(before.transform) and waiting.rect.is_equal_approx(before.rect),
		"Waiting for the incoming session preserves the displayed tilt, pan and zoom")
	world.free()

class PendingCameraWorld extends World:
	var displayed := {}
	func _camera_base_frame(_eye: Vector3, _forward: Vector3, _up: Vector3, _half_x: float) -> Dictionary:
		return {"transform": Transform3D.IDENTITY, "rect": Vector4(-.5, -.5, 1, 1)}
	func _camera_fx_frame(value: Dictionary, _cursor_uv := Vector2.INF) -> Dictionary: return value
	func _display_camera_frame(value: Dictionary) -> void: displayed = value

func test_session_binding_keeps_the_captured_camera_on_screen() -> void:
	var world := PendingCameraWorld.new()
	world.cam = Camera3D.new()
	var departure := {"transform": Transform3D(Basis.from_euler(Vector3(.12, -.18, 0)), Vector3(.4, .2, 3)), "rect": Vector4(-.6, -.4, 1.2, .8)}
	world.session_transition_capture = {"camera": departure}
	world.fx_camera.reset(Vector2(1200, 750))
	world._apply_camera_fx()
	expect(world.displayed == departure, "A destination camera reset cannot replace the pending departure on screen")
	world.session_transition_capture.clear()
	world._apply_camera_fx()
	expect(world.displayed.transform == Transform3D.IDENTITY, "Normal camera updates resume after the departure is handed to the flight")
	world.cam.free()
	world.free()

class ReadyBackend extends RefCounted:
	var ready := true
	func sync_window_area(_host: Node) -> void: pass
	func note_activity(_host: Node) -> void: pass
	func transition_layout_ready(_host: Node) -> bool: return ready

class ReadyHost extends Node:
	var workspace_view: Node
	var session_backend := ReadyBackend.new()
	func _refresh_workspace_layout() -> void: pass

class ReadyTerminal extends Control:
	var painted := true
	func is_render_snapshot_ready() -> bool: return painted
	func get_grid_size() -> Vector2i: return Vector2i(80, 24)

class StandaloneFlight extends World:
	var prepared_frames := 0
	func _prepare_ink_frame() -> void: prepared_frames += 1

func test_standalone_tab_arrival_waits_for_its_terminal_without_a_workspace_host() -> void:
	var world := StandaloneFlight.new()
	var wall := MeshInstance3D.new()
	world._await_arrival(wall)
	expect(world.prepared_frames == 1, "A standalone window schedules its arrival frame")
	expect(not world._transition_sources_ready(), "Destination geometry waits for a terminal and viewport")
	var viewport := SubViewport.new()
	var terminal := ReadyTerminal.new()
	viewport.add_child(terminal)
	preload("res://scenes/TerminalViewportUpdates.gd").configure(viewport, terminal)
	world.term = terminal
	world.term_vp = viewport
	terminal.painted = false
	expect(not world._transition_sources_ready(), "A standalone window waits for its destination to paint")
	terminal.painted = true
	expect(world._transition_sources_ready(), "A stable local destination can start without a backend acknowledgement")
	world._end_tab_transition()
	world.free()
	viewport.free()
	wall.free()

func test_ready_transition_has_no_fixed_quiet_time_delay() -> void:
	var world := World.new()
	var host := ReadyHost.new()
	var viewport := SubViewport.new()
	var terminal := ReadyTerminal.new()
	viewport.add_child(terminal)
	preload("res://scenes/TerminalViewportUpdates.gd").configure(viewport, terminal)
	world.host = host
	world.term = terminal
	world.term_vp = viewport
	world.fx_cfg = Effects.new()
	host.session_backend.ready = false
	expect(not world._transition_sources_ready(), "Unacknowledged destination geometry still blocks preparation")
	host.session_backend.ready = true
	terminal.painted = false
	expect(not world._transition_sources_ready(), "Unpainted content still blocks preparation")
	terminal.painted = true
	expect(world._transition_sources_ready(), "Matching geometry and painted pixels proceed without an 80 ms sleep")
	terminal.size += Vector2(1, 0)
	expect(not world._transition_sources_ready(false), "A deferred geometry change invalidates the prepared arrival")
	expect(world._transition_sources_ready(false), "Stable geometry can be retried immediately")
	world._cancel_transition_preparation()
	world.free()
	host.free()
	viewport.free()

func test_slow_transition_releases_the_live_workspace_without_ending_a_newer_flight() -> void:
	var world := World.new()
	world._begin_transition_preparation()
	var old_generation := world._tab_fx_generation
	world._begin_transition_preparation()
	var current := world._tab_fx_generation
	world._transition_wait_expired(old_generation, true)
	expect(world.tab_fx_preparing, "An interrupted flight cannot expire the new one")
	world._transition_wait_expired(current, true)
	expect(not world.tab_fx_preparing and world.tab_fx_t < 0, "A missing snapshot releases the live view")
	world._begin_transition_preparation()
	current = world._tab_fx_generation
	world.tab_fx_preparing = false
	world.tab_fx_t = 0.2
	world._transition_wait_expired(current, true)
	expect(world.tab_fx_t == 0.2, "Successful preparation keeps its animation")
	world._transition_wait_expired(current, false)
	expect(world.tab_fx_t < 0, "A missing final paint also releases the live view")
	world.free()


class PlacePeer extends Node:
	var url := "fixture-server"
	var workspace := "$1"
	var available_sessions := [{"id": "$1"}, {"id": "$2"}]

class PlaceBackend extends RefCounted:
	var is_remote := true
	var connection: Node

class PlaceHost extends Node:
	var session_backend := PlaceBackend.new()

func test_session_places_survive_terminal_replacement_and_session_rename() -> void:
	var world := World.new()
	var host := PlaceHost.new()
	var peer := PlacePeer.new()
	host.session_backend.connection = peer
	world.host = host
	var first := TerminalSurface3D.new()
	first.surface_id = "courtyard"
	first.set_meta("place", 0)
	first.session_id = 10
	var second := TerminalSurface3D.new()
	second.surface_id = "palace"
	second.set_meta("place", 1)
	world.surfaces = [first]
	world.spare_places = [second]
	world._seat_session(0)
	expect(world.surfaces[0] == first, "First session occupies the courtyard")
	# A switch replaces all terminal mirrors and initially reuses a free wall.
	peer.workspace = "$2"
	first.session_id = 20
	world._seat_session(0)
	expect(world.surfaces[0] == second and second.session_id == 20, "Second session takes the palace despite a reused mirror slot")
	expect(first in world.spare_places and first.session_id == -1, "The courtyard remains available for its session")
	peer.available_sessions = [{"id": "$2", "name": "renamed"}, {"id": "$1"}]
	peer.workspace = "$1"
	second.session_id = 30
	world._seat_session(0)
	expect(world.surfaces[0] == first and first.session_id == 30, "Returning session keeps its place after reordering, renaming and replacing panes")
	first.free()
	second.free()
	peer.free()
	host.free()
	world.free()

func test_session_arrives_at_reserved_place_even_if_another_tab_holds_it() -> void:
	var world := World.new()
	var host := PlaceHost.new()
	var peer := PlacePeer.new()
	host.session_backend.connection = peer
	world.host = host
	var first := TerminalSurface3D.new()
	first.surface_id = "courtyard"
	first.set_meta("place", 0)
	first.session_id = 10
	var second := TerminalSurface3D.new()
	second.surface_id = "palace"
	second.set_meta("place", 1)
	second.session_id = 20
	world.surfaces = [first, second]
	world.active = 0
	world._seat_session(1)
	expect(world.surfaces[1] == first and first.session_id == 20, "The session's resumed tab lands at the session's reserved place")
	expect(world.active == 1, "Reassigning content preserves the displayed physical surface")
	first.free()
	second.free()
	peer.free()
	host.free()
	world.free()

func test_tab_places_exchange_content_without_changing_the_visible_surface() -> void:
	var world := World.new()
	var first := TerminalSurface3D.new()
	first.surface_id = "first"
	first.session_id = 10
	var second := TerminalSurface3D.new()
	second.surface_id = "second"
	second.session_id = 20
	world.surfaces = [first, second]
	world.terminals = {"first": {"id": 10}, "second": {"id": 20}}
	world._swap_tab_places(0, 1)
	expect(world.surfaces[1] == first, "Destination stays on the currently viewed surface")
	expect(first.session_id == 20 and second.session_id == 10, "Content ownership follows the tab")
	expect(world.terminals.first.id == 20 and world.terminals.second.id == 10, "Retained terminals follow content ownership")
	world._swap_tab_places(1, 0)
	expect(world.surfaces[0] == first and first.session_id == 10, "Returning tabs also stay on the same surface")
	first.free()
	second.free()
	world.free()

func test_changing_effect_kind_clears_current_and_retiring_dust() -> void:
	var world := World.new()
	world.session_transition_active = true
	var outgoing := Node3D.new()
	var incoming := Node3D.new()
	var retired := Node3D.new()
	world.tab_fx_out = [outgoing]
	world.tab_fx_in = [incoming]
	world.tab_fx_stale = [{"layer": retired}]
	world.tab_fx_preparing = true
	var generation: int = world._tab_fx_generation
	world._set_session_transition_active(false)
	expect(world.tab_fx_out.is_empty() and world.tab_fx_in.is_empty() and world.tab_fx_stale.is_empty(), "Tabs inherit no session particles, including retiring ones")
	expect(not outgoing.visible and not incoming.visible and not retired.visible, "Particles hide immediately, before deferred deletion")
	expect(not world.tab_fx_preparing and world._tab_fx_generation > generation, "Pending session captures cannot publish into the tab effect")
	outgoing.free()
	incoming.free()
	retired.free()
	world.free()

func test_fly_away_uses_different_capture_modes_on_one_clock() -> void:
	var world := World.new()
	world.fx_cfg = Effects.new()
	world.session_transition_active = true
	world.fx_cfg.set_option("scene.session_switch", "effect", "fly_away")
	expect(world.dust_effect() and not world.depth_effect(), "Departure uses dust only")
	world._building_switch_arrival = true
	expect(world.depth_effect() and not world.dust_effect() and world.live_arrival(), "Arrival zooms live terminal panes")
	world._building_switch_arrival = false
	world.tab_fx_dur = world._transition_duration()
	expect(is_equal_approx(world.tab_fx_dur, World.FLY_AWAY_ARRIVAL_DELAY + 0.42), "Fly away hands over to the live surface once the zoom-in lands")
	expect(is_equal_approx(world._tab_departure_duration(), World.TAB_FX_LEAVE), "Fly away retains the original departure speed")
	expect(is_equal_approx(world._tab_arrival_duration(), 0.42), "Zoom arrival keeps its short reveal duration")
	expect(is_equal_approx(world._tab_arrival_start(), World.FLY_AWAY_ARRIVAL_DELAY), "Zoom arrival starts almost with the departure, replacing the old screen")
	var departure := world._tab_departure_duration()
	var total := world._transition_duration()
	world.fx_cfg.set_option("scene.session_switch", "effect", "fly_away_and_in")
	expect(not world.live_arrival(), "A flying glyph arrival retains its own drawing state")
	expect(is_equal_approx(world._tab_departure_duration(), departure), "Both flight effects use identical departure duration")
	expect(total < world._transition_duration(), "Removing the flying arrival shortens the overall transition")
	world.free()

func test_live_handoff_waits_for_arrival_not_departure() -> void:
	var world := World.new()
	world.fx_cfg = Effects.new()
	world.session_transition_active = true
	for effect in ["fly_away", "fly_away_and_in"]:
		world.fx_cfg.set_option("scene.session_switch", "effect", effect)
		world.tab_fx_dur = world._transition_duration()
		expect(is_equal_approx(world._tab_arrival_start() + world._tab_arrival_duration(), world.tab_fx_dur), effect + ": the live surface takes over exactly when the arrival lands")
	world.session_transition_active = false
	world.tab_fx_dur = world._transition_duration()
	expect(is_equal_approx(world._tab_arrival_start() + world._tab_arrival_duration(), world.tab_fx_dur), "push_pull: the live surface takes over when the dolly lands")
	world.free()

func test_session_and_tab_effects_are_mutually_exclusive() -> void:
	var world := World.new()
	world.fx_cfg = Effects.new()
	expect(world.depth_effect() and not world.dust_effect(), "Tabs default to zoom, without dust")
	expect(world.live_arrival(), "Push/pull arrives with live terminal output")
	world.session_transition_active = true
	expect(world.dust_effect() and not world.depth_effect(), "Sessions use dust, without tab zoom")
	world.fx_cfg.set_option("scene.session_switch", "effect", "none")
	expect(not world.dust_effect() and not world.depth_effect(), "Disabling session animation does not enable tab animation")
	world.session_transition_active = false
	expect(world.depth_effect(), "The tab choice is independent of the session choice")
	world.free()


func test_tab_goto_keeps_departing_camera_during_destination_activation() -> void:
	var world := PendingCameraWorld.new()
	world.cam = Camera3D.new()
	var departure := {"transform": Transform3D(Basis.from_euler(Vector3(.08, -.12, 0)), Vector3(.2, .1, 5)), "rect": Vector4(-.8, -.5, 1.6, 1.0)}
	world._goto_transition_camera = departure
	world.fx_camera.reset(Vector2(1200, 750))
	world._apply_camera_fx()
	expect(world.displayed == departure, "Destination layout activation during _goto cannot jump-cut the camera to full-pane view")
	world._goto_transition_camera.clear()
	world._apply_camera_fx()
	expect(world.displayed.transform == Transform3D.IDENTITY, "Camera updates resume once _goto releases its departure hold")
	world.cam.free()
	world.free()


class FakeParticles extends Node3D:
	var emitter := MeshInstance3D.new()
	var mesh := MeshInstance3D.new()
	func _init() -> void:
		add_child(emitter)
		add_child(mesh)


class FakeTrail extends Node3D:
	var _node := MeshInstance3D.new()
	func _init() -> void:
		add_child(_node)


func test_ink_pass_stays_active_during_live_handoff_wait() -> void:
	var world := World.new()
	var surface := TerminalSurface3D.new()
	surface.surface_id = "wall_0"
	world.surfaces.append(surface)
	world.walls[surface.id] = surface
	world.active = 0
	world.flat_sheets = false
	world.ink_vp = SubViewport.new()
	world.fly_dur = 0.2
	world.tab_fx_t = -1.0
	world.tab_fx_wall = surface
	expect(world._ink_should_be_active(), "Foreground ink stays active while waiting for the final live handoff frame")
	world.tab_fx_wall = null
	expect(world._ink_should_be_active(), "Foreground ink stays active during 3D camera flight after handoff completes")
	world.fly_dur = 0.0
	expect(world._ink_should_be_active(), "Foreground ink remains active when the 3D camera lands")
	world.ink_vp.free()
	world.ink_vp = null
	expect(not world._ink_should_be_active(), "Ink pass disables only when no ink viewport exists")
	surface.free()
	world.free()


func test_ink_pass_and_transition_masks_stay_isolated_throughout_3d_flight() -> void:
	var transition_script := preload("res://scenes/TransitionInk.gd")
	var expected_scenery_mask: int = 0xFFFFF & ~(World.INK_MASK | transition_script.MASK)
	var world := World.new()
	world.flat_sheets = false
	var wall_0 := TerminalSurface3D.new()
	wall_0.surface_id = "wall_0"
	var wall_1 := TerminalSurface3D.new()
	wall_1.surface_id = "wall_1"
	world.surfaces = [wall_0, wall_1]
	world.walls = {wall_0.id: wall_0, wall_1.id: wall_1}
	world.active = 1
	world.cam = Camera3D.new()
	world.ink_vp = SubViewport.new()
	world.ink_overlay = TextureRect.new()
	var parts := FakeParticles.new()
	var trail := FakeTrail.new()
	world.fx_parts = parts
	world.fx_trail = trail
	var transition_node := Node.new()
	world.transition_ink = transition_node

	var departing := MeshInstance3D.new()
	var arriving := MeshInstance3D.new()
	var retiring := MeshInstance3D.new()
	world.tab_fx_out = [departing]
	world.tab_fx_in = [arriving]
	world.tab_fx_stale = [{"layer": retiring}]

	world.fly_dur = 0.8
	world.tab_fx_t = 0.3
	world.tab_fx_wall = wall_1
	expect(world._ink_should_be_active(), "Ink pass stays requested during 3D transition flight")
	world._set_ink_active(world._ink_should_be_active())

	expect(world.ink_active and world.ink_overlay.visible, "Foreground ink overlay stays visible during 3D transition flight")
	expect(world.cam.cull_mask == expected_scenery_mask, "Scenery camera excludes both ink and TransitionInk layers during 3D flight")
	expect(wall_0.layers == World.INK_MASK and wall_1.layers == World.INK_MASK, "Workspace walls stay on INK_MASK during 3D flight")
	expect(parts.emitter.layers == World.INK_MASK and parts.mesh.layers == World.INK_MASK and trail._node.layers == World.INK_MASK, "Typing particles and cursor trail stay on INK_MASK during 3D flight")
	expect(departing.layers == World.INK_MASK and arriving.layers == World.INK_MASK and retiring.layers == World.INK_MASK, "Unassigned transition layers stay off layer 1 before TransitionInk assigns slots")

	# Simulate TransitionInk slot assignment and verify repeated ink updates preserve those slots.
	departing.layers = 1 << 12
	arriving.layers = 1 << 13
	retiring.layers = 1 << 14
	world._set_ink_active(world._ink_should_be_active())
	expect(departing.layers == (1 << 12) and arriving.layers == (1 << 13) and retiring.layers == (1 << 14), "Repeated ink updates preserve active TransitionInk slot masks")
	expect((departing.layers & world.cam.cull_mask) == 0 and (arriving.layers & world.cam.cull_mask) == 0 and (retiring.layers & world.cam.cull_mask) == 0, "TransitionInk slot layers remain invisible to the 3D scenery camera")

	# Without TransitionInk (non-Forward+ renderers), transition layers fall back to INK_MASK (still excluded from scenery).
	world.transition_ink = null
	world._set_ink_active(world._ink_should_be_active())
	expect(departing.layers == World.INK_MASK and arriving.layers == World.INK_MASK and retiring.layers == World.INK_MASK, "Without TransitionInk, transition layers use INK_MASK")
	expect((departing.layers & world.cam.cull_mask) == 0, "Fallback INK_MASK transition layers remain excluded from 3D scenery")
	world.transition_ink = transition_node

	# Simulate session flight continuing with no tab transition layers (e.g. effect=none or post-handoff fly_dur > 0).
	world.tab_fx_out.clear()
	world.tab_fx_in.clear()
	world.tab_fx_stale.clear()
	world.tab_fx_t = -1.0
	world.tab_fx_wall = null
	world._scenery_dirty = false
	world.fly_dur = 0.4
	expect(world._ink_should_be_active(), "Ink pass remains active during 3D flight even without tab_fx layers")
	world._set_ink_active(world._ink_should_be_active())
	expect(world.ink_active and world.ink_overlay.visible and not world._scenery_dirty, "Plain 3D flight keeps the ink overlay active without toggling passes")
	expect(world.cam.cull_mask == expected_scenery_mask, "Scenery camera still excludes ink and TransitionInk layers during plain 3D flight")
	expect(wall_0.layers == World.INK_MASK and wall_1.layers == World.INK_MASK, "Live terminal wall stays on INK_MASK instead of dropping into scenery depth")

	# Landing must not toggle ink_active or cause a composition pop.
	world._scenery_dirty = false
	world.fly_dur = 0.0
	expect(world._ink_should_be_active(), "Ink pass stays active at landing")
	world._set_ink_active(world._ink_should_be_active())
	expect(world.ink_active and not world._scenery_dirty, "Landing keeps the same ink composition with no pass-switch pop")

	# Explicit fallback (e.g. ink disabled) restores layer 1 and full scenery camera mask.
	world._set_ink_active(false)
	expect(not world.ink_active and not world.ink_overlay.visible and world.cam.cull_mask == 0xFFFFF and wall_1.layers == 1, "Explicit ink disable restores scenery-pass fallback")

	retiring.free()
	arriving.free()
	departing.free()
	transition_node.free()
	parts.free()
	trail.free()
	world.ink_overlay.free()
	world.ink_vp.free()
	world.cam.free()
	wall_1.free()
	wall_0.free()
	world.free()


class BorderView extends Control:
	var canvas := SubViewport.new()
	var boundary := Panel.new()
	var agent_links: Node = null
	var chromium_links: Node = null
	var status_strips := {}
	func _init() -> void:
		size = Vector2(1280, 800)
		var border := StyleBoxFlat.new()
		border.bg_color = Color(0, 0, 0, 0)
		border.border_color = Color("8ecaff")
		border.set_border_width_all(4)
		boundary.add_theme_stylebox_override("panel", border)
		boundary.position = Vector2(0, 32)
		boundary.size = Vector2(1280, 768)
		boundary.modulate.a = 0.75
		boundary.visible = true
	func canvas_size() -> Vector2:
		return size
	func canvas_scale() -> float:
		return 2.0
	func _notification(what: int) -> void:
		if what == NOTIFICATION_PREDELETE:
			if is_instance_valid(boundary): boundary.free()
			if is_instance_valid(canvas): canvas.free()


class BorderHost extends Node:
	var workspace_view := BorderView.new()
	func _notification(what: int) -> void:
		if what == NOTIFICATION_PREDELETE and is_instance_valid(workspace_view):
			workspace_view.free()


class BorderLinks extends Node:
	var wire_layer: Node2D = preload("res://scenes/GraphWireLayer.gd").new()
	func _notification(what: int) -> void:
		if what == NOTIFICATION_PREDELETE and is_instance_valid(wire_layer):
			wire_layer.free()


func _border_kinds(world: Node, displayed: bool) -> Array:
	var kinds := []
	for border in world._workspace_border_captures(displayed):
		kinds.append(border.kind)
		border.drawing.free()
	return kinds


func test_tab_switches_hide_main_view_outline_and_keep_selection_glow() -> void:
	var world := World.new()
	var host := BorderHost.new()
	world.host = host
	for session in [false, true]:
		world.session_transition_active = session
		var label := "A session switch" if session else "A tab switch"
		# Departing pieces copy the displayed view; arriving ones the new tab.
		for displayed in [true, false]:
			var kinds := _border_kinds(world, displayed)
			expect(("main" in kinds) == session, "%s (%s): Main View's outline in its pieces: %s (%s)"
					% [label, "departing" if displayed else "arriving", session, kinds])
	var links := BorderLinks.new()
	host.workspace_view.agent_links = links
	var glow := StyleBoxFlat.new()
	glow.shadow_size = 6
	links.wire_layer.selection_commands = [["draw_style_box", [glow, Rect2(100, 120, 300, 200)]]]
	world.session_transition_active = false
	expect(_border_kinds(world, true) == ["selection"], "A tab switch keeps the selection glow")
	host.workspace_view.agent_links = null
	links.free()
	host.free()
	world.free()


func test_main_boundary_uses_analytic_border_shader_without_viewport_capture() -> void:
	var world := World.new()
	var host := BorderHost.new()
	world.host = host
	# Session switches carry Main View's outline; tab switches leave it out.
	world.session_transition_active = true
	world.fx_cfg = Effects.new()
	world.fx_cfg.set_option("scene.tab_switch", "effect", "push_pull")
	world.terminal_effects = preload("res://scenes/TerminalEffects.gd").new()
	var layers: Array = world._workspace_transition_layers(Vector3.ZERO, Vector3.RIGHT * 4.0, Vector3.DOWN * 2.5)
	expect(layers.size() == 1, "Main View boundary emits one transition layer")
	if layers.size() == 1:
		var layer: Node3D = layers[0]
		var mat: ShaderMaterial = layer._material()
		expect(layer.get_meta("border_layer", "") == "main", "Layer is tagged as the main border")
		expect(mat.get_shader_parameter("border_layer") == true, "Main View boundary renders analytically in the shader")
		expect(mat.get_shader_parameter("border_rect_size").is_equal_approx(Vector2(1280, 768)), "Analytic border carries the logical Main View dimensions")
		expect(is_equal_approx(float(mat.get_shader_parameter("border_width")), 4.0), "Analytic border preserves the 4px stroke width")
		var color: Color = mat.get_shader_parameter("border_color")
		expect(is_equal_approx(color.a, 0.75), "Analytic border preserves overview fade opacity")
		expect(mat.render_priority >= 0, "Border render_priority stays safely above -128 even when shifted behind depth peers")
		expect(mat.render_priority == World.TAB_FX_MAIN_BORDER_PRIORITY, "Main View border uses the dedicated lowest transition priority")
		expect(
			World.TAB_FX_MAIN_BORDER_PRIORITY < World.TAB_FX_SELECTION_BORDER_PRIORITY
			and World.TAB_FX_SELECTION_BORDER_PRIORITY < World.TAB_FX_WIRE_PRIORITY
			and World.TAB_FX_WIRE_PRIORITY < World.TAB_FX_WINDOW_PRIORITY,
			"Main border, selection glow, wires, and panes have strictly increasing render priorities so depth-writing overlays never Z-cull the Main View border",
		)
		expect(World.TAB_FX_MAIN_BORDER_PRIORITY - 128 >= -128, "Back-workspace depth priority stays within Godot's legal [-128, 127] range")
		expect(host.workspace_view.canvas.get_child_count() == 0, "Analytic Main View border allocates zero SubViewport captures")
		layer.free()
	world.terminal_effects.free()
	host.free()
	world.free()
