extends "res://tests/unit/test_case.gd"
## Cmd+B slides the side panels while the workspace takes its new reservation.
## ListDockSpace changes the docks (and a local layout) first, then the slide
## starts at the old edges. Main View must start at the frame on screen, end
## at the new rest frame, and change scale at most once, monotonically:
## - a locally owned workspace reflows at once and keeps its resting camera:
##   its tiles show mapped into the docks' moving area (tile_slide), so their
##   outer edges ride the docks' edges at scale 1 (it jumped 308 px on the
##   first frame, then left an empty strip as wide at the far side);
## - a fixed area another window owns scales smoothly between its two fits.
## The math is motion::dock_slide_framing and tile_slide in workspace-core.
## What is drawn is measured: Main View's area as shown (_shown_area), as
## WorkspaceView.refresh() maps it after each change.
const View := preload("res://scenes/WorkspaceView.gd")
const VIEWPORT := Vector2(1280, 790)
const CHROME := 42.0
const DOCKS := Vector4(308, 48, 0, 36) # left, right, top, bottom
const GAP := 8.0


class SlidingView extends View:
	## Empty: the area this window lays out, at the docks' region.
	var fixed_area := Rect2()
	## An area Main View lays out on landing, pending while navigated
	## (_landing_content_rect); empty: none.
	var landing_area := Rect2()
	func workspace_region() -> RefCounted:
		var region := preload("res://scenes/WorkspaceRegion.gd").new()
		region.configure(size, Vector4(dock_insets.x, 42 + dock_insets.z, dock_insets.y, dock_insets.w))
		return region
	func content_rect() -> Rect2:
		if _reading_landing and landing_area.has_area(): return landing_area
		return fixed_area if fixed_area.has_area() else workspace_region().layout_rect()


func _view(docks: Vector4, fixed := Rect2(), viewport := VIEWPORT) -> SlidingView:
	var view := SlidingView.new()
	view.size = viewport
	view.fixed_area = fixed
	view.dock_insets = docks
	_refresh(view)
	return view


## What WorkspaceView.refresh() does in Main View after each change: the
## camera, the layout (two tiles once _main_tiles names them), then the tiles
## as shown.
func _refresh(view: SlidingView) -> Dictionary:
	var frame := view.main_frame()
	view._show_main_frame(frame)
	if not view._main_tiles.is_empty(): _lay_out(view)
	view._update_tile_slide(frame.get("tile_slide", false))
	return frame


## Layout.arrange for two tiles side by side, GAP apart, over content_rect().
func _lay_out(view: SlidingView) -> void:
	var area := view.content_rect()
	var half := floorf((area.size.x - GAP) * .5)
	view.pane_rects.clear()
	view.pane_rects["t1"] = Rect2(area.position, Vector2(half, area.size.y))
	view.pane_rects["t2"] = Rect2(area.position + Vector2(half + GAP, 0), Vector2(area.size.x - half - GAP, area.size.y))


## The docks' inner top-left corner on screen.
func _dock_corner(docks: Vector4) -> Vector2:
	return Vector2(docks.x, CHROME + docks.z)


## The docks' inner bottom-right corner on screen.
func _dock_far(docks: Vector4, viewport := VIEWPORT) -> Vector2:
	return viewport - Vector2(docks.y, docks.w)


## Main View's area as shown, through the camera of `frame`.
func _projected(view: SlidingView, frame: Dictionary, point: Vector2) -> Vector2:
	return (point - Vector2(frame.center)) * float(frame.zoom) + view.size * .5


## The content's top-left corner on screen, as drawn.
func _corner(view: SlidingView, frame: Dictionary) -> Vector2:
	return _projected(view, frame, view._shown_area().position)


## The content's bottom-right corner on screen, as drawn.
func _far(view: SlidingView, frame: Dictionary) -> Vector2:
	return _projected(view, frame, view._shown_area().end)


## Plays a Cmd+B as ListDockSpace and DockVisibilityTransition do. Returns
## [frame, content corner, dock corner] on every frame, resting ones included.
## [frame, content corner, dock corner, content far corner, dock far corner].
func _toggle(view: SlidingView, to: Vector4, steps := 10) -> Array:
	var from := view.dock_insets
	var start := view.main_frame()
	var frames := [[start, _corner(view, start), _dock_corner(from), _far(view, start), _dock_far(from, view.size)]]
	# The reservation changes first; its refresh is deferred past the slide's
	# first frame.
	view.set_dock_insets(to)
	for step in steps + 1:
		var edges := from.lerp(to, step / float(steps))
		view.set_slide_insets(edges)
		var frame := _refresh(view)
		frames.append([frame, _corner(view, frame), _dock_corner(edges), _far(view, frame), _dock_far(edges, view.size)])
	view.set_slide_insets(null)
	var rest := _refresh(view)
	frames.append([rest, _corner(view, rest), _dock_corner(to), _far(view, rest), _dock_far(to, view.size)])
	return frames


func _same(a: Dictionary, b: Dictionary) -> bool:
	return is_equal_approx(float(a.zoom), float(b.zoom)) and Vector2(a.center).is_equal_approx(b.center)


func test_local_panes_ride_the_docks_edge_at_scale_1() -> void:
	for docks in [[DOCKS, Vector4.ZERO], [Vector4.ZERO, DOCKS]]:
		var view := _view(docks[0])
		for sample in _toggle(view, docks[1]):
			expect(is_equal_approx(float(sample[0].zoom), 1.0), "%s to %s: scale stays 1 (%s)" % [docks[0], docks[1], sample[0].zoom])
			expect(Vector2(sample[0].center).is_equal_approx(VIEWPORT * .5),
					"%s to %s: the camera stays at rest (%s)" % [docks[0], docks[1], sample[0].center])
			expect(sample[1].distance_to(sample[2]) < .01,
					"%s to %s: panes at %s ride the dock edge at %s" % [docks[0], docks[1], sample[1], sample[2]])
			expect(sample[3].distance_to(sample[4]) < .01,
					"%s to %s: panes end at %s with the docks' far edges at %s (no empty strip)" % [docks[0], docks[1], sample[3], sample[4]])
		view.free()


