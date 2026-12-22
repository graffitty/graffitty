extends "res://tests/unit/test_case.gd"
## Cmd+B while zoomed out leaves the 3D page and lens where they were.
##
## The shared layout keeps the pre-toggle docks' area until Main View
## (CameraDockHold.layout_insets). The page the sheet measures against
## (sheet_page_region) and the Main View frame its lens fits to
## (world_main_frame) used the live docks instead: the sheet window resized
## ([0,0,1,1] -> [-.085,0,1.058,1.058]) and the typing camera's lens moved
## about 70 px on the first frame. Both now follow the layout's area: the
## same after a new key, the docks' area once Main View is back.
const View := preload("res://scenes/WorkspaceView.gd")
const VIEWPORT := Vector2(450, 662)
const CHROME := 42.0
const SHOWN := Vector4(48, 0, 0, 36) # left, right, top, bottom


static func _docks_region(docks: Vector4) -> RefCounted:
	var region := preload("res://scenes/WorkspaceRegion.gd").new()
	region.configure(VIEWPORT, Vector4(docks.x, CHROME + docks.z, docks.y, docks.w))
	return region


## A view whose layout area is the one the server applied (`area`).
class PageView extends View:
	var area := Rect2()
	func workspace_region() -> RefCounted:
		var region := preload("res://scenes/WorkspaceRegion.gd").new()
		region.configure(size, Vector4(dock_insets.x, 42 + dock_insets.z, dock_insets.y, dock_insets.w))
		return region
	func content_rect() -> Rect2: return area
	func begin_navigation_render() -> void: pass
	func _apply_navigation() -> void: pass


class Drag extends RefCounted:
	var drag := {}


class ActiveTab extends RefCounted:
	var active := 0
	func tab(_id: int) -> Dictionary: return {}


class Backend extends RefCounted:
	pass


class Host extends Node:
	var world: Node
	var workspace_layout := ActiveTab.new()
	var application := Drag.new()
	var session_backend := Backend.new()


class SheetWorld extends Node:
	var fly_dur := 0.0
	var tab_fx_t := -1.0
	func slides_sheet_content() -> bool: return true
	func _apply_camera_fx() -> void: pass


## Zoomed out with the docks shown, then Cmd+B hides them.
func _toggled() -> PageView:
	var view := PageView.new()
	view.size = VIEWPORT
	view.dock_insets = SHOWN
	var host := Host.new()
	host.world = SheetWorld.new()
	view.host = host
	view.area = _docks_region(SHOWN).layout_rect()
	view.overview = true
	view.navigation_zoom = 0.6
	view.navigation_center = Vector2(300, 400)
	view.hold_camera_docks()
	view.set_dock_insets(Vector4.ZERO)
	view.set_slide_insets(null)
	return view


func _free(view: PageView) -> void:
	var host: Node = view.host
	view.host = null
	host.world.free()
	host.free()
	view.free()


func _frame(frame: Dictionary) -> Vector3:
	return Vector3(frame.center.x, frame.center.y, frame.zoom)


func test_a_zoomed_out_toggle_keeps_the_page_and_lens() -> void:
	var page: Rect2 = _docks_region(SHOWN).rect()
	var lens: Dictionary = _docks_region(SHOWN).fit(_docks_region(SHOWN).layout_rect())
	var view := _toggled()
	expect(view.viewport_content_rect() != page, "The docks' live area changed")
	expect(view.sheet_page_region() == page, "The page keeps the pre-toggle area (%s, was %s)" % [view.sheet_page_region(), page])
	expect(_frame(view.world_main_frame()).is_equal_approx(_frame(lens)), "The lens keeps the pre-toggle Main View frame")
	# A new key releases the typing camera's docks, not the layout's.
	view.camera_region(true)
	expect(view.sheet_page_region() == page, "After a new key the page stays")
	expect(_frame(view.world_main_frame()).is_equal_approx(_frame(lens)), "After a new key the lens stays")
	_free(view)


func test_main_view_takes_the_docks_area_for_page_and_lens() -> void:
	var view := _toggled()
	view._camera_docks.release_layout()
	view.overview = false
	var live: RefCounted = _docks_region(Vector4.ZERO)
	expect(view.sheet_page_region() == live.rect(), "Main View measures the page against the docks' area")
	expect(_frame(view.world_main_frame()).is_equal_approx(_frame(view.main_frame())), "Main View fits the lens to its own frame")
	_free(view)


func test_without_a_toggle_the_page_is_the_live_area() -> void:
	var view := PageView.new()
	view.size = VIEWPORT
	view.dock_insets = SHOWN
	var host := Host.new()
	host.world = SheetWorld.new()
	view.host = host
	view.area = _docks_region(SHOWN).layout_rect()
	view.overview = true
	expect(view.sheet_page_region() == view.viewport_content_rect(), "Zoomed out without a toggle the page is the live area")
	expect(_frame(view.world_main_frame()).is_equal_approx(_frame(view.main_frame())), "and the lens is Main View's frame")
	_free(view)
