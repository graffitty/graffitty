extends "res://tests/unit/test_case.gd"
## Side panels shown or hidden while zoomed out or off centre leave the camera,
## and so every canvas pixel and the background, where they were. The shared
## layout keeps its area too, until Main View or another tab.
const Hold := preload("res://scenes/CameraDockHold.gd")
const Region := preload("res://scenes/WorkspaceRegion.gd")
const Controller := preload("res://scenes/TerminalCameraController.gd")
const View := preload("res://scenes/WorkspaceView.gd")
const DT := 1.0 / 60.0
const VIEWPORT := Vector2(1280, 800)
const CHROME := 40.0
const SHOWN := Vector4(300, 0, 0, 0) # a left sidebar: left, right, top, bottom
const CENTER := Vector2(900, 120) # off centre
const ZOOM := 0.4 # zoomed out


static func _region(docks: Vector4) -> Region:
	var region := Region.new()
	region.configure(VIEWPORT, Vector4(docks.x, CHROME + docks.z, docks.y, docks.w))
	return region


## The navigation camera's visible rect for these dock insets, as
## WorkspaceView.camera_region builds it.
func _visible(docks: Vector4) -> Rect2:
	return _region(docks).in_projection(VIEWPORT)


func test_navigated_toggle_keeps_the_camera_area_until_input() -> void:
	for start in [SHOWN, Vector4.ZERO]:
		var other: Vector4 = Vector4.ZERO if start == SHOWN else SHOWN
		var hold := Hold.new()
		hold.hold(true, start, CENTER, ZOOM, 1)
		expect(hold.insets(other, false, true, CENTER, ZOOM, 1) == start, "The camera keeps its area after the toggle (%s)" % start)
		# Toggling back keeps the original hold, so a round trip never moves.
		hold.hold(true, other, CENTER, ZOOM, 1)
		expect(hold.insets(start, false, true, CENTER, ZOOM, 1) == start, "A second toggle keeps the first area")
		expect(hold.insets(other, false, true, CENTER, ZOOM, 1) == start, "Idle frames keep holding")
		expect(hold.insets(other, true, true, CENTER, ZOOM, 1) == other and not hold.held(), "Typing frames the docks' area again")


func test_navigation_tab_change_or_main_view_end_the_hold() -> void:
	var ends := {
		"pan": [CENTER + Vector2(5, 0), ZOOM, 1, true],
		"pinch": [CENTER, ZOOM * 1.1, 1, true],
		"tab": [CENTER, ZOOM, 2, true],
		"main": [CENTER, ZOOM, 1, false],
	}
	for label in ends:
		var hold := Hold.new()
		hold.hold(true, SHOWN, CENTER, ZOOM, 1)
		var e: Array = ends[label]
		expect(hold.insets(Vector4.ZERO, false, e[3], e[0], e[1], e[2]) == Vector4.ZERO and not hold.held(), "%s ends the hold" % label)
	var main := Hold.new()
	main.hold(false, SHOWN, CENTER, ZOOM, 1)
	expect(not main.held() and main.insets(Vector4.ZERO, false, false, CENTER, ZOOM, 1) == Vector4.ZERO, "Main View refits to the new area")


func test_layout_area_waits_for_main_view() -> void:
	var hold := Hold.new()
	hold.hold(true, SHOWN, CENTER, ZOOM, 1)
	# Typing and panning release the camera, not the shared layout's area.
	hold.insets(Vector4.ZERO, true, true, CENTER, ZOOM, 1)
	expect(hold.layout_insets(Vector4.ZERO, true, 1) == SHOWN, "Typing while zoomed out keeps the offered area")
	expect(hold.layout_insets(Vector4.ZERO, true, 1) == SHOWN, "Panning keeps the offered area")
	hold.hold(true, Vector4.ZERO, CENTER, ZOOM, 1)
	expect(hold.layout_insets(SHOWN, true, 1) == SHOWN, "Toggling back keeps the first area")
	hold.release_layout()
	expect(hold.layout_insets(Vector4.ZERO, true, 1) == Vector4.ZERO, "A fit to Main View takes the docks' area")
	for ends in [[false, 1], [true, 2]]:
		var other := Hold.new()
		other.hold(true, SHOWN, CENTER, ZOOM, 1)
		expect(other.layout_insets(Vector4.ZERO, ends[0], ends[1]) == Vector4.ZERO, "Main View or another tab ends the area hold %s" % [ends])


## The reclaim: the shared follow policy claims a resized fit area, and the
## server reflows the tab, moving panes under a zoomed-out view. The held
## area is the one already claimed, so nothing is sent.
func test_zoomed_out_toggle_does_not_reclaim_the_shared_layout() -> void:
	var follow: RefCounted = ClassDB.instantiate("SceneMainFollow")
	var claimed: Rect2 = _region(SHOWN).layout_rect()
	expect(follow.observe(1, "none", claimed, claimed, true, false), "The first fit area is claimed")
	follow.claimed()
	expect(not follow.observe(1, "self", claimed, claimed, true, false), "An unchanged area sends nothing")
	var hold := Hold.new()
	hold.hold(true, SHOWN, CENTER, ZOOM, 1)
	var offered: Rect2 = _region(hold.layout_insets(Vector4.ZERO, true, 1)).layout_rect()
	expect(offered == claimed, "Hiding the sidebar while zoomed out offers the claimed area")
	expect(not follow.observe(1, "self", offered, claimed, true, false), "So the shared layout is not reclaimed")
	var unheld: RefCounted = ClassDB.instantiate("SceneMainFollow")
	unheld.observe(1, "none", claimed, claimed, true, false)
	unheld.claimed()
	unheld.observe(1, "self", claimed, claimed, true, false)
	expect(unheld.observe(1, "self", _region(Vector4.ZERO).layout_rect(), claimed, true, false), "Without the hold the toggle reclaims the tab")