func test_a_fixed_area_scales_once_and_monotonically_both_ways() -> void:
	# A 1600×600 area another window owns, in 1000 px with a 240 px left dock.
	var area := Rect2(0, 0, 1600, 600)
	var dock := Vector4(240, 0, 0, 0)
	for docks in [[dock, Vector4.ZERO], [Vector4.ZERO, dock]]:
		var view := _view(docks[0], area, Vector2(1000, 742))
		var frames := _toggle(view, docks[1])
		var before: Dictionary = frames[0][0]
		var after: Dictionary = frames[-1][0]
		expect(absf(float(before.zoom) - float(after.zoom)) > .1, "The fixed area changes scale (%s to %s)" % [before.zoom, after.zoom])
		expect(_same(frames[1][0], before), "The slide starts at the frame on screen: %s vs %s" % [frames[1][0], before])
		expect(_same(frames[-2][0], after), "The slide lands on the resting frame: %s vs %s" % [frames[-2][0], after])
		var rising := float(after.zoom) > float(before.zoom)
		for i in range(1, frames.size()):
			var step := float(frames[i][0].zoom) - float(frames[i - 1][0].zoom)
			expect(absf(step) <= 1e-6 or (step > 0.0) == rising, "Scale moves one way at frame %d (%s)" % [i, step])
		view.free()


func test_a_reversed_toggle_continues_from_the_frame_on_screen() -> void:
	var dock := Vector4(240, 0, 0, 0)
	var mid := Vector4(120, 0, 0, 0)
	for fixed in [Rect2(), Rect2(0, 0, 1600, 600)]:
		var view := _view(dock, fixed, Vector2(1000, 742))
		var rest := view.main_frame()
		view.set_dock_insets(Vector4.ZERO)
		view.set_slide_insets(dock)
		_refresh(view)
		view.set_slide_insets(mid)
		var shown := _refresh(view)
		var corner := _corner(view, shown)
		# Cmd+B again: the reservation (and a local layout) returns; the docks
		# reverse from here.
		view.set_dock_insets(dock)
		var reversed := _refresh(view)
		expect(_corner(view, reversed).distance_to(corner) < .01 and is_equal_approx(float(reversed.zoom), float(shown.zoom)),
				"%s: reversing keeps the content where it is on screen" % fixed)
		if not fixed.has_area():
			expect(corner.distance_to(_dock_corner(mid)) < .01, "Local panes stay on the dock edge")
		view.set_slide_insets(dock)
		expect(_same(_refresh(view), rest), "%s: the reversed slide lands at rest" % fixed)
		view.set_slide_insets(null)
		expect(_same(_refresh(view), rest), "%s: nothing moves when the slide ends" % fixed)
		view.free()


## A local slide keeps Main View's resting camera (Flat 2D's typing framing,
## containment and easing included) and maps the tiles into the docks' moving
## area: they fill it edge to edge, keep their gap, and their terminals keep
## their grids at 1x until the slide lands. The whole layout used to shift
## with the docks, leaving an empty strip at the far side (or cutting tiles
## off there); easing a moving camera made panes lag and overshoot 28 px.
func test_a_local_slide_keeps_the_camera_and_fills_the_docks_area() -> void:
	for docks in [[DOCKS, Vector4.ZERO], [Vector4.ZERO, DOCKS]]:
		var from: Vector4 = docks[0]
		var to: Vector4 = docks[1]
		var view := _view(from)
		view._main_tiles.assign(["t1", "t2"])
		_refresh(view)
		expect(view.tile_slide == null, "%s: at rest nothing maps" % from)
		view.set_dock_insets(to)
		for step in 11:
			var edges := from.lerp(to, step / 10.0)
			view.set_slide_insets(edges)
			var frame := _refresh(view)
			var label := "%s to %s at %s" % [from, to, edges]
			expect(Vector2(frame.center).is_equal_approx(VIEWPORT * .5) and is_equal_approx(float(frame.zoom), 1.0),
					"%s: the camera stays at rest (%s)" % [label, frame])
			var left := view.shown_rect("t1")
			var right := view.shown_rect("t2")
			expect(left.position.distance_to(_dock_corner(edges)) < .01, "%s: the first tile starts at the docks' edge (%s)" % [label, left])
			expect(right.end.distance_to(_dock_far(edges)) < .01, "%s: the last tile ends at the docks' far edges (%s)" % [label, right])
			expect(absf(right.position.x - left.end.x - GAP) < .01, "%s: the tiles keep their gap (%s, %s)" % [label, left, right])
			var mid_slide := step < 10
			expect(view.sliding_tile("t1") == mid_slide and view.sliding_tile("t2") == mid_slide,
					"%s: terminals keep their grids exactly while the tiles slide" % label)
		view.set_slide_insets(null)
		_refresh(view)
		expect(view.tile_slide == null and view.shown_rect("t1") == view.pane_rects["t1"] and view.shown_rect("t2") == view.pane_rects["t2"],
				"%s to %s: the slide ends with the tiles as laid out" % [from, to])
		view.free()
	var fixed := _view(Vector4(240, 0, 0, 0), Rect2(0, 0, 1600, 600), Vector2(1000, 742))
	fixed._main_tiles.assign(["t1", "t2"])
	fixed.set_dock_insets(Vector4.ZERO)
	fixed.set_slide_insets(Vector4(240, 0, 0, 0))
	_refresh(fixed)
	fixed.set_slide_insets(Vector4(120, 0, 0, 0))
	_refresh(fixed)
	expect(fixed.tile_slide == null and not fixed.sliding_tile("t1"), "A fitted fixed area keeps the navigation camera; its tiles show as laid out")
	fixed.free()



## A 3D world at rest: the sheet fills the window one to one.
class RestingWorld extends Node:
	var extent := VIEWPORT
	func slides_sheet_content() -> bool: return true
	func sheet_point_at(fraction: Vector2) -> Vector2: return fraction * extent
	func sheet_window_fraction(point: Vector2) -> Vector2: return point / extent


class WorldHost extends Node:
	var world: Node


