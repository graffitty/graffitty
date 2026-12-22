extends "res://tests/unit/test_case.gd"
## Cmd+B in Main View refits the docks' area (_run_dock_refresh). Main View
## that the navigation camera frames (another client's area, letterboxed)
## keeps its typing zoom, lean and framing in that camera; the refit used to
## reset it (_refresh_after_resize), so they jumped to rest on Cmd+B and
## eased back. A dock refit must not ask for that reset; a resize still does.
##
## tests/run.gd runs cases before the tree is ready, so no view here is inside
## it and _refresh_after_resize returns at once. These cases check what the
## dock refresh asks for; the GPU smoke checks the drawn camera end to end:
## tests/sidebar_toggle_typing_phone_smoke.gd.
const View := preload("res://scenes/WorkspaceView.gd")
const DOCKS := Vector4(308, 48, 0, 36)


## Records the refits and refreshes the dock refresh asks for.
class RefitView extends View:
	var refits := []
	var refreshes := 0
	func _refresh_after_resize(reset_camera := true) -> void: refits.append(reset_camera)
	func refresh() -> void: refreshes += 1


func _view(overview: bool, docks: Vector4) -> RefitView:
	var view := RefitView.new()
	view.size = Vector2(1280, 800)
	view.overview = overview
	view.dock_insets = docks
	return view


func test_cmd_b_in_main_view_refits_without_resetting_the_camera() -> void:
	for docks in [[DOCKS, Vector4.ZERO], [Vector4.ZERO, DOCKS]]:
		var view := _view(false, docks[0])
		var label := "%s to %s" % docks
		view.set_dock_insets(docks[1])
		expect(view._dock_refresh == View.DOCK_REFIT, "%s: Main View queues a dock refit" % label)
		view._run_dock_refresh()
		expect(view.refits == [false] and view.refreshes == 0,
				"%s: it refits once and keeps the navigation camera (refits %s, refreshes %d)" % [label, view.refits, view.refreshes])
		expect(view._dock_refresh == View.DOCK_IDLE, "%s: nothing stays queued" % label)
		view.free()


## Several dock changes in one frame refit once, with the newest docks.
func test_dock_changes_in_one_frame_refit_once() -> void:
	var view := _view(false, DOCKS)
	view.set_dock_insets(Vector4.ZERO)
	view.set_dock_insets(Vector4(120, 0, 0, 0))
	view._run_dock_refresh()
	expect(view.refits == [false], "One refit without a camera reset (%s)" % [view.refits])
	view.free()


## Navigated, a dock change only refreshes: the camera keeps its place.
func test_navigated_dock_changes_only_refresh() -> void:
	var view := _view(true, DOCKS)
	view.set_dock_insets(Vector4.ZERO)
	view._run_dock_refresh()
	expect(view.refits.is_empty() and view.refreshes == 1, "A plain refresh (refits %s, refreshes %d)" % [view.refits, view.refreshes])
	view.free()
