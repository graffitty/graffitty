extends RefCounted
## Showing or hiding side panels changes the docks, not the camera.
##
## While the view is navigated (zoomed out or off centre), the camera keeps
## the dock insets it had before the toggle, so the canvas and background stay
## where they are on screen. The hold ends at the next keystroke, navigation,
## tab change or return to Main View; the camera then frames the area the
## docks leave, as it does after any other dock change.
##
## The shared layout keeps the pre-toggle area longer: until the view returns
## to Main View. Offering the new area at once would make the server reflow
## the tab, moving panes under a zoomed-out view. Main View claims it instead,
## holding its frame until the reflow is in.

var _insets: Variant = null # left, right, top, bottom, as WorkspaceView.dock_insets
var _anchor := []
var _layout: Variant = null
var _layout_tab := -1


## Side panels are about to show or hide. Toggling back keeps the first hold.
func hold(navigated: bool, insets: Vector4, center: Vector2, zoom: float, tab: int) -> void:
	if not navigated: return
	if _layout == null:
		_layout = insets
		_layout_tab = tab
	if _insets != null: return
	_insets = insets
	_anchor = [center, zoom, tab]


## The dock insets the camera frames now.
func insets(current: Vector4, typing: bool, navigated: bool, center: Vector2, zoom: float, tab: int) -> Vector4:
	if _insets != null and (typing or not navigated or not _unchanged(center, zoom, tab)):
		_insets = null
	return current if _insets == null else _insets


func held() -> bool:
	return _insets != null


## The dock insets the shared layout's area uses now. Another tab never
## inherits the held area.
func layout_insets(current: Vector4, navigated: bool, tab: int) -> Vector4:
	if not navigated or tab != _layout_tab: _layout = null
	return current if _layout == null else _layout


## Returning to Main View takes the docks' area.
func release_layout() -> void:
	_layout = null


func _unchanged(center: Vector2, zoom: float, tab: int) -> bool:
	return center.is_equal_approx(_anchor[0]) and is_equal_approx(zoom, _anchor[1]) and tab == _anchor[2]