## 3D worlds keep the camera (scenery, glass, typing framing) and the sheet
## at rest; only the tiles follow the docks (tile_slide). The scenery used to
## jump by the dock width.
func test_a_3d_world_keeps_camera_and_sheet_and_slides_the_tiles() -> void:
	for docks in [[DOCKS, Vector4.ZERO], [Vector4.ZERO, DOCKS]]:
		var view := _view(docks[0])
		var host := WorldHost.new()
		host.world = RestingWorld.new()
		view.host = host
		var rest := _refresh(view)
		var from: Vector4 = docks[0]
		var to: Vector4 = docks[1]
		view.set_dock_insets(to)
		for step in 11:
			var edges := from.lerp(to, step / 10.0)
			view.set_slide_insets(edges)
			var frame := _refresh(view)
			var label := "%s to %s at %s" % [from, to, edges]
			expect(Vector2(frame.center).is_equal_approx(VIEWPORT * .5) and is_equal_approx(float(frame.zoom), 1.0),
					"%s: the camera stays at rest (%s)" % [label, frame])
			expect(not view.uses_navigation_camera(), "%s: the typing camera keeps control" % label)
			expect(view.sheet_offset == Vector2.ZERO, "%s: the sheet stays at rest (%s)" % [label, view.sheet_offset])
			var corner := view.view_point(view._shown_area().position)
			expect(corner.distance_to(_dock_corner(edges)) < .01, "%s: panes at %s ride the dock edge" % [label, corner])
			var far := view.view_point(view._shown_area().end)
			expect(far.distance_to(_dock_far(edges)) < .01, "%s: panes end at %s with the docks' far edges" % [label, far])
			var probe := Vector2(400, 300)
			expect(view.canvas_point_at(view.view_point(probe)).distance_to(probe) < .01, "%s: hit-testing finds the drawn point" % label)
			# The canvas texture (the whole sheet, one texel per pixel here)
			# draws the layout point hit-testing finds at the same place.
			var mapping := View.canvas_mapping(Rect2(Vector2.ZERO, VIEWPORT), VIEWPORT, view.sheet_offset)
			expect((mapping * view.canvas_point_at(probe)).is_equal_approx(probe), "%s: the canvas draws what hit-testing finds" % label)
		view.set_slide_insets(null)
		expect(_same(_refresh(view), rest) and view.sheet_offset == Vector2.ZERO, "%s to %s: the sheet rests again" % [from, to])
		view.host = null
		host.world.free()
		host.free()
		view.free()


## Another owner's fixed area, as RemoteSessionBackend.size_owner reports it.
class FixedOwnerBackend extends RefCounted:
	var owner := "other"
	func size_owner(_tab: int) -> String: return owner


class FixedOwnerTab extends RefCounted:
	var active := 1


class FixedOwnerHost extends WorldHost:
	var session_backend := FixedOwnerBackend.new()
	var workspace_layout := FixedOwnerTab.new()


## Another owner's fixed area in a 3D world: Cmd+B holds the camera (scenery,
## glass, lens) where Main View had it, both ways. The sheet's content takes
## Main View's fit to the docks' area instead (motion::held_camera_content):
## through the held camera every point of the area shows where Main View's
## own framing would show it, mid-slide and at rest. The camera used to zoom
## and pan with the docks, moving the whole 3D render (cam930: 6 px off the
## sheet, 11 px at its corners).
func test_a_3d_world_holds_its_camera_over_another_owners_fixed_area() -> void:
	var area := Rect2(0, 0, 1600, 600)
	var dock := Vector4(240, 0, 0, 0)
	for docks in [[dock, Vector4.ZERO], [Vector4.ZERO, dock]]:
		var view := _view(docks[0], area, Vector2(1000, 742))
		var host := FixedOwnerHost.new()
		host.world = RestingWorld.new()
		view.host = host
		var rest := _refresh(view)
		expect(not rest.has("sheet_scale") and view.uses_navigation_camera(), "%s: at rest the camera fits the area" % docks[0])
		var frames := _toggle(view, docks[1])
		for i in range(1, frames.size()):
			var frame: Dictionary = frames[i][0]
			var label := "%s to %s, frame %d" % [docks[0], docks[1], i]
			expect(_same(frame, rest), "%s: the camera holds (%s, was %s)" % [label, frame, rest])
			var slid: Dictionary = frame.get("slid", frame)
			for point in [area.position, area.end, area.get_center()]:
				var held: Vector2 = _projected(view, rest, _on_held_sheet(frame, point))
				expect(held.distance_to(_projected(view, slid, point)) < .01,
						"%s: %s shows where Main View frames it (%s vs %s)" % [label, point, held, _projected(view, slid, point)])
		var landed: Dictionary = frames[-1][0]
		expect(absf(float(landed.get("sheet_scale", 1.0)) - 1.0) > .1, "%s to %s: the content, not the camera, takes the new fit (%s)" % [
				docks[0], docks[1], landed.get("sheet_scale", 1.0)])
		# A hit test finds the content where it is drawn.
		var probe := Vector2(400, 300)
		expect(view.sheet_from_layout(probe).is_equal_approx(_on_held_sheet(landed, probe)), "The sheet draws the landed frame's content transform")
		# Status strips, headers and graph ports map layout to screen through
		# the held camera and the content: where Main View's own fit puts it.
		var fit: Dictionary = landed.get("slid", landed)
		for point in [area.position, area.end]:
			var status: Vector2 = view._status_navigation_transform() * point
			var framed: Vector2 = view._status_transform(fit.center, float(fit.zoom)) * point
			expect(status.distance_to(framed) < .01, "%s to %s: status and graph overlays map %s to %s, not %s" % [
					docks[0], docks[1], point, framed, status])
		expect(view.layout_from_sheet(view.sheet_from_layout(probe)).distance_to(probe) < .001, "Layout and sheet points round-trip")
		var mapping := View.canvas_mapping(Rect2(Vector2.ZERO, view.size), view.size, view.drawn_sheet_offset(), view.drawn_sheet_scale())
		expect((mapping * probe).is_equal_approx(view.sheet_from_layout(probe)), "The canvas draws the layout where the sheet shows it")
		# Cmd+B again keeps the same camera: repeated toggles never move it.
		var again := _toggle(view, docks[0])
		expect(_same(again[-1][0], rest), "%s: toggling back keeps the camera" % docks[0])
		view.host = null
		host.world.free()
		host.free()
		view.free()


## Another owner's fixed area the size of this window (a remote owner of the
## same size) rests unscaled without the docks. Cmd+B holds that camera at
## rest, both ways: it used to fit the area to the docks when they showed,
## and to snap to rest as they hid.
func test_a_3d_world_holds_its_resting_camera_over_another_owners_fixed_area() -> void:
	var view := _view(Vector4.ZERO)
	view.fixed_area = view.content_rect()
	var host := FixedOwnerHost.new()
	host.world = RestingWorld.new()
	view.host = host
	var rest := _refresh(view)
	expect(_same(rest, {"center": VIEWPORT * .5, "zoom": 1.0}), "The area rests unscaled at the window centre (%s)" % rest)
	for docks in [DOCKS, Vector4.ZERO]:
		var frames := _toggle(view, docks)
		expect(not view._camera_hold.is_empty(), "To %s: the camera holds" % docks)
		for i in range(1, frames.size()):
			var frame: Dictionary = frames[i][0]
			var label := "To %s, frame %d" % [docks, i]
			expect(_same(frame, rest) and not view.uses_navigation_camera(), "%s: the camera stays at rest (%s)" % [label, frame])
			var slid: Dictionary = frame.get("slid", frame)
			for point in [view.fixed_area.position, view.fixed_area.end]:
				var held: Vector2 = _projected(view, rest, _on_held_sheet(frame, point))
				expect(held.distance_to(_projected(view, slid, point)) < .01,
						"%s: %s shows where Main View frames it (%s vs %s)" % [label, point, held, _projected(view, slid, point)])
	expect(is_equal_approx(view.drawn_sheet_scale(), 1.0) and view.drawn_sheet_offset().is_zero_approx(), "Back without the docks, the sheet rests")
	view.host = null
	host.world.free()
	host.free()
	view.free()


