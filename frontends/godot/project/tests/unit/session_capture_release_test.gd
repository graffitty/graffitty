extends "res://tests/unit/test_case.gd"
## A session switch's departure capture holds the ink pass and camera only
## while the host is still switching. A switch that lands on an empty session
## ends without finish_session_transition (RemoteClient's empty-topology
## path). Its capture must not keep terminal text frozen or blank afterwards.
const World := preload("res://scenes/TerminalWorld.gd")

class SwitchingHost extends Node:
	var session_switch_in_progress := true
	var workspace_view: Node

class InkWorld extends World:
	var displayed := {}
	func _camera_base_frame(_eye: Vector3, _forward: Vector3, _up: Vector3, _half_x: float) -> Dictionary:
		return {"transform": Transform3D.IDENTITY, "rect": Vector4(-.5, -.5, 1, 1)}
	func _camera_fx_frame(value: Dictionary, _cursor_uv := Vector2.INF) -> Dictionary: return value
	func _display_camera_frame(value: Dictionary) -> void: displayed = value
	func _update_ink_view() -> void: pass
	func _update_scenery_view() -> void: pass

var DEPARTURE := {"transform": Transform3D(Basis.from_euler(Vector3(.12, -.18, 0)), Vector3(.4, .2, 3)), "rect": Vector4(-.6, -.4, 1.2, .8)}


func _fixture() -> InkWorld:
	var world := InkWorld.new()
	world.host = SwitchingHost.new()
	world.cam = Camera3D.new()
	world.ink_vp = SubViewport.new()
	world.ink_cam = Camera3D.new()
	world.ink_active = true
	world.fx_camera.reset(Vector2(1200, 750))
	return world


func _release(world: InkWorld) -> void:
	world.ink_cam.free()
	world.ink_vp.free()
	world.cam.free()
	world.host.free()
	world.free()


func test_a_switch_in_progress_keeps_the_departure_ink_and_camera() -> void:
	var world := _fixture()
	var layer := Node3D.new()
	world.session_transition_capture = {"camera": DEPARTURE, "layers": [layer], "retiring": []}
	world._prepare_ink_frame()
	expect(world.ink_vp.render_target_update_mode == SubViewport.UPDATE_DISABLED,
		"Binding keeps the last rendered ink until the departure takes its place")
	world._apply_camera_fx()
	expect(world.displayed == DEPARTURE, "Binding keeps the departing camera on screen")
	expect(not world.session_transition_capture.is_empty() and not layer.is_queued_for_deletion(),
		"The capture survives while the host is switching")
	layer.free()
	_release(world)


func test_a_switch_that_ends_without_a_flight_releases_live_ink() -> void:
	var world := _fixture()
	var layer := Node3D.new()
	var retiring := Node3D.new()
	world.session_transition_capture = {"camera": DEPARTURE, "layers": [layer], "retiring": [{"layer": retiring}]}
	world.session_transition_active = true
	world._prepare_ink_frame()
	expect(world.ink_vp.render_target_update_mode == SubViewport.UPDATE_DISABLED, "Fixture starts with the ink pass held")
	# RemoteClient's empty-session path ends the switch without finishing it.
	world.host.session_switch_in_progress = false
	world._prepare_ink_frame()
	expect(world.ink_vp.render_target_update_mode == SubViewport.UPDATE_ONCE,
		"The next frame renders live terminal ink again")
	expect(world.session_transition_capture.is_empty(), "The stale capture is dropped")
	expect(layer.is_queued_for_deletion() and retiring.is_queued_for_deletion(),
		"Its departure layers and retiring pieces are released")
	expect(not world.session_transition_active, "No session flight remains active")
	world._apply_camera_fx()
	expect(world.displayed != DEPARTURE, "Camera updates follow input again instead of the departure")
	_release(world)


func test_a_stale_capture_releases_the_camera_before_any_ink_frame() -> void:
	# An idle window may update its camera before it draws another frame.
	var world := _fixture()
	world.session_transition_capture = {"camera": DEPARTURE, "layers": [], "retiring": []}
	world.host.session_switch_in_progress = false
	world._apply_camera_fx()
	expect(world.session_transition_capture.is_empty() and world.displayed != DEPARTURE,
		"The camera path drops the stale capture too")
	world._prepare_ink_frame()
	expect(world.ink_vp.render_target_update_mode == SubViewport.UPDATE_ONCE, "Ink renders on the following frame")
	_release(world)


func test_a_landing_without_a_surface_ends_the_session_effect() -> void:
	# The destination bound no surface (or its wall): no flight can start.
	var world := _fixture()
	var layer := Node3D.new()
	var retiring := Node3D.new()
	world.session_transition_capture = {"camera": DEPARTURE, "layers": [layer], "retiring": [{"layer": retiring}]}
	world.session_transition_active = true
	world.finish_session_transition()
	expect(world.session_transition_capture.is_empty(), "The capture is consumed")
	expect(layer.is_queued_for_deletion() and retiring.is_queued_for_deletion(), "Its departure layers are released")
	expect(not world.session_transition_active, "The session effect does not leak into the next tab switch")
	expect(world._flight_side() == 1.0 and not world.dust_effect(), "Tab switches use their own flight again")
	_release(world)
