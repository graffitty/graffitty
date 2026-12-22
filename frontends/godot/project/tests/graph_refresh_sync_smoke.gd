extends SceneTree
## refresh() syncs the graph at once, after its canvas mapping; the flush that
## mapping queued does not sync again. A camera move later in the same frame,
## even after that frame's flush, syncs again before the frame ends, reading
## the newest scene. Dock changes in one frame share one deferred refresh,
## and a refit syncs the graph once, after its camera.
##
##     godot --headless --path . --script tests/graph_refresh_sync_smoke.gd
##
## Exit 0 pass, 1 fail. The full app path is tests/godot/test_graph_dock_slide_sync.py.
const View := preload("res://scenes/WorkspaceView.gd")

class World extends Node:
	var tab_fx_t := -1.0
	var navigation_camera = null
	var view: Control
	func _fit_uv_basis() -> void: pass
	## Like the real worlds: applying the camera reports a projection change.
	func _apply_camera_fx() -> void:
		view.scene += 100
		view._projection_changed()

class Host extends Node:
	var presentation_active := true
	var world := World.new()

## WorkspaceView's presentation flush and refresh tail, without its UI.
class CountingView extends View:
	## [scene, process frame] read by each graph sync, in order.
	var syncs: Array = []
	## Stands in for the pane positions and camera a sync reads.
	var scene := 0
	## Refreshes past the guards, and a guard to hold them.
	var refreshes := 0
	var blocked := false
	func _ready() -> void: pass
	func _enter_tree() -> void: pass
	func _exit_tree() -> void: pass
	func _process(_dt: float) -> void: pass
	func _physics_process(_dt: float) -> void: pass
	func _input(_event: InputEvent) -> void: pass
	func _unhandled_key_input(_event: InputEvent) -> void: pass
	func _notification_body(_what: int) -> void: pass
	## _agent_status_changed()'s graph notice, without its status strips.
	func _agent_status_changed_for_test() -> void:
		_dirty_links(&"agents")
		_invalidate_headers()
	func _update_compact_headers(_for_transition := false) -> void: pass
	func update_raster_region() -> void:
		# Like the real one: the canvas mapping moved, so the links must follow.
		_dirty_links(&"raster")
		_invalidate_headers()
	## Flush syncs that changed nothing, skipped.
	var skipped := 0
	## WorkspaceView's sync bookkeeping around a recorded sync; `scene` stands
	## in for _sync_key().
	func _sync_chromium_links() -> void:
		var source := _sync_source
		_sync_source = &""
		var key := [scene]
		var unchanged := _flush_sync_unchanged(source, key)
		_links_dirty_reasons.clear()
		if unchanged:
			skipped += 1
			return
		_synced_key = key
		graph_syncs += 1
		syncs.append([scene, Engine.get_process_frames()])
	## refresh()'s tail: the raster mapping, then the graph.
	func refresh_tail() -> void:
		update_raster_region()
		_sync_links_after_refresh()
	## refresh() with its guards, pass bookkeeping and tail.
	func refresh() -> void:
		if blocked: return
		_note_refresh_pass()
		refreshes += 1
		refresh_tail()

var failures := 0

func _initialize() -> void: run.call_deferred()

func check(ok: bool, label: String) -> void:
	print("PASS " if ok else "FAIL ", label)
	if not ok: failures += 1

func frames(count := 2) -> void:
	for i in count: await process_frame

## The stubbed _ready never parents WorkspaceView's member nodes (canvas,
## overlays, timers), so freeing the view would leak them. Free those, and
## theirs, first.
func free_orphan_members(object: Object, seen := {}) -> void:
	if seen.has(object.get_instance_id()): return
	seen[object.get_instance_id()] = true
	for property in object.get_property_list():
		if not property.usage & PROPERTY_USAGE_SCRIPT_VARIABLE: continue
		var value: Variant = object.get(property.name)
		if value is Node and is_instance_valid(value) and value != object and value.get_parent() == null and not value.is_inside_tree():
			free_orphan_members(value, seen)
			if is_instance_valid(value): value.free()

func scenes(view: CountingView) -> Array:
	return view.syncs.map(func(sync): return sync[0])