## Where the view draws layout point `point` on screen now: the 3D world's
## camera and the sheet's content transform as drawn.
func _on_screen(view: SlidingView, point: Vector2) -> Vector2:
	return _projected(view, _world_camera(view), view.sheet_from_layout(point))


## The 3D world's camera (WorkspaceView.world_camera_center/zoom).
func _world_camera(view: SlidingView) -> Dictionary:
	return {"center": view.world_camera_center(), "zoom": view.world_camera_zoom()}


## Records the world camera and where the area's corners and centre show.
func _shown(view: SlidingView, area: Rect2) -> Array:
	return [_world_camera(view), [area.position, area.end, area.get_center()].map(func(p): return _on_screen(view, p))]


## `after` shows the world and the area where `before` did.
func _expect_same_view(before: Array, after: Array, label: String) -> void:
	expect(_same(before[0], after[0]), "%s: the world camera stays (%s, was %s)" % [label, after[0], before[0]])
	for i in before[1].size():
		expect(Vector2(after[1][i]).distance_to(before[1][i]) < .01, "%s: point %d stays at %s, not %s" % [label, i, before[1][i], after[1][i]])


## A held camera hands over without a step: the 3D world and the content stay
## together. Navigation (wheel, pinch, pan, reveal) and Overview carry the
## content transform; returning to Main View lands where Main View holds. An
## ownership change at rest keeps the hold while the area stays. Each used to
## move the world camera once by the held fit (cam971: 13.7 % zoom, ~100 px
## at the window's edge), or the content by 67 px.
func test_a_held_camera_hands_over_without_a_jump() -> void:
	var area := Rect2(0, 0, 1600, 600)
	var dock := Vector4(240, 0, 0, 0)
	for handoff in ["overview", "navigation", "owner"]:
		var view := _view(dock, area, Vector2(1000, 742))
		var host := FixedOwnerHost.new()
		host.world = RestingWorld.new()
		view.host = host
		_refresh(view)
		_toggle(view, Vector4.ZERO)
		expect(absf(view.drawn_sheet_scale() - 1.0) > .1, "%s: the content took the fit (%s)" % [handoff, view.drawn_sheet_scale()])
		var before := _shown(view, area)
		match handoff:
			"overview":
				view.enter_overview()
			"navigation":
				# _begin_navigation: the layout point at the camera's centre, at
				# the world's zoom in layout pixels.
				view.navigation_center = view.layout_from_sheet(view.navigation_center)
				view.navigation_zoom *= view.drawn_sheet_scale()
				view._leave_main(view.navigation_zoom)
			"owner":
				host.session_backend.owner = "self"
				_refresh(view)
		_expect_same_view(before, _shown(view, area), handoff)
		# The world fits its lens to the held camera, as in Main View.
		expect(_same(view.world_main_frame(), before[0]), "%s: the lens stays on the held camera (%s)" % [handoff, view.world_main_frame()])
		if handoff != "owner":
			# A Zoom To Main lands on Main View as navigation frames it.
			var main := view.main_frame()
			view.navigation_center = main.center
			view.navigation_zoom = main.zoom
			var landing := _shown(view, area)
			expect(_same(landing[0], before[0]), "%s: Zoom To Main lands on the held camera (%s, held %s)" % [handoff, landing[0], before[0]])
			view.overview = false
			_refresh(view)
			_expect_same_view(landing, _shown(view, area), "%s, back in Main View" % handoff)
		view.host = null
		host.world.free()
		host.free()
		view.free()


## A held camera carried into navigation: Main View held after a fixed-owner
## Cmd+B, then a gesture leaves it (_begin_navigation). Returns [view, host].
func _carried_view(area: Rect2, dock: Vector4) -> Array:
	var view := _view(dock, area, Vector2(1000, 742))
	var host := FixedOwnerHost.new()
	host.world = RestingWorld.new()
	view.host = host
	_refresh(view)
	_toggle(view, Vector4.ZERO)
	view.navigation_center = view.layout_from_sheet(view.navigation_center)
	view.navigation_zoom *= view.drawn_sheet_scale()
	view._leave_main(view.navigation_zoom)
	return [view, host]


## Runs a Zoom To Main from where navigation is to Main View's frame, as
## _animate_inspection samples it. Returns _shown() per sample.
func _zoom_to_main(view: SlidingView, area: Rect2) -> Array:
	var target := view.main_frame()
	view._begin_main_zoom(view.navigation_center, view.navigation_zoom, target.center, target.zoom)
	expect(view._main_zoom.has("carried"), "The zoom carries the content transform")
	var shown := []
	for step in 11:
		var progress := step / 10.0
		var camera: Vector3 = view._carried_zoom_sample(progress, view._inspection.weight(progress))
		view.navigation_center = Vector2(camera.x, camera.y)
		view.navigation_zoom = camera.z
		shown.append(_shown(view, area))
	return shown


## Cmd+B while zoomed out moves nothing; Zoom To Main then lands on the held
## camera without a step. The carried transform used to land on the docks'
## old fit and step to the held camera in Main View.
func test_docks_toggled_in_overview_return_to_the_held_camera() -> void:
	var area := Rect2(0, 0, 1600, 600)
	var dock := Vector4(240, 0, 0, 0)
	var made := _carried_view(area, dock)
	var view: SlidingView = made[0]
	var host: FixedOwnerHost = made[1]
	var held := {"center": view._camera_hold.center, "zoom": view._camera_hold.zoom}
	var before := _shown(view, area)
	view.set_dock_insets(dock)
	_expect_same_view(before, _shown(view, area), "Cmd+B while zoomed out")
	expect(_same(view.world_main_frame(), held), "Cmd+B while zoomed out keeps the lens on the held camera (%s)" % view.world_main_frame())
	var samples := _zoom_to_main(view, area)
	_expect_same_view(before, samples[0], "The zoom's first frame")
	expect(_same(samples[-1][0], held), "The zoom lands on the held camera (%s, held %s)" % [samples[-1][0], held])
	expect(_same(view.world_main_frame(), held), "The lens stays on the held camera through the zoom (%s)" % view.world_main_frame())
	view._main_zoom = {}
	view.overview = false
	_refresh(view)
	_expect_same_view(samples[-1], _shown(view, area), "Back in Main View")
	expect(_same(view.world_main_frame(), held), "Main View fits the lens to the held camera (%s)" % view.world_main_frame())
	view.host = null
	host.world.free()
	host.free()
	view.free()


