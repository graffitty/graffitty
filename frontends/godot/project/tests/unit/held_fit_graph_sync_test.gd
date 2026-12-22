extends "res://tests/unit/test_case.gd"
## Fit To Main View's claim holds the frame on screen (FitReflowTransition)
## until the server lays out the claimed area. In a held frame the server's
## layout (lay_out_then_shared_move: refresh) and a camera step (the flush)
## each synced the graph: two syncs before one draw (interrupt-reference-main,
## draw 2; flat_3d_dock_slide_interrupt_smoke.gd
## --interrupt-graph). While the hold shows its capture, syncs wait for the
## frame's draw flush (_flush_before_draw), which syncs once, in either order,
## with the ports placed before the draw and before the next input.
## Without a hold, a refresh still syncs at once (picking sees its layout).
##
## The view runs outside the tree (tests/run.gd), so the draw flush is
## called as _flush_before_draw calls _flush_presentation_updates' graph
## step; the GPU smoke checks the drawn frames end to end.
const View := preload("res://scenes/WorkspaceView.gd")


class RecordingView extends View:
	var syncs: Array = []
	func _sync_chromium_links() -> void: syncs.append(_sync_source)
	func animate_shared_move(_previous: Dictionary) -> void: pass


## FitReflowTransition's hold, as WorkspaceView reads it.
class HeldFit extends Control:
	var held := true
	func holding() -> bool: return held


func _held() -> RecordingView:
	var view := RecordingView.new()
	view._fit_reflow = HeldFit.new()
	return view


func _free(view: RecordingView) -> void:
	if RenderingServer.frame_pre_draw.is_connected(view._flush_before_draw):
		RenderingServer.frame_pre_draw.disconnect(view._flush_before_draw)
	view._fit_reflow.free()
	view.agent_links.free()
	view.free()


## The server's layout for the claim: refresh() ends with its graph sync.
func _layout(view: RecordingView) -> void:
	var lay_out := func() -> void:
		view._refreshing = true
		view._sync_links_after_refresh()
		view._refreshing = false
	view.lay_out_then_shared_move(lay_out, {})


## A camera step: its presentation flush, as _flush_presentation_updates
## syncs the graph outside the draw flush.
func _camera(view: RecordingView) -> void:
	view._dirty_links(&"camera")
	if view._links_dirty and not view._links_wait_for_draw(): view._sync_links_from(&"flush")


## The draw flush: _flush_before_draw's graph step.
func _draw(view: RecordingView) -> void:
	if not RenderingServer.frame_pre_draw.is_connected(view._flush_before_draw): return
	RenderingServer.frame_pre_draw.disconnect(view._flush_before_draw)
	view._flushing_before_draw = true
	if view._links_dirty: view._sync_links_from(&"flush")
	view._flushing_before_draw = false


func test_a_held_frame_syncs_the_graph_once_before_its_draw() -> void:
	for order in ["layout, then camera", "camera, then layout"]:
		var view := _held()
		if order.begins_with("layout"):
			_layout(view)
			_camera(view)
		else:
			_camera(view)
			_layout(view)
		expect(view.syncs.is_empty(), "%s: nothing syncs before the draw flush (%s)" % [order, view.syncs])
		expect(RenderingServer.frame_pre_draw.is_connected(view._flush_before_draw), "%s: the draw flush is queued" % order)
		_draw(view)
		expect(view.syncs == [&"flush"], "%s: one sync, at the draw flush (%s)" % [order, view.syncs])
		expect(not view._links_dirty, "%s: nothing is left for the next frame" % order)
		_free(view)


func test_without_a_hold_the_layout_syncs_at_once() -> void:
	var view := _held()
	(view._fit_reflow as HeldFit).held = false
	_layout(view)
	expect(view.syncs == [&"refresh"], "The layout syncs at once (%s)" % [view.syncs])
	expect(not RenderingServer.frame_pre_draw.is_connected(view._flush_before_draw), "Nothing waits for the draw")
	_camera(view)
	expect(view.syncs == [&"refresh", &"flush"], "A later camera step syncs at once too (%s)" % [view.syncs])
	_free(view)


## The hold ends (the claim's layout is in, the zoom starts): syncs run at
## once again; a draw flush queued while it held finds nothing left.
func test_after_the_hold_syncs_run_at_once() -> void:
	var view := _held()
	_camera(view)
	(view._fit_reflow as HeldFit).held = false
	_layout(view)
	expect(view.syncs == [&"refresh"], "The layout syncs at once after the hold (%s)" % [view.syncs])
	_draw(view)
	expect(view.syncs == [&"refresh"], "The queued draw flush has nothing left (%s)" % [view.syncs])
	_free(view)