func run() -> void:
	var host := Host.new()
	root.add_child(host)
	host.add_child(host.world)
	var view := CountingView.new()
	view.host = host
	host.world.view = view
	root.add_child(view)
	await frames()

	# One refresh: synced at once; its queued flush adds nothing.
	view.syncs.clear()
	view.scene = 1
	view.refresh_tail()
	check(scenes(view) == [1], "A refresh syncs the graph at once %s" % [view.syncs])
	await frames()
	check(scenes(view) == [1], "The flush its canvas mapping queued does not sync again %s" % [view.syncs])

	# A camera move after the refresh, in the same frame: one more sync, before
	# the frame ends, reading the moved scene.
	await process_frame
	view.syncs.clear()
	var frame := Engine.get_process_frames()
	view.refresh_tail()
	view.scene = 2
	view._projection_changed()
	await frames()
	check(scenes(view) == [1, 2] and view.syncs[1][1] == frame, "A later camera move syncs again in its frame %s (frame %d)" % [view.syncs, frame])

	# After this frame's flush already ran, a camera move still syncs this frame.
	await process_frame
	view.syncs.clear()
	frame = Engine.get_process_frames()
	view._flush_presentation_updates()
	view.scene = 3
	view._projection_changed()
	await frames()
	check(scenes(view) == [3] and view.syncs[0][1] == frame, "A camera move after this frame's flush syncs in the same frame %s (frame %d)" % [view.syncs, frame])

	# A refresh after this frame's flush syncs at once; the next frame adds nothing.
	await process_frame
	view.syncs.clear()
	view._flush_presentation_updates()
	view.scene = 4
	view.refresh_tail()
	check(scenes(view) == [4], "A refresh after this frame's flush syncs at once %s" % [view.syncs])
	await frames()
	check(scenes(view) == [4], "The next frame's flush does not sync again %s" % [view.syncs])

	# A slide frame's dock changes share one deferred refresh.
	await process_frame
	view.syncs.clear()
	view.refreshes = 0
	for i in 3: view._queue_dock_refresh(false)
	check(view.refreshes == 0, "Dock refreshes wait for the deferred call")
	await frames()
	check(view.refreshes == 1 and view.syncs.size() == 1, "Three dock changes run one refresh and one sync (%d, %s)" % [view.refreshes, view.syncs])

	# A dock refit and a slide frame: one refit, one sync after its camera.
	await process_frame
	view.syncs.clear()
	view.refreshes = 0
	view.scene = 5
	view._queue_dock_refresh(true)
	view._queue_dock_refresh(false)
	await frames()
	check(view.refreshes == 1 and scenes(view) == [105], "A refit and a slide frame run one refresh and sync once after the camera (%d, %s)" % [view.refreshes, view.syncs])

	# An immediate refresh after a dock change leaves the deferred one nothing.
	await process_frame
	view.syncs.clear()
	view.refreshes = 0
	view._queue_dock_refresh(false)
	view.refresh()
	await frames()
	check(view.refreshes == 1 and view.syncs.size() == 1, "An immediate refresh consumes the queued dock refresh (%d, %s)" % [view.refreshes, view.syncs])

	# A refresh its guards held back does not consume it.
	await process_frame
	view.refreshes = 0
	view._queue_dock_refresh(false)
	view.blocked = true
	view.refresh()
	view.blocked = false
	await frames()
	check(view.refreshes == 1, "A guarded refresh leaves the dock refresh queued (%d)" % view.refreshes)

	# A plain refresh does not stand in for a queued refit.
	await process_frame
	view.syncs.clear()
	view.refreshes = 0
	view.scene = 6
	view._queue_dock_refresh(true)
	view.refresh()
	await frames()
	check(view.refreshes == 2 and scenes(view) == [6, 106], "A queued refit still runs after a plain refresh (%d, %s)" % [view.refreshes, view.syncs])

	# A camera notice that moved nothing: the flush skips the sync.
	await process_frame
	view.syncs.clear()
	view.skipped = 0
	view._projection_changed()
	await frames()
	check(view.syncs.is_empty() and view.skipped == 1, "A camera notice that moved nothing skips the sync (%s, %d skipped)" % [view.syncs, view.skipped])

	# Any other reason syncs even when the camera stayed.
	view.syncs.clear()
	view._projection_changed()
	view._agent_status_changed_for_test()
	await frames()
	check(view.syncs.size() == 1, "A graph change with the camera notice still syncs %s" % [view.syncs])

	# An unexplained dirty flag syncs.
	view.syncs.clear()
	view._links_dirty = true
	view._invalidate_headers()
	await frames()
	check(view.syncs.size() == 1, "Links dirtied without a reason still sync %s" % [view.syncs])

	free_orphan_members(view)
	view.free()
	host.free()
	print("GRAPH_REFRESH_SYNC_PASS" if failures == 0 else "GRAPH_REFRESH_SYNC_FAIL")
	quit(1 if failures else 0)