## A Zoom To Main that follows a pending area keeps carrying: it starts
## without a step and lands as an uncarried follow does (the goal's camera,
## its sheet offset, the sheet's own scale). Switching to the follow's sheet
## offset used to drop the carried scale at the first frame.
func test_a_zoom_following_a_pending_area_from_carried_navigation() -> void:
	var area := Rect2(0, 0, 1600, 600)
	var made := _carried_view(area, Vector4(240, 0, 0, 0))
	var view: SlidingView = made[0]
	var host: FixedOwnerHost = made[1]
	host.session_backend.owner = "self"
	view.landing_area = Rect2(area.position + Vector2(40, 30), area.size)
	var before := _shown(view, area)
	var samples := _zoom_to_main(view, area)
	expect(view._main_zoom.get("follows", false), "The zoom follows the pending area")
	_expect_same_view(before, samples[0], "The zoom's first frame")
	var goal := view._main_zoom_goal()
	expect(_same(samples[-1][0], goal), "The zoom lands on the follow's camera (%s, goal %s)" % [samples[-1][0], goal])
	expect(_same(view.world_main_frame(), goal), "The lens lands on the follow's camera (%s, goal %s)" % [view.world_main_frame(), goal])
	expect(is_equal_approx(view.drawn_sheet_scale(), 1.0) and view.drawn_sheet_offset().is_equal_approx(goal.get("sheet_offset", Vector2.ZERO)),
			"The content lands at the follow's sheet transform (%s, %s)" % [view.drawn_sheet_offset(), view.drawn_sheet_scale()])
	view.host = null
	host.world.free()
	host.free()
	view.free()


## An area this window lays out after an ownership change ends the hold:
## Main View frames it afresh.
func test_a_new_area_after_an_ownership_change_ends_the_hold() -> void:
	var area := Rect2(0, 0, 1600, 600)
	var view := _view(Vector4(240, 0, 0, 0), area, Vector2(1000, 742))
	var host := FixedOwnerHost.new()
	host.world = RestingWorld.new()
	view.host = host
	_refresh(view)
	_toggle(view, Vector4.ZERO)
	expect(view._camera_held(), "The camera holds")
	host.session_backend.owner = "self"
	view.fixed_area = Rect2()
	var frame := _refresh(view)
	expect(not view._camera_held() and not frame.has("sheet_scale"), "A new area frames afresh (%s)" % frame)
	view.host = null
	host.world.free()
	host.free()
	view.free()


## Where `frame` (a main_frame()) has the sheet draw layout point `point`:
## its own sheet offset and scale, as _show_main_frame applies them.
func _on_held_sheet(frame: Dictionary, point: Vector2) -> Vector2:
	return point * float(frame.get("sheet_scale", 1.0)) + Vector2(frame.get("sheet_offset", Vector2.ZERO))


## A local layout in a 3D world never holds the camera: it rests unscaled
## and its tiles slide (tile_slide), with the sheet's own scale.
func test_a_local_layout_in_a_3d_world_takes_no_camera_hold() -> void:
	var view := _view(DOCKS)
	var host := FixedOwnerHost.new()
	host.world = RestingWorld.new()
	view.host = host
	view.set_dock_insets(Vector4.ZERO)
	expect(view._camera_hold.is_empty(), "Resting locally, there is nothing to hold")
	view.set_slide_insets(DOCKS.lerp(Vector4.ZERO, .5))
	var frame := _refresh(view)
	expect(frame.get("tile_slide", false) and is_equal_approx(view.drawn_sheet_scale(), 1.0), "The tiles slide at the sheet's scale")
	view.host = null
	host.world.free()
	host.free()
	view.free()


## A world whose camera shows navigation_center at navigation_zoom, as the
## navigation camera and Main View's resting camera both do.
class CameraWorld extends Node:
	var view: Control
	var extent := VIEWPORT
	var fx_cam_zoom := 1.0
	var gesture_zoom := 1.0
	func slides_sheet_content() -> bool: return true
	func sheet_point_at(fraction: Vector2) -> Vector2:
		return view.navigation_center + (fraction * extent - extent * .5) / view.navigation_zoom
	func sheet_window_fraction(point: Vector2) -> Vector2:
		return ((point - view.navigation_center) * view.navigation_zoom + extent * .5) / extent


## The camera moves as soon as navigation applies it; the stub records that.
class NavigatingView extends SlidingView:
	var applied := 0
	func _apply_navigation() -> void: applied += 1


func _navigating_view(docks: Vector4) -> NavigatingView:
	var view := NavigatingView.new()
	view.size = VIEWPORT
	view.dock_insets = docks
	var host := WorldHost.new()
	var world := CameraWorld.new()
	world.view = view
	host.world = world
	view.host = host
	_refresh(view)
	return view


func _free_navigating(view: NavigatingView) -> void:
	var host: Node = view.host
	view.host = null
	if host.world != null: host.world.free()
	host.free()
	view.free()


## A pan or pinch that starts halfway through Cmd+B in a 3D world: the camera
## stays where it rests and the panes stay where they show. Navigated, Main
## View stops following the docks and the next refresh shows the tiles as
## laid out; that must not move them. (The sheet offset this replaced used
## to move the panes until a later refresh, and a pinch anchored on the
## shifted point.)
func test_navigation_from_a_3d_slide_keeps_the_panes_in_place() -> void:
	for docks in [[DOCKS, Vector4.ZERO], [Vector4.ZERO, DOCKS]]:
		var view := _navigating_view(docks[0])
		var from: Vector4 = docks[0]
		var to: Vector4 = docks[1]
		view.set_dock_insets(to)
		view.set_slide_insets(from)
		_refresh(view)
		var half := from.lerp(to, .5)
		view.set_slide_insets(half)
		_refresh(view)
		var label := "%s to %s" % [from, to]
		expect(view.tile_slide != null and view.sheet_offset == Vector2.ZERO,
				"%s: halfway, the tiles carry the slide and the sheet rests (%s)" % [label, view.sheet_offset])
		var shown := view._shown_area()
		var corner := view.view_point(shown.position)
		var far := view.view_point(shown.end)
		var probe := Vector2(400, 300)
		var under := view.canvas_point_at(probe)
		view._begin_navigation()
		expect(view.overview and view.applied == 1, "%s: navigation starts" % label)
		expect(view.drawn_sheet_offset() == Vector2.ZERO, "%s: no sheet offset is left" % label)
		expect(view.canvas_point_at(probe).distance_to(under) < .01, "%s: the point under a finger stays the same" % label)
		# The navigated refresh (WorkspaceView.refresh(), overview branch).
		view.set_slide_insets(half)
		view._update_tile_slide(false)
		var now := view._shown_area()
		expect(view.view_point(now.position).distance_to(corner) < .01 and view.view_point(now.end).distance_to(far) < .01,
				"%s: the panes stay at %s to %s, not %s to %s" % [label, corner, far, view.view_point(now.position), view.view_point(now.end)])
		var mapping := View.canvas_mapping(Rect2(Vector2.ZERO, VIEWPORT), VIEWPORT, view.drawn_sheet_offset())
		var sheet := mapping * view.canvas_point_at(probe)
		expect((view.host.world.sheet_window_fraction(sheet) * VIEWPORT).distance_to(probe) < .01,
				"%s: the canvas draws what hit-testing finds" % label)
		# The transition keeps sliding the panels over the navigated view.
		view.set_slide_insets(null)
		view._update_tile_slide(false)
		expect(view.view_point(view._shown_area().position).distance_to(corner) < .01, "%s: the slide's end leaves navigation alone" % label)
		_free_navigating(view)


