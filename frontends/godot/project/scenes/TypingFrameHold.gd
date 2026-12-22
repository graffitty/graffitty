extends RefCounted
## Showing or hiding side panels while typing leaves the typing camera alone.
##
## The toggle changes the visible area at once, then slides the focused pane
## and, on landing, reflows its grid. Each moves the cursor and the content
## the typing camera frames, so it re-aimed its lean mid-ease (about 6 px).
## The camera instead keeps the inputs of the last typing frame before the
## toggle: cursor, pane bounds, visible area, content and fit. Zoomed out,
## the navigation camera keeps its own the same way (one hold per camera);
## the page and lens follow the shared layout's held area there
## (WorkspaceView.sheet_page_region, world_main_frame).
##
## The hold ends at the next key or IME edit, the end of typing, another pane,
## navigation or a resized sheet. It also ends once the landed cursor cell
## leaves the visible area, so output never leaves the cursor behind a dock.
## The camera then frames the live layout, as after any other change. Only the
## camera's inputs are held: the cursor, IME and hit testing stay live.

## Inputs of the last typing frame no dock change touched, with its context.
var _last := {}
## The inputs the camera uses while held; empty when it follows the live ones.
var _held := {}


func held() -> bool:
	return not _held.is_empty()


## The camera stopped framing typing: no later frame may resume from these.
func reset() -> void:
	_last = {}
	_held = {}


## The typing camera's inputs this frame. `live`: what the layout gives now,
## with its `cursor` and `visible_rect`. `docks`: the dock insets. `sliding`:
## a dock slide is moving panes. `typing`: the typing camera frames this
## pulse. `key`: when the last key arrived. `owner`: the followed pane.
## `sheet`: the sheet size. `cell`: the cursor cell size, in the camera's
## pixels. `navigation`: the user's navigation (centre, zoom), or null.
func inputs(live: Dictionary, docks: Variant, sliding: bool, typing: bool, key: float, owner: String, sheet: Vector2, cell := Vector2.ZERO, navigation: Variant = null) -> Dictionary:
	# The decision is typing_camera::hold_typing_frame's; this keeps the frames.
	var context := {"key": key, "owner": owner, "sheet": sheet, "navigation": navigation}
	var was := held()
	var source: Dictionary = _held if was else _last
	var same: bool = not source.is_empty() and source.context == context
	var docks_changed: bool = not _last.is_empty() and docks != _last.docks
	if preload("res://scenes/CameraMotion.gd")._core().hold_typing_frame(typing, same, was, sliding, docks_changed, _hidden(live, cell)):
		if not was: _held = _last
		_last = {}
		return _held.inputs
	_held = {}
	_last = {"inputs": live.duplicate(), "docks": docks, "context": context} if typing and not sliding else {}
	return live


## The live cursor cell lies outside the live visible area.
static func _hidden(live: Dictionary, cell: Vector2) -> bool:
	var visible: Rect2 = live.get("visible_rect", Rect2())
	if not visible.has_area(): return false
	var cursor: Vector2 = live.get("cursor", visible.get_center())
	return not visible.grow(0.5).encloses(Rect2(cursor - cell * 0.5, cell))
