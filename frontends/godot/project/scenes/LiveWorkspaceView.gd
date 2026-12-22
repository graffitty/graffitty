extends "res://scenes/RetainedViewport.gd"
## A live view of the workspace canvas for Push/Pull tab switches. It draws
## the canvas's own items (WorkspaceView.canvas.world_2d) over `area`
## (canvas pixels) every frame: terminals, pages, headers, status strips and
## the graph as they are. Nothing is copied, so focus, scroll and hit testing
## stay with the real widgets.
##
## `mask` picks a tab (WorkspaceView.ARRIVING_LAYER or DEPARTING_LAYER); items
## on layer 1 show in both. Main View's outline (MAIN_OUTLINE_LAYER) shows in
## neither. A departing view holds its
## tab's panes drawing (WorkspaceView.begin_live_switch) and their terminals
## rendering until freeze() or until it leaves the tree. freeze() keeps the
## last drawn frame: an interrupted switch's retiring layer, whose panes the
## next switch takes over.
const PaneAddress := preload("res://scenes/PaneAddress.gd")
const ViewportUpdates := preload("res://scenes/TerminalViewportUpdates.gd")
const Budget := preload("res://scenes/EffectCaptureBudget.gd")
## Canvas pixels drawn, and the panes in them.
var area := Rect2()
var keys: Array = []
var frozen := false
## Canvas pixels to this view's: `area`'s corner at the origin. A viewport
## draws a canvas only once in the tree (Viewport ENTER_TREE attaches it), so
## _enter_tree applies this; set earlier, the server has no canvas to move.
var canvas_offset := Transform2D.IDENTITY
var _view: WeakRef = null
var _held: Array[WeakRef] = []
## The workspace drawn, and whether this is the departing tab's view.
var _workspace: WeakRef = null
var departing := false


## A view of `view`'s canvas over `area_rect` at `density` texels per canvas
## pixel (within the shared capture budget), drawing `mask`'s tab.
static func create(view: Control, area_rect: Rect2, density: float, mask: int):
	var live = new()
	live.area = area_rect
	live.world_2d = view.canvas.world_2d
	live.transparent_bg = true
	live.use_hdr_2d = true
	live.disable_3d = true
	live.gui_disable_input = true
	live.size_2d_override = Vector2i(area_rect.size.ceil()).max(Vector2i.ONE)
	live.size_2d_override_stretch = true
	live.oversampling = true
	live.oversampling_override = view.canvas.get_oversampling()
	live.canvas_offset = Transform2D(0.0, -area_rect.position)
	live.canvas_cull_mask = 1 | mask
	live._workspace = weakref(view)
	live.departing = mask == view.DEPARTING_LAYER
	Budget.fit(live, Vector2i((area_rect.size * maxf(density, 0.25)).ceil()).max(Vector2i.ONE))
	live.render_target_update_mode = SubViewport.UPDATE_ALWAYS
	return live


## Holds `pane_keys`, the departing tab's panes on screen, drawing for this
## view, with their terminals rendering in full (not only the camera's crop).
func hold_departing(view: Control, pane_keys: Array) -> void:
	_view = weakref(view)
	view.begin_live_switch(pane_keys, self)
	for key in pane_keys:
		if not view.host.is_terminal_pane(key): continue
		var viewport: SubViewport = view.host.sessions.get(PaneAddress.id(key), {}).get("vp")
		if not is_instance_valid(viewport): continue
		ViewportUpdates.retain_live(viewport)
		_held.append(weakref(viewport))
		if view.panes.has(key): view.panes[key]._resize_terminal_preview()


## Draws `value` of this tab's graph from each output, with queue indicators
## only on that part (WorkspaceView.set_live_graph_connected). Callers pass
## the transition's shared graph timing; a frozen view draws nothing more.
func set_graph_connected(value: float) -> void:
	if frozen: return
	var view: Control = _workspace.get_ref() if _workspace != null else null
	if is_instance_valid(view): view.set_live_graph_connected(self, departing, value)


## Keeps the last drawn frame and lets the held panes go.
func freeze() -> void:
	if frozen: return
	frozen = true
	render_target_update_mode = SubViewport.UPDATE_DISABLED
	_release()


func _enter_tree() -> void:
	canvas_transform = canvas_offset


func _exit_tree() -> void:
	_release()


func _release() -> void:
	for reference in _held:
		var viewport: SubViewport = reference.get_ref()
		if is_instance_valid(viewport) and not viewport.is_queued_for_deletion(): ViewportUpdates.release_live(viewport)
	_held.clear()
	var workspace: Control = _workspace.get_ref() if _workspace != null else null
	if is_instance_valid(workspace): workspace.release_live_graph(self)
	var view: Control = _view.get_ref() if _view != null else null
	_view = null
	if is_instance_valid(view): view.end_live_switch(self)


## Live every frame at any raster size; frozen, never drawn again.
func _raster_changed() -> void:
	render_target_update_mode = SubViewport.UPDATE_DISABLED if frozen else SubViewport.UPDATE_ALWAYS


## A frozen frame keeps its raster: resizing would clear it.
func request_extent(extent: Vector2) -> void:
	if frozen: return
	super(extent)