## Returning to Main View while the panels still slide: the next slide frame
## starts from the frame shown on return. It used to put the panes at the
## moving dock edge, a jump of the docks' remaining travel.
func test_returning_to_main_mid_slide_continues_from_the_frame_on_screen() -> void:
	for world in [false, true]:
		for docks in [[DOCKS, Vector4.ZERO], [Vector4.ZERO, DOCKS]]:
			var view: SlidingView = _navigating_view(docks[0]) if world else _view(docks[0])
			var from: Vector4 = docks[0]
			var to: Vector4 = docks[1]
			view.set_dock_insets(to)
			view.set_slide_insets(from)
			_refresh(view)
			view.set_slide_insets(from.lerp(to, .3))
			_refresh(view)
			# A gesture leaves Main View; DockVisibilityTransition stops
			# framing it while navigated.
			view._leave_main(1.0)
			view.set_slide_insets(null)
			# A magnet or typing returns to Main View (show_main) before the
			# panels arrive.
			view.overview = false
			var shown := _refresh(view)
			var label := "%s %s to %s" % ["3D" if world else "Flat", from, to]
			var on_screen := view.view_point(view._shown_area().position) if world else _corner(view, shown)
			expect(on_screen.distance_to(_dock_corner(to)) < .01, "%s: Main View returns at rest" % label)
			for step in range(5, 11):
				view.set_slide_insets(from.lerp(to, step / 10.0))
				var frame := _refresh(view)
				var corner := view.view_point(view._shown_area().position) if world else _corner(view, frame)
				expect(corner.distance_to(on_screen) < .01, "%s at %d/10: panes stay at %s, not %s" % [label, step, on_screen, corner])
				expect(is_equal_approx(float(frame.zoom), 1.0), "%s at %d/10: scale stays 1" % [label, step])
			view.set_slide_insets(null)
			var rest := _refresh(view)
			expect(_same(rest, shown) and view.sheet_offset == Vector2.ZERO, "%s: the slide ends at rest" % label)
			if world: _free_navigating(view)
			else: view.free()


## Main View's 3D camera (typing framing, tilt) that navigation matches only at
## the view's centre: here it is 3% wider across.
class StretchedWorld extends CameraWorld:
	const STRETCH := Vector2(1.03, 1.0)
	func _apply_camera_fx() -> void: pass
	func _scale() -> Vector2: return Vector2.ONE * view.navigation_zoom * (Vector2.ONE if view.overview else STRETCH)
	func sheet_point_at(fraction: Vector2) -> Vector2:
		return view.navigation_center + (fraction * extent - extent * .5) / _scale()
	func sheet_window_fraction(point: Vector2) -> Vector2:
		return ((point - view.navigation_center) * _scale() + extent * .5) / extent


## Only the anchor math: the detent and render-target hold have their own tests.
class GestureView extends NavigatingView:
	func begin_navigation_render() -> void: pass
	func _magnetize_navigation() -> void: pass
	func _apply_navigation() -> void: applied += 1


func _gesture_view() -> GestureView:
	var view := GestureView.new()
	view.size = VIEWPORT
	view.dock_insets = DOCKS
	var host := WorldHost.new()
	var world := StretchedWorld.new()
	world.view = view
	host.world = world
	view.host = host
	_refresh(view)
	return view


## The first zoom, pinch or pan step leaves Main View: its camera hands over to
## navigation, which matches it only at the view's centre. The point under
## off-centre fingers drifted by that difference (2.15 px after a 30 Hz Cmd+B).
func test_a_gesture_leaving_main_keeps_the_point_under_the_fingers() -> void:
	var finger := Vector2(1000, 300)
	for kind in ["zoom", "pinch", "pan"]:
		var view := _gesture_view()
		var grabbed := view.canvas_point_at(finger)
		var lands := finger
		match kind:
			"zoom": view.zoom_workspace(0.887, finger)
			"pinch": view.pinch_workspace(finger, finger, 0.887)
			"pan":
				view.pan_workspace(Vector2(-40, 12), finger)
				lands = finger - Vector2(-40, 12)
		expect(view.overview and view.applied > 0, "%s: navigation takes over" % kind)
		expect(view.view_point(grabbed).distance_to(lands) < .01,
				"%s: the grabbed point is at %s, not %s" % [kind, lands, view.view_point(grabbed)])
		# Navigated, nothing hands over: the next step is the ordinary one.
		var center := view.navigation_center
		var zoom := view.navigation_zoom
		var again := view.canvas_point_at(finger)
		view.zoom_workspace(0.9, finger)
		expect(view.view_point(again).distance_to(finger) < .01 and is_equal_approx(view.navigation_zoom, zoom * .9),
				"%s: a navigated zoom keeps its anchor and ratio" % kind)
		var expected_shift := (finger - VIEWPORT * .5) / zoom - (finger - VIEWPORT * .5) / view.navigation_zoom
		expect((view.navigation_center - center).distance_to(expected_shift) < .01, "%s: a navigated zoom moves the camera as before" % kind)
		_free_navigating(view)


class ActiveTab extends RefCounted:
	var active := 0


class HeldHost extends WorldHost:
	var workspace_layout := ActiveTab.new()


