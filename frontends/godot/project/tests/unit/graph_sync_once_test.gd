extends "res://tests/unit/test_case.gd"
## One graph sync per frame (graph_dock_slide_sync smoke, floating-settling):
## - a direct sync reads everything as it is now, so a flush queued earlier
##   (physics at frame_pre_draw) has nothing left, unless the sync dirtied the
##   links again or a refit still has to sync after itself;
## - a received topology and the shared move it starts sync once
##   (lay_out_then_shared_move): with the move's offsets, or the layout's
##   when nothing moves.
const View := preload("res://scenes/WorkspaceView.gd")


## Records syncs instead of reaching the overlays; a shared move syncs as
## its first frame does when anything moves.
class RecordingView extends View:
	var syncs: Array = []
	var dirty_during_sync := false
	func _sync_chromium_links() -> void:
		syncs.append(_sync_source)
		if dirty_during_sync: _dirty_links(&"raster")
	func animate_shared_move(previous: Dictionary) -> void:
		if not previous.is_empty(): _sync_links_from(&"remote_move")


func _view() -> RecordingView:
	return RecordingView.new()


func _free(view: RecordingView) -> void:
	view.agent_links.free()
	view.free()


## refresh() as it ends: its graph sync.
func _refresh(view: RecordingView) -> Callable:
	return func() -> void:
		view._refreshing = true
		view._sync_links_after_refresh()
		view._refreshing = false


func test_a_direct_sync_leaves_nothing_for_the_flush() -> void:
	var view := _view()
	view._dirty_links(&"drag")
	view._sync_links_from(&"remote_move")
	expect(not view._links_dirty, "Physics' pending flush has nothing left after the tween's sync")
	expect(view.syncs == [&"remote_move"], "One sync (%s)" % [view.syncs])
	_free(view)


func test_a_sync_keeps_what_still_needs_one() -> void:
	var view := _view()
	view._links_after_refit = true
	view._dirty_links(&"drag")
	view._sync_links_from(&"remote_move")
	expect(view._links_dirty, "A pending refit still syncs after itself")
	view._links_after_refit = false
	view._links_dirty = false
	view.dirty_during_sync = true
	view._sync_links_from(&"drag")
	expect(view._links_dirty, "Links the sync itself dirtied stay dirty")
	_free(view)


func test_a_topology_and_its_shared_move_sync_once() -> void:
	var view := _view()
	view.lay_out_then_shared_move(_refresh(view), {"id": 1})
	expect(view.syncs == [&"remote_move"], "Moving: the move's first frame syncs, the layout does not (%s)" % [view.syncs])
	expect(not view._links_dirty, "Nothing is left for the flush")
	view.syncs.clear()
	view.lay_out_then_shared_move(_refresh(view), {})
	expect(view.syncs == [&"refresh"], "Nothing moves: the layout syncs once (%s)" % [view.syncs])
	expect(not view._links_dirty, "Nothing is left for the flush either")
	view.syncs.clear()
	# A layout that did not run (the view is not presenting) syncs nothing
	# here; dirt from elsewhere waits for its own flush.
	view._dirty_links(&"camera")
	view.lay_out_then_shared_move(func() -> void: pass, {})
	expect(view.syncs.is_empty(), "No layout, no sync (%s)" % [view.syncs])
	expect(view._links_dirty, "The camera's flush still syncs")
	_free(view)


## Panes physics moved wait for this frame's draw flush: an earlier flush (a
## pane's rect signal) leaves them, so a topology later in the frame syncs
## once with its own layout. Any other reason syncs at once.
func test_physics_moves_wait_for_the_draw_flush_only_when_one_is_queued() -> void:
	var view := _view()
	view._dirty_links(&"drag")
	expect(not view._links_wait_for_draw(), "Without a queued draw flush nothing waits")
	RenderingServer.frame_pre_draw.connect(view._flush_before_draw, CONNECT_ONE_SHOT)
	expect(view._links_wait_for_draw(), "Physics alone waits for the draw flush")
	view._dirty_links(&"camera")
	expect(not view._links_wait_for_draw(), "A camera move syncs at once")
	RenderingServer.frame_pre_draw.disconnect(view._flush_before_draw)
	_free(view)
