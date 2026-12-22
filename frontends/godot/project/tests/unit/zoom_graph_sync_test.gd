extends "res://tests/unit/test_case.gd"
## While Fit To Main View animates the camera, the graph syncs once per frame,
## at the frame's draw flush (_flush_before_draw). The zoom's tween steps
## after _process. Before, a dock refresh in a Cmd+B slide (refresh() syncs at
## once), or the flush a camera move after the last frame's flush leaves for
## this one (_invalidate_headers), synced, and then the step's own flush synced
## again: two syncs before one draw (flat_3d_dock_slide_interrupt_smoke.gd
## --interrupt-graph on the normal render loop: interrupt-toggle-main and
## interrupt-late-main slide draws, interrupt-reference-main draw 3).
## When the zoom ends, a refresh syncs at once again (the landing's show_main).
##
## The view runs outside the tree (tests/run.gd); the draw flush and the
## frame's flushes are called as held_fit_graph_sync_test.gd calls them, and
## the GPU smoke checks the drawn frames end to end.
const Held := preload("res://tests/unit/held_fit_graph_sync_test.gd")


## Zooming as WorkspaceView._inspecting() reads its tween, without a tree.
class ZoomView extends Held.RecordingView:
	var zooming := true
	func _inspecting() -> bool: return zooming


func _zooming() -> ZoomView:
	var view := ZoomView.new()
	var fit := Held.HeldFit.new()
	fit.held = false
	view._fit_reflow = fit
	return view


## A refresh (the dock slide's, or the landing's show_main): it ends with its sync.
func _refresh(view: ZoomView) -> void:
	view._refreshing = true
	view._sync_links_after_refresh()
	view._refreshing = false


## One of a zoom frame's graph updates.
func _step(held: Held, view: ZoomView, step: String) -> void:
	match step:
		"dock refresh": _refresh(view)
		"zoom step": held._camera(view)
		"server layout": held._layout(view)


func test_a_zoom_frame_syncs_the_graph_once_before_its_draw() -> void:
	var held: Held = Held.new()
	# The early flush is a camera flush too.
	for steps in [["dock refresh", "zoom step"], ["zoom step", "zoom step"], ["zoom step", "server layout"]]:
		var label: String = ", then ".join(PackedStringArray(steps))
		var view := _zooming()
		for step in steps: _step(held, view, step)
		expect(view.syncs.is_empty(), "%s: nothing syncs before the draw flush (%s)" % [label, view.syncs])
		expect(RenderingServer.frame_pre_draw.is_connected(view._flush_before_draw), "%s: the draw flush is queued" % label)
		held._draw(view)
		expect(view.syncs == [&"flush"], "%s: one sync, at the draw flush (%s)" % [label, view.syncs])
		expect(not view._links_dirty, "%s: nothing is left for the next frame" % label)
		# The next zoom frame syncs once too.
		held._camera(view)
		held._draw(view)
		expect(view.syncs == [&"flush", &"flush"], "%s: the next frame syncs once (%s)" % [label, view.syncs])
		held._free(view)
	failures.append_array(held.failures)


## The landing frame: the zoom's last dock refresh waits; the tween finishes
## and show_main's refresh syncs at once, covering it; the draw flush finds
## nothing left.
func test_the_landing_refresh_syncs_at_once() -> void:
	var held: Held = Held.new()
	var view := _zooming()
	_refresh(view)
	expect(view.syncs.is_empty(), "The zoom's dock refresh waits for the draw (%s)" % [view.syncs])
	view.zooming = false
	_refresh(view)
	expect(view.syncs == [&"refresh"], "The landing's refresh syncs at once (%s)" % [view.syncs])
	held._draw(view)
	expect(view.syncs == [&"refresh"], "The draw flush has nothing left (%s)" % [view.syncs])
	held._free(view)
	failures.append_array(held.failures)


## No zoom, no hold: a refresh and a camera move each sync at once, as before.
func test_without_a_zoom_syncs_run_at_once() -> void:
	var held: Held = Held.new()
	var view := _zooming()
	view.zooming = false
	_refresh(view)
	held._camera(view)
	expect(view.syncs == [&"refresh", &"flush"], "Each syncs at once (%s)" % [view.syncs])
	expect(not RenderingServer.frame_pre_draw.is_connected(view._flush_before_draw), "Nothing waits for the draw")
	held._free(view)
	failures.append_array(held.failures)