## A window that owns its tab's area (RemoteSessionBackend.content_rect).
## Navigated, it cannot fit: Main View's area stays the one the server last
## applied, and the panes stay laid out there. Main View fits the docks'
## region at once. Another owner's area (`owns_area` false) stays in Main View too.
class OwnerView extends NavigatingView:
	var server_area := Rect2()
	var zooming := false
	var owns_area := true
	func content_rect() -> Rect2:
		return server_area if overview or not owns_area else workspace_region().layout_rect()
	func _zooming_to_main() -> bool: return zooming


const ZOOM_FRAMES := 18 # A Zoom To Main's 300 ms at 60 Hz.
const SLIDE_FRAMES := 12 # The docks' slide, at most 200 ms (motion::DockSlide).


## Where the content's top-left is drawn, and its scale: through the world
## (with the sheet offset) when there is one, else through the camera.
func _drawn(view: OwnerView) -> Array:
	var corner := view._shown_area().position
	if view.host.world != null:
		var at := view.view_point(corner)
		return [at, (view.view_point(corner + Vector2(100, 0)) - at).x / 100.0]
	return [(corner - view.navigation_center) * view.navigation_zoom + view.size * .5, view.navigation_zoom]


## Cmd+B while a Zoom To Main runs, pressed early (the slide ends before the
## zoom lands) and late (it ends after), zooming in or out. The zoom must land
## on Main View as the panels leave it, and nothing may move once both have
## stopped. It used to land on the area held while navigated and reflow there
## (308 px), then on a Main View framing that area (75 px step, the scale
## shrinking 1.2 px per 100 at landing).
func test_cmd_b_during_a_zoom_to_main_lands_without_a_jump() -> void:
	for world in [false, true]:
		for docks in [[DOCKS, Vector4.ZERO], [Vector4.ZERO, DOCKS]]:
			for press in [4, 14]:
				for start_zoom in [.85, 1.3]:
					_zoom_to_main_with_a_toggle(world, docks[0], docks[1], press, start_zoom, true)


## Cmd+B while Zoom To Main holds the frame for this window's claim, after the
## claim went out with the old docks (FitReflowTransition): the zoom used to
## land on that area and jump to the docks' new one. Early (the panels still
## slide when the zoom starts) and late (they have stopped).
func test_cmd_b_while_a_fit_holds_its_reflow_lands_on_main_view() -> void:
	for world in [false, true]:
		for docks in [[DOCKS, Vector4.ZERO], [Vector4.ZERO, DOCKS]]:
			for held in [4, 16]:
				_zoom_to_main_with_a_toggle(world, docks[0], docks[1], 0, .85, true, held)


## Another client sized the area: the zoom lands on it, fitted to the docks'
## new region, and never takes its size.
func test_cmd_b_during_a_zoom_to_main_keeps_another_owners_area() -> void:
	for world in [false, true]:
		for docks in [[DOCKS, Vector4.ZERO], [Vector4.ZERO, DOCKS]]:
			for press in [4, 14]:
				_zoom_to_main_with_a_toggle(world, docks[0], docks[1], press, .85, false)


## A pan, pinch or tab switch cancels a Zoom To Main that follows the docks:
## the camera takes over the 3D sheet offset, so nothing moves, and no offset
## is left for the next zoom. The panes used to jump by the offset (42 px and
## more) the moment the zoom stopped. Cancelling again changes nothing.
func test_cancelling_a_zoom_that_follows_the_docks_keeps_the_view() -> void:
	for world in [false, true]:
		for docks in [[DOCKS, Vector4.ZERO], [Vector4.ZERO, DOCKS]]:
			var from: Vector4 = docks[0]
			var to: Vector4 = docks[1]
			var label := "%s %s to %s" % ["3D" if world else "Flat", from, to]
			var view := OwnerView.new()
			view.size = VIEWPORT
			view.dock_insets = from
			var host := HeldHost.new()
			if world:
				host.world = CameraWorld.new()
				host.world.view = view
			view.host = host
			view.server_area = view.workspace_region().layout_rect()
			var main := _refresh(view)
			view.overview = true
			view.sheet_offset = Vector2.ZERO
			view._shown_main = {}
			view.navigation_center = Vector2(main.center) + Vector2(40, -25)
			view.navigation_zoom = float(main.zoom) * .85
			# Cmd+B while the fit held its reflow; the zoom starts after it.
			view.hold_camera_docks()
			view.set_dock_insets(to)
			view.set_slide_insets(null)
			var target := view.main_frame()
			view._begin_main_zoom(view.navigation_center, view.navigation_zoom, target.center, float(target.zoom))
			view.zooming = true
			for frame in range(1, 8):
				var goal := view._main_zoom_goal()
				var camera: Vector3 = view._inspection.sample(view._main_zoom.start_center, view._main_zoom.start_zoom,
						goal.center, goal.zoom, frame / float(ZOOM_FRAMES))
				view.navigation_center = Vector2(camera.x, camera.y)
				view.navigation_zoom = camera.z
				view.sheet_offset = goal.get("sheet_offset", Vector2.ZERO)
			expect(view._main_zoom.get("follows", false) and (view.drawn_sheet_offset() != Vector2.ZERO) == world,
					"%s: fixture: the zoom follows the docks, a 3D world with a sheet offset (%s)" % [label, view.drawn_sheet_offset()])
			var before := _drawn(view)
			var probe := view.content_rect().get_center()
			var probe_at := view.view_point(probe)
			view.zooming = false
			for cancel in 2:
				view._cancel_main_magnet()
				var after := _drawn(view)
				expect(Vector2(after[0]).distance_to(before[0]) < .01 and is_equal_approx(float(after[1]), float(before[1])),
						"%s: cancel %d keeps the panes where they were (%s to %s)" % [label, cancel + 1, before, after])
				expect(view.view_point(probe).distance_to(probe_at) < .01, "%s: cancel %d keeps the content under the pointer" % [label, cancel + 1])
				expect(view._main_zoom.is_empty() and view.sheet_offset == Vector2.ZERO, "%s: cancel %d leaves no sheet offset" % [label, cancel + 1])
			_free_navigating(view)


