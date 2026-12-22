extends "res://tests/unit/test_case.gd"
## A flush may skip a graph sync only when the world vouches for its whole
## projection. Only the scripts whose sheet_window_fraction() a
## projection_key() describes return one; a subclass that projects
## differently, or a world without the method, never lets a sync be skipped.
const View := preload("res://scenes/WorkspaceView.gd")
const Flat2D := preload("res://scenes/Flat2DWorld.gd")
const FlatSpace := preload("res://scenes/FlatTerminalSpaceWorld.gd")

class ReprojectingFlat2D extends Flat2D:
	func sheet_window_fraction(point: Vector2) -> Vector2: return point * 2.0

class ReprojectingSpace extends FlatSpace:
	func sheet_window_fraction(point: Vector2) -> Vector2: return point * 2.0

## What WorkspaceView.is_overview() and _sync_key() read from a world.
class PlainWorld extends Node:
	var tab_fx_t := -1.0
	var fx_cam_zoom := 1.0
	var gesture_zoom := 1.0

class KeyWorld extends PlainWorld:
	var key: Variant = null
	func projection_key() -> Variant: return key

class Host extends Node:
	var world: Node


func test_subclasses_do_not_inherit_a_projection_key() -> void:
	for world in [ReprojectingFlat2D.new(), ReprojectingSpace.new()]:
		expect(world.projection_key() == null, "%s cannot vouch for an inherited projection" % world.get_script())
		world.free()


func test_only_a_vouched_projection_makes_a_sync_key() -> void:
	var view := View.new()
	var host := Host.new()
	view.host = host
	var key := func(world: Node) -> Array:
		host.world = world
		return view._sync_key(Rect2(0, 0, 800, 600), 1, Transform2D(), 1.0)
	var plain := PlainWorld.new()
	var keyed := KeyWorld.new()
	expect(key.call(plain).is_empty(), "A world without projection_key() never skips")
	expect(key.call(keyed).is_empty(), "A world that returns null never skips")
	keyed.key = [Vector2(1, 2)]
	var first: Array = key.call(keyed)
	expect(not first.is_empty() and first == key.call(keyed), "A vouched projection gives a stable key")
	keyed.key = [Vector2(1, 3)]
	expect(key.call(keyed) != first, "A changed projection changes the key")
	keyed.key = [Vector2(1, 2)]
	view.pane_rects = {"t1": Rect2(0, 0, 100, 100)}
	expect(key.call(keyed) != first, "A changed layout changes the key")
	plain.free()
	keyed.free()
	host.free()
	view.free()


func test_flushes_skip_only_for_unchanged_camera_notices() -> void:
	var view := View.new()
	view._synced_key = [1]
	view._links_dirty_reasons = {&"camera": true, &"raster": true}
	expect(view._flush_sync_unchanged(&"flush", [1]), "A camera notice that changed nothing skips")
	expect(not view._flush_sync_unchanged(&"refresh", [1]), "Only the flush skips")
	expect(not view._flush_sync_unchanged(&"flush", [2]), "A changed key syncs")
	expect(not view._flush_sync_unchanged(&"flush", []), "An unvouched projection syncs")
	view._links_dirty_reasons[&"agents"] = true
	expect(not view._flush_sync_unchanged(&"flush", [1]), "Any other reason syncs")
	view._links_dirty_reasons.clear()
	expect(not view._flush_sync_unchanged(&"flush", [1]), "An unexplained dirty flag syncs")
	view.free()