## A window whose region is the docks' region below fixed chrome, showing
## the area the server applied (`area`).
class HeldView extends View:
	var area := Rect2()
	func workspace_region() -> RefCounted:
		var region := preload("res://scenes/WorkspaceRegion.gd").new()
		region.configure(size, Vector4(dock_insets.x, 40 + dock_insets.z, dock_insets.y, dock_insets.w))
		return region
	func content_rect() -> Rect2: return area


class ActiveTab extends RefCounted:
	var active := 1
	func tab(_id: int) -> Dictionary: return {}


class Host extends Node:
	var workspace_layout := ActiveTab.new()


## Zoomed out with the sidebar shown, then Cmd+B hides it.
func _toggled() -> HeldView:
	var view := HeldView.new()
	view.size = VIEWPORT
	view.dock_insets = SHOWN
	view.host = Host.new()
	view.area = _region(SHOWN).layout_rect()
	view.overview = true
	view.navigation_zoom = ZOOM
	view.navigation_center = CENTER
	view.hold_camera_docks()
	view.set_dock_insets(Vector4.ZERO)
	return view


func _free(view: HeldView) -> void:
	var host: Node = view.host
	view.host = null
	host.free()
	view.free()


## The reclaim: RemoteSessionBackend.sync_window_area claims the tab again
## when window_fit_rect() changes, and the server reflows it under a
## zoomed-out view. The held view offers the area it already claimed.
func test_zoomed_out_toggle_offers_the_claimed_area_page_and_lens() -> void:
	var held := _region(SHOWN)
	var view := _toggled()
	expect(view.viewport_content_rect() != held.rect(), "The docks' live area changed")
	expect(view.window_fit_rect() == held.layout_rect(), "The offered Main area stays the claimed one (%s)" % view.window_fit_rect())
	expect(view.camera_region(false).rect() == held.rect(), "The navigation camera keeps its visible area")
	expect(view.sheet_page_region() == held.rect(), "A 3D world keeps its page")
	var lens: Dictionary = held.fit(view.area)
	var shown: Dictionary = view.world_main_frame()
	expect(Vector2(shown.center).is_equal_approx(lens.center) and is_equal_approx(shown.zoom, lens.zoom), "A 3D world keeps its lens")
	# A key releases the camera, not the shared layout's area.
	expect(view.camera_region(true).rect() == view.viewport_content_rect(), "Typing frames the docks' area")
	expect(view.window_fit_rect() == held.layout_rect(), "After a key the offered area stays")
	_free(view)


func test_main_view_or_another_tab_offers_the_docks_area() -> void:
	var live := _region(Vector4.ZERO)
	var main := _toggled()
	main.overview = false
	expect(main.window_fit_rect() == live.layout_rect(), "Main View offers the docks' new area")
	expect(main.sheet_page_region() == live.rect(), "Main View measures the page against the docks' area")
	_free(main)
	var tab := _toggled()
	tab.host.workspace_layout.active = 2
	expect(tab.window_fit_rect() == live.layout_rect(), "Another tab never inherits the held area")
	expect(tab.camera_region(false).rect() == live.rect(), "Another tab's camera frames the docks' area")
	_free(tab)
	# Without a toggle nothing is held: a resize still reaches the offered area.
	var resized := HeldView.new()
	resized.size = VIEWPORT
	resized.dock_insets = SHOWN
	resized.host = Host.new()
	resized.overview = true
	var before := resized.window_fit_rect()
	resized.size = VIEWPORT + Vector2(200, 0)
	expect(resized.window_fit_rect() != before, "A viewport resize still changes the offered area")
	_free(resized)


## The defect: the camera clamps its pan to the visible rect each frame, so a
## sidebar appearing over the cursor moved a navigated view. With the hold the
## camera sees the same rect and renders the same pan, frame for frame.
func test_held_camera_renders_the_same_pan_as_without_a_toggle() -> void:
	expect(_visible(SHOWN) != _visible(Vector4.ZERO), "A sidebar changes the camera's visible rect without the hold")
	var steady := Controller.new()
	var toggled := Controller.new()
	var hold := Hold.new()
	for camera in [steady, toggled]:
		camera.unbounded_pan = true
		camera.follow_rect = Rect2(Vector2.ZERO, VIEWPORT)
		camera.visible_rect = _visible(Vector4.ZERO)
		camera.reset(VIEWPORT)
	var cursor := Vector2(120, 400) # under the sidebar once it shows
	for frame in 240:
		if frame == 60: hold.hold(true, Vector4.ZERO, CENTER, ZOOM, 1)
		var docks: Vector4 = SHOWN if frame >= 60 else Vector4.ZERO
		toggled.visible_rect = _visible(hold.insets(docks, false, true, CENTER, ZOOM, 1))
		for camera in [steady, toggled]:
			camera.advance(DT, cursor, VIEWPORT, Vector2(10, 20), 1.0, 0.0, 0.0, 0.0, false, 0.8)
		expect(toggled.render_pan == steady.render_pan and toggled.zoom == steady.zoom and toggled.tilt == steady.tilt,
			"Frame %d: showing the sidebar leaves pan, zoom and tilt unchanged" % frame)
	steady.free()
	toggled.free()