## `held` > 0: the fit first holds the frame that many frames while this
## window claims its area; Cmd+B comes after the claim, so the area applied
## keeps the old docks, and the zoom starts when the hold ends.
func _zoom_to_main_with_a_toggle(world: bool, from: Vector4, to: Vector4, press: int, start_zoom: float, owner: bool, held := 0) -> void:
	if held > 0: press = 0
	var label := "%s%s %s to %s, Cmd+B at frame %d, from zoom %.2f%s" % [
		"3D" if world else "Flat", "" if owner else " (other owner)", from, to, press, start_zoom,
		", %d frames into a fit's hold" % held if held > 0 else ""]
	var view := OwnerView.new()
	view.size = VIEWPORT
	view.dock_insets = from
	view.owns_area = owner
	var host := HeldHost.new()
	if world:
		host.world = CameraWorld.new()
		host.world.view = view
	view.host = host
	view.server_area = view.workspace_region().layout_rect()
	var main := _refresh(view)
	# Overview, zoomed out or in (refresh() there forgets Main View's frame);
	# Fit to Main View starts.
	view.overview = true
	view.sheet_offset = Vector2.ZERO
	view._shown_main = {}
	view.navigation_center = Vector2(main.center) + Vector2(40, -25)
	view.navigation_zoom = float(main.zoom) * start_zoom
	var landing_frame := held + ZOOM_FRAMES
	if held == 0:
		view._begin_main_zoom(view.navigation_center, view.navigation_zoom, main.center, main.zoom)
		view.zooming = true
	var drawn := [_drawn(view)]
	var slide_end := press + SLIDE_FRAMES
	var last := maxi(landing_frame, slide_end + 1)
	for frame in range(0 if held > 0 else 1, last + 4):
		if frame == held and held > 0:
			# The reflow is in (_animate_reflowed_fit): the zoom starts from the
			# camera on screen toward Main View of the area applied.
			var target := view.main_frame()
			view._begin_main_zoom(view.navigation_center, view.navigation_zoom, target.center, float(target.zoom))
			view.zooming = true
			expect(view._main_zoom.get("follows", false) == owner, "%s: the zoom follows Main View's landing area: %s" % [label, owner])
		if frame == press:
			# ListDockSpace: hold, reserve, then slide from the old edges.
			view.hold_camera_docks()
			view.set_dock_insets(to)
		if frame >= press and frame <= slide_end:
			var s := float(frame - press) / SLIDE_FRAMES
			view.set_slide_insets(from.lerp(to, s * s * (3.0 - 2.0 * s)))
		elif frame == slide_end + 1:
			view.set_slide_insets(null)
		if frame > held and frame <= landing_frame and view.overview:
			# The tween's step (_animate_inspection).
			var goal := view._main_zoom_goal()
			var camera: Vector3 = view._inspection.sample(view._main_zoom.start_center, view._main_zoom.start_zoom,
					goal.center, goal.zoom, (frame - held) / float(ZOOM_FRAMES))
			view.navigation_center = Vector2(camera.x, camera.y)
			view.navigation_zoom = camera.z
			view.sheet_offset = goal.get("sheet_offset", Vector2.ZERO)
		if view.overview and frame != landing_frame:
			# WorkspaceView.refresh() while navigated: a zoom that follows the
			# docks shows the sheet offset and the tiles as its goal does.
			var follows: Dictionary = view._main_zoom_goal() if view._main_zoom.get("follows", false) else {}
			view.sheet_offset = follows.get("sheet_offset", Vector2.ZERO)
			view._update_tile_slide(follows.get("tile_slide", false))
		if frame == landing_frame:
			# The tween finishes: _finish_inspection, then show_main.
			view.zooming = false
			view._main_zoom = {}
			view.overview = false
			_refresh(view)
		elif not view.overview:
			_refresh(view)
		if frame > 0: drawn.append(_drawn(view))
	var rest := _refresh(view)
	var final_zoom := float(drawn[-1][1])
	var growing := final_zoom > float(drawn[0][1])
	var steps := [0.0]
	for i in range(1, drawn.size()):
		steps.append(Vector2(drawn[i][0]).distance_to(drawn[i - 1][0]))
	# A jump as tests/sidebar_toggle_jump_smoke.gd counts it: a step much
	# larger than both neighbours.
	for i in range(1, drawn.size()):
		var around := maxf(steps[i - 1], steps[i + 1] if i + 1 < steps.size() else 0.0)
		expect(steps[i] <= maxf(24.0, around * 2.5), "%s: no jump at frame %d (%s to %s)" % [label, i, drawn[i - 1][0], drawn[i][0]])
		# A jump and its return in the next frame are neighbours: judge the pair.
		if i + 1 < drawn.size() and steps[i] > 24.0:
			var back := Vector2(drawn[i + 1][0]).distance_to(drawn[i - 1][0])
			expect(back >= steps[i] * .5, "%s: no one-frame excursion at frame %d (%s to %s to %s)" % [
				label, i, drawn[i - 1][0], drawn[i][0], drawn[i + 1][0]])
	if held > 0:
		# The zoom starts from the frame on screen; the camera moves after.
		expect(steps[held] < .05, "%s: nothing moves as the zoom starts (%.2f px at frame %d)" % [label, steps[held], held])
	# The scale moves toward where the zoom lands. Main View of an area this
	# window owns keeps its scale, so the zoom never turns. Another owner's
	# area may need a smaller fit than the zoom has reached: it turns once.
	var turns := 0
	var direction := 0
	for i in range(press + 1, drawn.size()):
		var scale: float = drawn[i][1]
		var previous: float = drawn[i - 1][1]
		if absf(scale - previous) >= .0001:
			var heading := 1 if scale > previous else -1
			if direction != 0 and heading != direction: turns += 1
			direction = heading
		if not owner: continue
		var toward := scale >= previous - .0001 and scale <= final_zoom + .0001 if growing \
				else scale <= previous + .0001 and scale >= final_zoom - .0001
		expect(toward, "%s: the scale only moves to Main View's at frame %d (%.4f to %.4f, lands at %.4f)" % [
			label, i, previous, scale, final_zoom])
	expect(turns <= (0 if owner else 1), "%s: the zoom turns %d times after Cmd+B" % [label, turns])
	var landing: float = steps[landing_frame]
	var around := maxf(steps[landing_frame - 1], steps[landing_frame + 1])
	expect(landing <= around * 1.5 + 1.0, "%s: the landing moves %.2f px, its neighbours %.2f" % [label, landing, around])
	for i in range(last, drawn.size()):
		expect(Vector2(drawn[i][0]).distance_to(drawn[-1][0]) < .01, "%s: nothing moves once both stop (frame %d)" % [label, i])
	if owner:
		expect(Vector2(drawn[-1][0]).distance_to(_dock_corner(to)) < .01 and is_equal_approx(final_zoom, 1.0),
				"%s: Main View rests at %s, scale 1 (%s, %.4f)" % [label, _dock_corner(to), drawn[-1][0], final_zoom])
	else:
		expect(view.content_rect() == view.server_area, "%s: the other owner's area stays" % label)
		expect(_same(rest, view.workspace_region().fit(view.server_area)), "%s: Main View fits it to the new region" % label)
	expect(view.sheet_offset == Vector2.ZERO, "%s: the sheet rests" % label)
	_free_navigating(view)
