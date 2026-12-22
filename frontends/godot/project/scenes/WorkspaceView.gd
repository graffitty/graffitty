extends Control

const PaneAddress := preload("res://scenes/PaneAddress.gd")
signal navigation_changed
const ViewportUpdates := preload("res://scenes/TerminalViewportUpdates.gd")
const RenderUpdates := preload("res://scenes/RenderUpdates.gd")
## Workspace chrome and windows. The tab bar lives in window space; dockable
## tools are owned separately by the application Window.
##
## Every pane lives in `canvas`, one flat image the world paints on its
## terminal sheet, so a single camera moves the world and all windows
## together: typing zoom, lean, depth of field, flights.
##
## Pointer input is un-projected through that camera into the canvas.
const ScreenSpace := preload("res://scenes/ScreenSpace.gd")
const Layout := preload('res://scenes/WorkspaceLayout.gd')
const Ports := preload("res://scenes/GraphPorts.gd")
const TypingPaneZoom := preload("res://scenes/TypingPaneZoom.gd")
const BAR_HEIGHT := 36.0
const HEADER_HEIGHT := 30.0
# Keep title-bar actions until roughly half size; show the pane strip sooner.
const COMPACT_HEADER_THRESHOLD := 15.0
const STATUS_STRIP_THRESHOLD := 24.0
const Mods := preload("res://scenes/mods/ModService.gd")
var host: Node
var tab_bar: Control
## Clip fixed workspace overlays below the tabs without changing their
## coordinates.
##
## The inner root cancels the clip's offset, so projection and drag math stay
## in full-window coordinates while both drawing and pointer picking respect
## the edge.
var foreground_clip := Control.new()
var foreground_root := Control.new()
## Windows, in sheet layout pixels. Its texture is the world sheet's texture.
var canvas := SubViewport.new()
var canvas_root := Control.new()
var _pane_scene := ScenePaneStack.new()
var _pane_members_dirty := true
var _expanded_tile := ""
var _expanded_tab := -1
signal expansion_finished
var _expansion_started_usec := -1
var _expansion_key := ""
var _expansion_from := Rect2()
var _expansion_blur := 0.0
var _expansion_start_blur := 0.0
var _expansion_fraction := 1.0
## Expand moved to a covered tile: the old sheet returns to its tile on the
## same edge progress, under the new one. Each of the two keeps its own depth
## start so neither changes tint on the first or last frame.
var _expansion_previous := ""
var _previous_from := Rect2()
var _swap_depths := {}
var _main_tiles: Array[String] = []
var chromium_links := preload("res://scenes/WorkspaceChromiumLinks.gd").new()
var agent_links := preload("res://scenes/AgentGraphOverlay.gd").new()
## Catches pointer input under the fixed chrome and forwards it into the canvas.
var pointer := preload("res://scenes/WorkspacePointer.gd").new()
## Desktop position of the last pointer event forwarded into the canvas.
var pointer_screen := Vector2.ZERO
var panes: Dictionary = { }
## Inherit PaneHeader.tscn to style pane chrome without replacing pane behavior.
@export var pane_header_scene: PackedScene = preload("res://scenes/PaneHeader.tscn")
## What each pane's strip shows (ModService.pane_status), published to its mod.
var pane_status: Dictionary = { }
var pane_titles: Dictionary[String, Label] = { }
var status_strips: Dictionary = { }
var _status_layout_snapshot: Array = []
var _status_placements: Dictionary = { }
var _status_motion: Dictionary = { }
var status_layout_updates := 0
var _status_sources: Dictionary = { }
var _status_graph: Node
## Pane whose title row is under the pointer; only it shows title actions.
var _hovered_header := ""
var pane_rects: Dictionary[String, Rect2] = { }
## Logical sheet area covered by the raster, independent of pane/PTY sizes.
var raster_region := Rect2()
var navigation_render_until := 0
var navigation_render_frame := -10
var _navigation_render_timer := Timer.new()
const MILD_RASTER_ZOOM := 1.10
const LARGE_RASTER_ZOOM := 1.15
const RASTER_ZOOM_HYSTERESIS := 0.001
var _raster_zoom := 1.0
var _pending_raster_zoom := 0.0
var _pending_raster_region := Rect2()
var _raster_settle_timer := Timer.new()
## The frame that already spent its one extra camera-driven presentation flush.
var _camera_reflush_frame := -1
var drop_hint := Panel.new()
var hint_text := Label.new()
var _refreshing := false
var _held := 0
var _pointer_in_canvas := false
var _navigation_drag := false
var mobile_pointer: Control
var _navigation_press: InputEventMouseButton
var _navigation_delta := Vector2.ZERO
var _last_gesture: Array = []
## Generic Godot gestures omit native phase/centroid data. Remember their
## starting anchor until inactivity or ordinary pointer input ends the pinch.
var _pinch_anchor := Vector2.INF
var _pinch_last_msec := 0
@export var pinch_pan_speed := 3.0
const PINCH_IDLE_MSEC := 350
var overview := false
var navigation_center := Vector2.ZERO
var navigation_zoom := 1.0
## The zoom a navigation excursion left Main View at; NAN when Overview was
## chosen outright or restored. While the zoom is unchanged the excursion only
## panned, and typing in Main returns there (`_return_to_main_for_typing`).
var _departure_zoom := NAN
## Typing started a return to Main; claim Main as that input would once there.
var _claim_on_main := false
## How far Android's keyboard and compact chrome moved this view's centre on
## screen. Saved navigation leaves it out, as if the keyboard were closed.
var inset_shift := Vector2.ZERO
var _remote_move_tween: Tween
var _remote_move_offsets := {}
var _remote_move_weight := 0.0
var _remote_move_tab := -1
var _inspect_tween: Tween
## Overview decorations (Main View's outline, the selected panes' glow) fade
## out while a fit flies into Main View, reaching zero as it lands.
var overview_fade := 1.0
## A fit to Main View that reflows this window's Main View: holds the frame on
## screen, then stretches the reflowed workspace (FitReflowTransition).
var _fit_reflow: Control
var _fit_return: Dictionary = { }
var _main_nav: RefCounted = ClassDB.instantiate("SceneMainDetent")
var _inspection: RefCounted = ClassDB.instantiate("SceneInspection")
## The fits' tween steps on the dock slide's clock (motion::SlideClock): a
## late frame advances the camera at most one paced frame (_pace_inspection).
var _inspect_clock: RefCounted = ClassDB.instantiate("SlideClock")
## The tween's seconds when the clock started (-1: not yet), and the process
## seconds since then.
var _inspect_clock_from := -1.0
var _inspect_clock_time := 0.0
## Main View outline and selection glow (scene-core workspace_outline).
var outline_spec: Dictionary = ClassDB.instantiate("SceneWorkspaceOutline").spec()
var moving := ""
var toolbar := HBoxContainer.new()
var tile_button: Button
var split_right_button: Button
var split_down_button: Button
var overview_button: Button
var main_button: Button
var boundary := Panel.new()
var layout_preview := preload("res://scenes/WorkspaceDropPreview.gd").new()
var preview_plan: Dictionary = { }
## preview_window_move()'s arguments for preview_plan, the point as shown: a
## tile slide re-targets it each frame.
var _preview_args: Array = []
var tile_resize: Dictionary = { }
var pane_physics := preload("res://scenes/WorkspacePhysics.gd").new()
var physics_tab := -1
var physics_typing := false
var _typing_tab := -1
var _typing_timer := Timer.new()
var _pane_zoom := TypingPaneZoom.new()
var _pane_zoom_tab := -1
var _projection_world: Node
var _presentation_pending := false
var _headers_dirty := false
var _last_presentation_frame := -1
var _raster_dirty := false
var _links_dirty := false


func bind_host(value: Node) -> void:
	host = value


var _initialized := false


func _ready() -> void:
	set_process(false)
	_typing_timer.one_shot = true
	_typing_timer.wait_time = 0.8
	_typing_timer.timeout.connect(_typing_finished)
	add_child(_typing_timer)
	_navigation_render_timer.one_shot = true
	_navigation_render_timer.wait_time = 0.16
	_navigation_render_timer.timeout.connect(_finish_navigation_render)
	add_child(_navigation_render_timer)
	_raster_settle_timer.one_shot = true
	_raster_settle_timer.wait_time = 0.16
	_raster_settle_timer.timeout.connect(_projection_changed)
	add_child(_raster_settle_timer)
	mouse_filter = Control.MOUSE_FILTER_IGNORE
	foreground_clip.name = "ForegroundClip"
	foreground_clip.mouse_filter = Control.MOUSE_FILTER_IGNORE
	foreground_clip.clip_contents = true
	add_child(foreground_clip)
	foreground_root.name = "Foreground"
	foreground_root.mouse_filter = Control.MOUSE_FILTER_IGNORE
	foreground_clip.add_child(foreground_root)
	# First visual child, so the tab bar keeps its own input.
	pointer.mouse_filter = Control.MOUSE_FILTER_STOP
	pointer.focus_mode = Control.FOCUS_NONE
	foreground_root.add_child(pointer)
	pointer.set_anchors_and_offsets_preset(Control.PRESET_FULL_RECT)
	pointer.gui_input.connect(_forward_pointer)
	pointer.mouse_entered.connect(_pointer_entered)
	pointer.mouse_exited.connect(_pointer_left)
	if OS.has_feature("macos") or preload("res://scenes/input/InteractionProfile.gd").touch_controls():
		mobile_pointer = preload("res://scenes/input/MobilePointer.gd").new()
		mobile_pointer.view = self
		add_child(mobile_pointer)
	# Linear premultiplied, like the terminal textures the sheet shader expects.
	canvas.transparent_bg = true
	canvas.use_hdr_2d = true
	canvas.disable_3d = true
	# Redrawn only when something on it changed: Chromium page frames in a
	# world with a video layer reach the screen without it.
	RenderUpdates.configure(canvas, true)
	canvas.handle_input_locally = true
	# Menus and tooltips stay on the sheet with the window they belong to.
	canvas.gui_embed_subwindows = true
	# Godot draws deeper viewports first, then siblings in creation order.
	#
	# Inside the world's viewport, ahead of its 3D passes, and holding the
	# terminals' viewports, every frame renders terminals, then this canvas, then
	# the world that shows it.
	#
	# Anywhere shallower, the sheet lags output by two frames.
	host.world_viewport.add_child(canvas)
	canvas_root.mouse_filter = Control.MOUSE_FILTER_IGNORE
	canvas.add_child(canvas_root)
	# Keep routing in screen coordinates, but render ownership wires below panes.
	foreground_root.add_child(chromium_links)
	chromium_links.set_anchors_and_offsets_preset(Control.PRESET_FULL_RECT)
	chromium_links.mount_wire_layer(canvas_root, canvas_point_at)
	foreground_root.add_child(agent_links)
	agent_links.set_anchors_and_offsets_preset(Control.PRESET_FULL_RECT)
	# Blender node_draw_nodetree draws established links before foreground nodes.
	# Share the terminal canvas so pane contents naturally occlude the links.
	agent_links.mount_wire_layer(canvas_root, canvas_point_at)
	if tab_bar == null:
		tab_bar = host.ui.create_tab_strip()
		add_child(tab_bar)
	tab_bar.set_anchors_and_offsets_preset(Control.PRESET_TOP_WIDE)
	tab_bar.offset_bottom = 34
	tab_bar.z_index = 10
	tab_bar.item_rect_changed.connect(host._sync_world_chrome_clip)
	tab_bar.visibility_changed.connect(host._sync_world_chrome_clip)
	tab_bar.item_rect_changed.connect(host._resize_menu_content, CONNECT_DEFERRED)
	tab_bar.visibility_changed.connect(host._resize_menu_content, CONNECT_DEFERRED)
	tab_bar.item_rect_changed.connect(_sync_foreground_clip)
	tab_bar.visibility_changed.connect(_sync_foreground_clip)
	drop_hint.mouse_filter = Control.MOUSE_FILTER_IGNORE
	drop_hint.z_index = 30
	var hint_style := StyleBoxFlat.new()
	hint_style.set_content_margin_all(16)
	hint_style.set_corner_radius_all(8)
	hint_style.bg_color = Color(0.25, 0.49, 0.8, 0.25)
	hint_style.border_color = Color('88baff')
	hint_style.set_border_width_all(2)
	drop_hint.add_theme_stylebox_override('panel', hint_style)
	hint_text.mouse_filter = Control.MOUSE_FILTER_IGNORE
	hint_text.horizontal_alignment = HORIZONTAL_ALIGNMENT_CENTER
	hint_text.vertical_alignment = VERTICAL_ALIGNMENT_CENTER
	drop_hint.add_child(hint_text)
	hint_text.set_anchors_and_offsets_preset(Control.PRESET_FULL_RECT)
	canvas_root.add_child(drop_hint)
	drop_hint.hide()
	# This border lives on the sheet, so its dimensions track the OS window.
	boundary.mouse_filter = Control.MOUSE_FILTER_IGNORE
	# Only the canvas draws it, never a tab switch's live views.
	boundary.visibility_layer = MAIN_OUTLINE_LAYER
	boundary.hide()
	var border := StyleBoxFlat.new()
	border.bg_color = Color(0, 0, 0, 0)
	border.border_color = outline_spec.tint
	border.set_border_width_all(int(outline_spec.main_view_width))
	boundary.add_theme_stylebox_override("panel", border)
	canvas_root.add_child(boundary)
	canvas_root.move_child(boundary, 0)
	toolbar.position = Vector2(8, BAR_HEIGHT + 4)
	toolbar.z_index = 15
	foreground_root.add_child(toolbar)
	for button in [tile_button, split_right_button, split_down_button, overview_button, main_button]:
		if button == null:
			continue
		button.focus_mode = Control.FOCUS_NONE
		if button.get_parent() == null:
			toolbar.add_child(button)
	if tile_button != null:
		tile_button.toggle_mode = true
		tile_button.text = "Tile"
		tile_button.tooltip_text = "Tile windows inside Main View; stashed windows stay free"
		tile_button.pressed.connect(toggle_tiling)
	if split_right_button != null:
		split_right_button.icon = split_icon(false)
		split_right_button.tooltip_text = "New pane right (prefix, then backslash)"
		split_right_button.pressed.connect(split_window.bind("h"))
	if split_down_button != null:
		split_down_button.icon = split_icon(true)
		split_down_button.tooltip_text = "New pane below (prefix, then -)"
		split_down_button.pressed.connect(split_window.bind("v"))
	if overview_button != null:
		overview_button.text = "Overview"
		overview_button.pressed.connect(show_overview)
	if main_button != null:
		main_button.text = "Fit to Main View"
		main_button.pressed.connect(fit_to_main_area)
	toolbar.visible = toolbar.get_child_count() > 0
	canvas_root.add_child(layout_preview)
	layout_preview.hide()
	get_window().focus_exited.connect(cancel_tile_resize)
	get_window().focus_exited.connect(_cancel_navigation_drag)
	resized.connect(cancel_tile_resize)
	resized.connect(_sync_foreground_clip)
	resized.connect(func(): _refresh_after_resize.call_deferred())
	_sync_foreground_clip()
	_initialized = true


func _foreground_rect() -> Rect2:
	var top := 0.0
	if is_instance_valid(host):
		top = clampf(host.workspace_chrome_bottom() - global_position.y, 0.0, size.y)
	return Rect2(0, top, maxf(0, size.x), maxf(0, size.y - top))


func _sync_foreground_clip() -> void:
	var area := _foreground_rect()
	foreground_clip.position = area.position
	foreground_clip.size = area.size
	foreground_root.position = -area.position
	foreground_root.size = size
	toolbar.position.y = area.position.y + 4.0
	_dirty_links(&"clip")
	_invalidate_headers()


## One vector icon per action; no font-specific glyph dependency.
func split_icon(down: bool) -> Texture2D:
	var divider := '<path d="M3 12h18"/>' if down else '<path d="M12 3v18"/>'
	var svg := '<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24"><g fill="none" stroke="white" stroke-width="2"><rect x="3" y="3" width="18" height="18" rx="2"/>' + divider + '</g></svg>'
	return DPITexture.create_from_string(svg, 28.0 / 24.0)


## Context-menu variant: the split icon plus an arrow inside the half where the
## new pane appears ("left", "right", "up", "down").
func split_direction_icon(direction: String) -> Texture2D:
	var arrows := {
		"left": "M10.5 12H5.5M7.5 10L5.5 12L7.5 14",
		"right": "M13.5 12H18.5M16.5 10L18.5 12L16.5 14",
		"up": "M12 10.5V5.5M10 7.5L12 5.5L14 7.5",
		"down": "M12 13.5V18.5M10 16.5L12 18.5L14 16.5",
	}
	assert(arrows.has(direction), "Unknown split direction: " + direction)
	var down := direction == "up" or direction == "down"
	var divider := '<path d="M3 12h18"/>' if down else '<path d="M12 3v18"/>'
	var svg: String = '<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24"><g fill="none" stroke="white" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><rect x="3" y="3" width="18" height="18" rx="2"/>' + divider + '<path stroke-width="1.75" d="' + arrows[direction] + '"/></g></svg>'
	return DPITexture.create_from_string(svg, 28.0 / 24.0)


func dividers_at(point: Vector2, touch := false) -> Array[Dictionary]:
	var result: Array[Dictionary] = []
	if not moving.is_empty() or not host.application.drag.is_empty():
		return result
	var group: Dictionary = host.workspace_layout.tab(host.workspace_layout.active)
	var tree: Dictionary = group.get("tree", { })
	if not tree.get("tiling", false) or not _expansion_key.is_empty():
		return result
	var over := window_at(point)
	if (
		not over.is_empty()
		and (
			Layout.find(tree, over).get("stashed", false)
			or Layout.find(tree, over).get("graph_floating", false)
			# The header (title and buttons) wins over the divider grip, which grows with zoom.
			or panes[over].header.covers(canvas_root.get_global_transform() * point)
			# Presentation keeps the pane's top strip for its exit pull-down.
			or panes[over].reserves_presentation_top(panes[over].get_transform().affine_inverse() * point, touch)
		)
	):
		return result
	var nearest := { }
	var distances := { }
	for divider in Layout.tile_dividers(
		tree.get("tiles", { }),
		Layout.tiling_area(tree, content_rect()),
		[],
		host.tiling_config.gap,
	):
		# Mouse borders retain their existing grip. Finger targets stay at
		# least 44 screen pixels wide through zoom and camera tilt.
		var padding := Vector2(12, 12)
		if touch:
			var screen := window_point(point)
			var pixels := Vector2(
				screen.distance_to(window_point(point + Vector2.RIGHT)),
				screen.distance_to(window_point(point + Vector2.DOWN)),
			)
			padding = Vector2(22, 22) / pixels.max(Vector2(.001, .001))
			if divider.axis == "h": padding.x = maxf(0, padding.x - divider.rect.size.x * .5)
			else: padding.y = maxf(0, padding.y - divider.rect.size.y * .5)
		if not divider.rect.grow_individual(padding.x, padding.y, padding.x, padding.y).has_point(point):
			continue
		var distance := (
			absf(point.x - divider.rect.get_center().x)
			if divider.axis == "h"
			else absf(point.y - divider.rect.get_center().y)
		)
		if distance < distances.get(divider.axis, INF):
			distances[divider.axis] = distance
			nearest[divider.axis] = divider
	for axis in ["h", "v"]:
		if nearest.has(axis):
			result.append(nearest[axis])
	return result


func divider_cursor(dividers: Array[Dictionary], point: Vector2) -> int:
	if dividers.size() == 2:
		var key := window_at(point)
		if pane_rects.has(key):
			var delta: Vector2 = point - pane_rects[key].get_center()
			return Control.CURSOR_FDIAGSIZE if delta.x * delta.y >= 0 else Control.CURSOR_BDIAGSIZE
		return Control.CURSOR_FDIAGSIZE
	return Control.CURSOR_HSIZE if dividers[0].axis == "h" else Control.CURSOR_VSIZE


## Ends a divider drag on `tab` without restoring its starting tiles (the
## owner's newer layout is already shown).
func drop_tile_resize(tab: int) -> void:
	if not tile_resize.is_empty() and int(tile_resize.get("tab", -1)) == tab:
		tile_resize = { }
		agent_links.tools.before = {}
		_held = 0
		pointer.mouse_default_cursor_shape = Control.CURSOR_ARROW


func cancel_tile_resize() -> void:
	if tile_resize.is_empty():
		return
	var group: Dictionary = host.workspace_layout.tab(tile_resize.tab)
	if not group.is_empty():
		group.tree["tiles"] = tile_resize.before
	tile_resize = { }
	agent_links.tools.before = {}
	_held = 0
	pointer.mouse_default_cursor_shape = Control.CURSOR_ARROW
	refresh()
	if not group.is_empty():
		# A metadata-triggered commit may have reached the owner mid-drag.
		# Cancellation must publish the restored weights as the newest edit.
		host.session_backend.resize_tiles(host)
		host.ui_changed.emit()


func _start_tile_resize(point: Vector2, touch := false) -> bool:
	var dividers := dividers_at(point, touch)
	if dividers.is_empty():
		return false
	var group: Dictionary = host.workspace_layout.tab(host.workspace_layout.active)
	agent_links.tools.sync()
	agent_links.tools.begin_edit()
	tile_resize = {
		"tab": group.id,
		"before": group.tree.tiles.duplicate(true),
		"dividers": dividers,
		"start": point,
	}
	pointer.mouse_default_cursor_shape = divider_cursor(dividers, point)
	return true


func _update_tile_resize(point: Vector2) -> void:
	var group: Dictionary = host.workspace_layout.tab(tile_resize.tab)
	if group.is_empty() or host.workspace_layout.active != tile_resize.tab:
		cancel_tile_resize()
		return
	var delta: Vector2 = point - tile_resize.start
	var tiles: Dictionary = tile_resize.before.duplicate(true)
	for divider in tile_resize.dividers:
		Layout.resize_tiles(tiles, divider, delta.x if divider.axis == "h" else delta.y)
	group.tree["tiles"] = tiles
	refresh()


## `reset_camera`: the viewport changed, so the navigation camera starts over
## at its new size. A dock refit keeps the viewport, and the camera keeps its
## typing zoom, lean and framing; its next advance takes the docks' area
## (follow and visible rects). Resetting them made a Main View the navigation
## camera frames (another client's area) jump on Cmd+B while typing.
func _refresh_after_resize(reset_camera := true) -> void:
	if not is_inside_tree(): return
	# Container sizes and chrome settle after the resize signal. Refit using
	# those final dimensions, even while an unfocused world's animation sleeps.
	var passes := _refresh_passes
	# The refit below moves the camera: the graph syncs once, after it.
	_links_after_refit = true
	refresh()
	_links_after_refit = false
	var laid_out := _refresh_passes != passes
	# Laid out with the newest docks: a queued dock refresh is done.
	if laid_out: _dock_refresh = DOCK_IDLE
	if host == null or not is_instance_valid(host.world):
		if laid_out: _sync_links_after_refresh()
		return
	var world: Node = host.world
	if reset_camera and world.navigation_camera != null:
		world.navigation_camera.reset(canvas_size())
	world._fit_uv_basis()
	world._apply_camera_fx()
	if laid_out: _sync_links_after_refresh()


## No dock refresh queued; a plain refresh(); a _refresh_after_resize().
enum { DOCK_IDLE, DOCK_REFRESH, DOCK_REFIT }
## The dock refresh queued for this frame, if any.
var _dock_refresh := DOCK_IDLE
## Refreshes that got past refresh()'s guards.
var _refresh_passes := 0
## True while _refresh_after_resize() runs refresh(): it syncs the graph itself.
var _links_after_refit := false

## Dock changes (set_dock_insets, each slide frame's set_slide_insets) can
## arrive several times in one frame. Queue one deferred refresh that reads
## the newest docks when it runs; a refit request upgrades a plain one.
## `after_process` (Cmd+B during a Zoom To Main): the slide's first frame
## samples in this frame's process pass, after the deferred calls queued
## before it ran; a refresh run then synced the graph twice in that frame.
## While this view processes, the refresh waits for its _process and joins
## the slide's; still before the tweens step and the frame draws.
func _queue_dock_refresh(refit: bool, after_process := false) -> void:
	_probe("dock_request")
	var queued := _dock_refresh != DOCK_IDLE
	_dock_refresh = maxi(_dock_refresh, DOCK_REFIT if refit else DOCK_REFRESH)
	if queued: return
	if after_process and is_processing():
		_dock_refresh_after_process = true
		# Should processing stop before the pass, the draw still lays out the docks.
		if not RenderingServer.frame_pre_draw.is_connected(_run_held_dock_refresh):
			RenderingServer.frame_pre_draw.connect(_run_held_dock_refresh, CONNECT_ONE_SHOT)
		return
	_defer_dock_refresh()

## A queued dock refresh waits for this view's _process (_queue_dock_refresh).
var _dock_refresh_after_process := false

func _defer_dock_refresh() -> void:
	_run_dock_refresh.call_deferred()

## _process: the held dock refresh runs at the flush after the process pass,
## with what the slide sampled before it (its process priority is lower).
func _take_held_dock_refresh() -> void:
	if not _dock_refresh_after_process: return
	_dock_refresh_after_process = false
	if _dock_refresh != DOCK_IDLE: _defer_dock_refresh()

## frame_pre_draw, when no process pass took the held dock refresh.
func _run_held_dock_refresh() -> void:
	if not _dock_refresh_after_process: return
	_dock_refresh_after_process = false
	_run_dock_refresh()

## refresh() got past its guards. It lays out the newest docks, so a queued
## plain dock refresh has nothing left; a refit still runs.
func _note_refresh_pass() -> void:
	_refresh_passes += 1
	_probe("refresh")
	_probe_refresh_caller()
	if _dock_refresh == DOCK_REFRESH: _dock_refresh = DOCK_IDLE

func _run_dock_refresh() -> void:
	var kind := _dock_refresh
	_dock_refresh = DOCK_IDLE
	if kind == DOCK_REFIT: _refresh_after_resize(false)
	elif kind == DOCK_REFRESH: refresh()


## The canvas is this view as the resting camera frames it, in layout pixels:
## window rectangles are canvas rectangles, in every world.
func canvas_size() -> Vector2:
	# Round up, but not for float noise.
	return (size - Vector2(.01, .01)).ceil()


func canvas_scale() -> float:
	return maxf(
		float(canvas.size.x) / maxf(raster_region.size.x, 1.0),
		float(canvas.size.y) / maxf(raster_region.size.y, 1.0),
	)


func sync_canvas() -> void:
	var layout := Vector2i(canvas_size())
	if layout.x < 1 or layout.y < 1:
		return
	if not raster_region.has_area():
		raster_region = Rect2(Vector2.ZERO, Vector2(layout))
	canvas.size_2d_override = layout
	canvas.size_2d_override_stretch = true
	canvas.oversampling = true
	if not holding_navigation_render_targets():
		var raster := _canvas_raster_size(get_viewport().get_final_transform().get_scale().x)
		if canvas.size != raster:
			canvas.size = raster
	canvas_root.size = Vector2(layout)


## Texel density for a raster shown at `value` screen-pixel density. At the
## screen's own density (Main View) it is exact, so a fractional scale such as
## Android's 2.625x maps texels 1:1 to pixels; rounding it up to 3x resampled
## every glyph. Zoomed views round up to half steps to limit re-rasterizing.
static func raster_density(value: float, screen: float) -> float:
	if absf(value - screen) < 0.01: return screen
	return ceilf(maxf(value, 1.0) * 2.0) / 2.0


func screen_density() -> float:
	return maxf(get_viewport().get_final_transform().get_scale().x, 1.0)


func _canvas_raster_size(physical: float) -> Vector2i:
	physical = maxf(physical, 1.0)
	var density := raster_density(physical * _canvas_raster_zoom(), physical)
	var scale := ViewportUpdates.bounded_scale(raster_region.size, density, ViewportUpdates.target_pixel_limit())
	return Vector2i((raster_region.size * scale).floor()).max(Vector2i.ONE)


func _canvas_raster_zoom() -> float:
	var world: Node = host.world
	if world == null or not _presentation_settled():
		return _use_raster_zoom(1.0)
	if is_overview():
		_use_raster_zoom(1.0)
		var zoom: float = world._navigation_camera_zoom()
		return maxf(_displayed_camera_zoom(zoom) if world._adaptive_framing_enabled() else zoom, 0.05)

	var controller: float = world.fx_cam_zoom * world.gesture_zoom
	if OS.has_feature("android") or OS.has_feature("ios"):
		return controller if controller > LARGE_RASTER_ZOOM else 1.0

	var shown := _displayed_camera_zoom(controller)
	if controller > LARGE_RASTER_ZOOM and shown > LARGE_RASTER_ZOOM:
		# Keep following large zooms during the approach. Adaptive containment
		# can change the lens after the controller has picked its target.
		return _use_raster_zoom(shown if world.fx_camera.adaptive_enabled else controller)

	var threshold := MILD_RASTER_ZOOM - (RASTER_ZOOM_HYSTERESIS if _raster_zoom > 1.0 else 0.0)
	var refine := shown >= threshold or is_equal_approx(shown, threshold)
	var wanted := shown if refine else 1.0
	if refine == (_raster_zoom > 1.0):
		return _use_raster_zoom(wanted)
	# Both worlds observe the actual displayed pose. A stationary landing
	# can resize its crop and change density in this same reconciliation.
	var motion: CameraMotion = world.camera_motion
	if (
		motion.velocity.is_zero_approx() and motion.angular_velocity.is_zero_approx()
		and motion.framing_velocity.is_zero_approx()
	):
		return _use_raster_zoom(wanted)

	# A slow approach can spend several frames in this band. Wait for
	# both the displayed scale and the padded crop to stop changing.
	if not is_equal_approx(shown, _pending_raster_zoom) or raster_region != _pending_raster_region:
		_pending_raster_zoom = shown
		_pending_raster_region = raster_region
		_raster_settle_timer.start()
	if _raster_settle_timer.is_stopped():
		return _use_raster_zoom(wanted)
	return _raster_zoom


func _use_raster_zoom(zoom: float) -> float:
	_raster_settle_timer.stop()
	_pending_raster_zoom = 0.0
	_raster_zoom = zoom
	return zoom


func _displayed_camera_zoom(fallback: float) -> float:
	var pane: Control = panes.get(host.pane_focus)
	if pane == null or not pane.visible or not host.world.has_method("sheet_window_fraction"):
		return fallback
	# Project a horizontal span in sheet units at the drawn pane centre.
	# Its length already excludes the pane scale that WorkspacePane applies.
	var center := pane.get_transform() * (pane.size * 0.5)
	var radius := Vector2(32, 0)
	var left: Vector2 = host.world.sheet_window_fraction(sheet_from_layout(center - radius))
	var right: Vector2 = host.world.sheet_window_fraction(sheet_from_layout(center + radius))
	var zoom := ((right - left) * size).length() / (2.0 * radius.x)
	return zoom if is_finite(zoom) and zoom > 0.0 else fallback


func update_raster_region() -> void:
	var world: Node = host.world
	# While a transition hides the live sheet, keep the current raster crop
	# instead of resetting it to Main View and reallocating the hidden canvas.
	if world != null and world.tab_fx_t >= 0.0 and raster_region.has_area():
		# Hit-testing follows sheet_offset at once; so must the drawing.
		if drawn_sheet_offset() != _mapped_sheet_offset or drawn_sheet_scale() != _mapped_sheet_scale: _map_canvas(raster_region)
		return
	var full := Rect2(Vector2.ZERO, canvas_size())
	var region := full
	if (
		world != null
		and world.fly_dur <= 0.0 and world.tab_fx_t < 0.0
	):
		# The server's retained sheet can exceed this client's logical canvas,
		# including at normal zoom after a tab/world switch. Always measure the
		# visible sheet; cropping to canvas_size() would discard visible panes.
		var bounds := Rect2()
		var first := true
		# Sample the edges as well as corners: the sheet can be bent.
		for x in 5:
			for y in 5:
				var point: Vector2 = world.sheet_point_at(Vector2(x, y) / 4.0)
				if not point.is_finite():
					continue
				bounds = Rect2(point, Vector2.ZERO) if first else bounds.expand(point)
				first = false
		if not first:
			bounds = bounds.grow(48.0)
			if bounds.has_area():
				var start := (bounds.position / 32.0).floor() * 32.0
				var end := (bounds.end / 32.0).ceil() * 32.0
				region = Rect2(start, end - start)
	if not region.has_area():
		return
	var changed := not region.is_equal_approx(raster_region)
	raster_region = region
	var previous_size := canvas.size
	sync_canvas()
	changed = changed or canvas.size != previous_size
	_map_canvas(region)
	if world != null and world.fx_mat != null:
		world.set_workspace_render_region(
			Rect2(region.position / full.size, region.size / full.size)
		)
	boundary.visible = overview_fade > 0.0 if _inspect_tween != null else main_boundary_visible()
	boundary.modulate.a = overview_fade
	# Also supports custom worlds that publish their camera through this method.
	_dirty_links(&"raster")
	_invalidate_headers()
	if changed:
		for pane in panes.values():
			if pane.visible:
				pane._resize_terminal_preview()


## Layout points to texels of a canvas of `extent` showing sheet `region`,
## where the sheet draws layout point p at p * `content_scale` + `offset`.
static func canvas_mapping(region: Rect2, extent: Vector2, offset: Vector2, content_scale := 1.0) -> Transform2D:
	var scale := extent / region.size
	return Transform2D(Vector2(scale.x * content_scale, 0), Vector2(0, scale.y * content_scale), (offset - region.position) * scale)

## Draws the layout under `region` (sheet pixels) into the canvas texture.
func _map_canvas(region: Rect2) -> void:
	var mapping := canvas_mapping(region, canvas_size(), drawn_sheet_offset(), drawn_sheet_scale())
	_mapped_sheet_offset = drawn_sheet_offset()
	_mapped_sheet_scale = drawn_sheet_scale()
	if not canvas.canvas_transform.is_equal_approx(mapping):
		canvas.canvas_transform = mapping


func refresh() -> void:
	# Native window chrome can synchronously request layout while _ready builds
	# the tab strip. Wait until all workspace controls have been attached.
	if not _initialized:
		return
	if (
		_refreshing or not is_node_ready() or not is_inside_tree() or get_viewport() == null or not host.presentation_active
		or not canvas.is_inside_tree() or host.layout_transaction or size.x < 2 or size.y < 72
	):
		return
	if not tile_resize.is_empty() and host.workspace_layout.active != tile_resize.tab:
		cancel_tile_resize()
	_refreshing = true
	_note_refresh_pass()
	var main_frame_changed := _keep_laid_corner()
	var tile_sliding := false
	if not overview:
		var target := main_frame()
		# A hold that no longer applies (another tab or window size, or an
		# area this window lays out itself) ends: Main View frames afresh.
		if not _camera_hold.is_empty() and not target.has("sheet_scale"):
			_release_camera_hold()
			target = main_frame()
		# The owner's fixed area may change under the hold; an ownership
		# change at rest keeps the hold while the area stays this one.
		elif target.has("sheet_scale") and _shows_fixed_area(): _camera_hold.area = content_rect()
		tile_sliding = target.get("tile_slide", false)
		main_frame_changed = not navigation_center.is_equal_approx(target.center) or not is_equal_approx(navigation_zoom, target.zoom)
		_show_main_frame(target)
	else:
		# A Zoom To Main following the docks lands on tiles already sliding.
		var goal: Dictionary = _main_zoom_goal() if _main_zoom.get("follows", false) else {}
		sheet_offset = goal.get("sheet_offset", Vector2.ZERO)
		tile_sliding = goal.get("tile_slide", false)
		# Navigated: a later slide starts from the Main View shown on return.
		_shown_main = {}
	# The sheet offset for this frame is set: a held pane drag stays under the
	# pointer (set_window_rect's own refresh waits for this one).
	_follow_held_drag()
	_bind_projection_world()
	if physics_typing and _typing_tab != host.workspace_layout.active:
		_typing_timer.stop()
		_typing_finished()
	sync_canvas()
	adopt_terminal_viewports()
	var group: Dictionary = host.workspace_layout.tab(host.workspace_layout.active)
	if group.has("tree") and not group.tree.has("tiling_gap"):
		group.tree["tiling_gap"] = host.tiling_config.gap
	var shown: Array[String] = Layout.keys(group.get('tree', { }), true)
	for key in panes.keys():
		if host.workspace_layout.containing(key) < 0:
			# The owner may have queued its viewport first. Drop this consumer
			# before deferred deletion makes its ViewportTexture invalid.
			panes[key].texture.texture = null
			panes[key].queue_free()
			panes.erase(key)
			_pane_members_dirty = true
		else:
			panes[key].visible = key in shown
			# Hovering another tab hides a dragged pane. Without an OS pointer to
			# poll (Android), only its own input can still move or release it.
			var gesture: bool = panes[key]._pressed or panes[key]._resizing
			panes[key].process_mode = Node.PROCESS_MODE_INHERIT if key in shown or gesture else Node.PROCESS_MODE_DISABLED
	for key in shown:
		if not panes.has(key):
			var pane := preload('res://scenes/WorkspacePane.gd').new(pane_header_scene)
			pane.host = host
			pane.key = key
			panes[key] = pane
			_pane_members_dirty = true
			canvas_root.add_child(pane)
			pane.header_changed.connect(_invalidate_headers)
			pane.item_rect_changed.connect(_invalidate_headers)
			pane.visibility_changed.connect(_invalidate_headers)
			pane.handle.item_rect_changed.connect(_invalidate_headers)
			pane.body.item_rect_changed.connect(_invalidate_headers)
		panes[key].show()
		var id := PaneAddress.id(key)
		if host.is_terminal_pane(key) and not host.sessions.has(id) and host.world != null:
			host.session_for(id, host.world)
		panes[key].refresh()
	# A live tab switch's departing panes are hidden now; they still draw.
	_apply_live_switch_layers()
	pane_rects.clear()
	Layout.arrange(
		group.get('tree', { }),
		content_rect(),
		pane_rects,
		group.get("focused", ""),
		moving,
	)
	_sync_expansion(group.get("tree", {}))
	_update_tile_slide(tile_sliding)
	var tiled_area := Layout.tiling_area(group.get('tree', { }), _shown_area())
	for key in pane_rects:
		# Render the canonical position, including newly created neighbors above
		# Main View. Clamping here overlaps them with their source and prevents
		# focus navigation from seeing that they need to be revealed.
		#
		# Pointer moves still enforce reachability in set_window_rect().
		var tiled := key in _main_tiles
		panes[key].header.set_expansion(tiled, tiled and _main_tiles.size() > 1, key == _expanded_tile)
		panes[key].position = shown_rect(key).position
		panes[key].size = shown_rect(key).size
		panes[key].refresh_background(group.get('tree', { }), tiled_area)
		_apply_pane_zoom(key)
		# A landing pane's column sorts again at the size it lands at: its
		# last slide frame can stop within Godot's resize tolerance of it.
		if key in _settling_tiles: panes[key].settle_layout()
		# Resize a landing pane's grid once, after this refresh, at the
		# laid-out size.
		if key in _landed_tiles: panes[key]._resize_terminal_preview.call_deferred()
		else: panes[key]._resize_terminal_preview()
	_apply_expansion()
	# One full-frame world behind every floating window. Never reset its
	# anchors on refresh: that briefly shrank the PTY on every UI click.
	host.world_container.visible = host.world != null
	RenderUpdates.set_enabled(host.world_viewport, host.presentation_active and host.world_container.visible)
	for id in host.sessions:
		var visible_terminal: bool = PaneAddress.key(id) in shown
		var vp: SubViewport = host.sessions[id].vp
		# Visible panes set their own raster visibility after crop calculation.
		if not visible_terminal: ViewportUpdates.set_visible(vp, false)
		preload("res://scenes/TerminalViewportInput.gd").set_disabled(vp,
			not visible_terminal or not host.is_terminal_pane(host.pane_focus)
			or id != host.active_session_id
		)
	for id in host.chromiums:
		host.chromiums[id].selected = PaneAddress.key(id) in shown
	if tile_button != null:
		tile_button.set_pressed_no_signal(group.get("tree", { }).get("tiling", false))
	var focused := Layout.find(group.get("tree", { }), host.pane_focus)
	var can_split: bool = (not focused.is_empty() and focused.get("shown", true))
	if split_right_button != null:
		split_right_button.disabled = not can_split
	if split_down_button != null:
		split_down_button.disabled = not can_split
	boundary.position = _shown_area().position
	boundary.size = _shown_area().size
	# Layout changes must update the canvas mapping even when the world's
	# animation loop sleeps in an inactive window. Otherwise the old X/Y
	# scale squeezes the entire workspace into the newly sized viewport.
	_sync_status_sources()
	# Another client can resize Main while this window's typing camera sleeps.
	# Refit the sheet to the new area, then project the new layout before
	# measuring which part of it to rasterize.
	if is_instance_valid(host.world) and host.world.has_method("sync_sheet_window") and host.world.sync_sheet_window():
		main_frame_changed = true
	if main_frame_changed and is_instance_valid(host.world):
		host.world._apply_camera_fx()
	update_raster_region()
	_sync_links_after_refresh()
	_update_compact_headers()
	_update_monitor()
	_refreshing = false
	host.session_backend.sync_window_area(host)
	wake_pane_physics()
	queue_redraw()


func _notification(what: int) -> void:
	var profiled_started := Time.get_ticks_usec()
	_notification_body(what)
	preload("res://graffitty/frame_profile.gd").add("WorkspaceView._notification", Time.get_ticks_usec() - profiled_started)


func _notification_body(what: int) -> void:
	if what == NOTIFICATION_WM_WINDOW_FOCUS_OUT:
		_pinch_anchor = Vector2.INF
	if what == NOTIFICATION_TRANSLATION_CHANGED and is_node_ready() and is_instance_valid(host):
		_update_monitor()
		for key in status_strips: _refresh_status(key)

## Publishes the focused pane's samples and identity to the mods (the
## Pane Status panel and status line read them). Nothing renders unless they changed.
func _update_monitor() -> void:
	if not is_inside_tree() or not is_visible_in_tree(): return
	if host.application != null and host.application.mods != null: host.application.mods.publish_window(host)


## Unknown or stale samples must never look like a measured zero.
static func overview_resource_text(data: Dictionary, key: String, position := 0) -> String:
	var r: Dictionary = Mods.pane_resources(data, key, position)
	return "%s · CPU %s · RAM %s" % [r.label, r.cpu, r.memory]


func _compact_resources(key: String, position := -1) -> Dictionary:
	if position < 0:
		var tab: Dictionary = host.workspace_layout.tab(host.workspace_layout.containing(key))
		position = Layout.numbered_keys(tab.get("tree", {}), tab.get("focused", "")).find(key) + 1
	return Mods.pane_status(host, key, position)


func _sync_status_sources() -> void:
	var graph: Node = host.agent_api.graph if host.agent_api != null else null
	if _status_graph != graph:
		if is_instance_valid(_status_graph):
			_status_graph.changed.disconnect(_agent_status_changed)
		_status_graph = graph
		if is_instance_valid(graph): graph.changed.connect(_agent_status_changed)
	for key in _status_sources.keys():
		var source: Node = host.resource_monitor_for(PaneAddress.id(key)) if panes.has(key) else null
		if not is_instance_valid(_status_sources[key]) or _status_sources[key] != source:
			if is_instance_valid(_status_sources[key]):
				_status_sources[key].snapshot_changed.disconnect(_resource_status_changed.bind(key))
			_status_sources.erase(key)
	var positions := {}
	for key in panes:
		if not positions.has(key):
			var tab: Dictionary = host.workspace_layout.tab(host.workspace_layout.containing(key))
			var ordered := Layout.numbered_keys(tab.get("tree", {}), tab.get("focused", ""))
			for index in ordered.size(): positions[ordered[index]] = index + 1
		if not _status_sources.has(key):
			var source: Node = host.resource_monitor_for(PaneAddress.id(key))
			if source != null:
				_status_sources[key] = source
				source.snapshot_changed.connect(_resource_status_changed.bind(key))
		# Layout changes can renumber a pane without a new resource sample.
		_refresh_status(key, positions.get(key, 0))


func _resource_status_changed(_data: Dictionary, key: String) -> void:
	_refresh_status(key)
	if host.pane_focus == key: _update_monitor()
	var mods: Node = _mods()
	if mods != null: mods.queue_pane_resources()
	_invalidate_headers()


func _agent_status_changed() -> void:
	_dirty_links(&"agents") # Explicit edges can hide/reveal an ownership wire.
	for key in status_strips:
		if host.is_terminal_pane(key): _refresh_status(key)
	for key in panes: _refresh_header_agent(key)
	_update_monitor()
	_invalidate_headers()


func _refresh_status(key: String, position := -1) -> void:
	pane_status[key] = _compact_resources(key, position)
	var mods: Node = _mods()
	if mods != null: mods.publish_pane(host, key, pane_status[key])


func _mods() -> Node:
	return host.application.mods if host != null and host.get("application") != null and host.application.get("mods") != null else null


## Without a status strip, the title row keeps a running/awaiting agent visible.
func _refresh_header_agent(key: String) -> void:
	var pane: Control = panes.get(key)
	if not is_instance_valid(pane) or not pane.is_node_ready(): return
	var status := ""
	if host.is_terminal_pane(key) and host.agent_api != null:
		status = str(host.agent_api.graph.public_node(key).get("status", ""))
	pane.header.set_agent_status(status)
	pane.header.set_status_strip_shown(status_strips.has(key) and status_strips[key].visible)


## Desktop title actions follow the pointer to the topmost pane's title row.
func _update_header_hover(sheet_point: Vector2) -> void:
	var hovered := window_at(sheet_point) if sheet_point.is_finite() else ""
	if not hovered.is_empty():
		var pane: Control = panes[hovered]
		if pane.get("presentation_mode") == true or (pane.get_transform().affine_inverse() * sheet_point).y >= pane.body.position.y:
			hovered = ""
	if hovered == _hovered_header: return
	if panes.has(_hovered_header) and is_instance_valid(panes[_hovered_header]):
		panes[_hovered_header].header.set_hovered(false)
	_hovered_header = hovered
	if not hovered.is_empty(): panes[hovered].header.set_hovered(true)


func _enter_tree() -> void:
	RenderUpdates.add_draw_hook(_sync_video_layers)


func _exit_tree() -> void:
	RenderUpdates.remove_draw_hook(_sync_video_layers)
	_disconnect_projection_world()
	if is_instance_valid(_status_graph): _status_graph.changed.disconnect(_agent_status_changed)
	_status_graph = null
	for key in _status_sources:
		if is_instance_valid(_status_sources[key]):
			_status_sources[key].snapshot_changed.disconnect(_resource_status_changed.bind(key))
	_status_sources.clear()


## Registered pane mods (docs/developers/automation-and-extensions/mods.md), one copy of each per pane, sized to
## their content; the workspace only places the resulting strip.
func create_status_strip(key: String) -> Control:
	var mods: Node = _mods()
	var strip: Control = mods.create_pane_strip(host, key) if mods != null else Control.new()
	# Hover shows the badge's tooltip; the strip has no click handlers, so
	# presses still reach the pane under it.
	strip.mouse_filter = Control.MOUSE_FILTER_PASS
	strip.focus_mode = Control.FOCUS_NONE
	return strip


## Keep usable locations; otherwise slide to the nearest clear point on the
## same edge before changing edges. Empty means no unobstructed on-screen
## position exists; never fall back over stdout.
static func place_status_strips(
	desired: Array[Rect2],
	bounds: Rect2,
	owners: Array[Rect2],
	obstacles: Array[Rect2] = [],
	ports: Array[Rect2] = [],
	previous: Array[Rect2] = [],
) -> Array[Rect2]:
	return Layout._core().status_place(desired, bounds, owners, obstacles, ports, previous)


## Geometry policy is shared with native frontends; this boundary uses Godot values.
static func carry_status_strip(rect: Rect2, old_owner: Rect2, owner: Rect2, extent: Vector2) -> Rect2:
	return Layout._core().status_carry(rect, old_owner, owner, extent)


func _pane_screen_rect(pane: Control) -> Rect2:
	var rect := Rect2()
	var first := true
	# Include edge midpoints for the curved world sheet, not just its corners.
	for x in 3:
		for y in 3:
			var point := view_point(pane.get_transform() * (pane.size * Vector2(x * 0.5, y * 0.5)))
			if not point.is_finite():
				continue
			rect = Rect2(point, Vector2.ZERO) if first else rect.expand(point)
			first = false
	return rect


static func _rect_outline(rect: Rect2) -> PackedVector2Array:
	return PackedVector2Array([rect.position, Vector2(rect.end.x, rect.position.y), rect.end,
		Vector2(rect.position.x, rect.end.y)])


static func _polygon_bounds(points: PackedVector2Array) -> Rect2:
	var bounds := Rect2(points[0], Vector2.ZERO)
	for point in points: bounds = bounds.expand(point)
	return bounds


## Both panes are painted on the same sheet. Subtract covers there so adjacent
## edges still meet exactly after the camera bends or tilts the sheet.
static func _subtract_pane(piece: PackedVector2Array, cover: Control) -> Array[PackedVector2Array]:
	var transform := cover.get_transform()
	var local := transform.affine_inverse() * piece
	var bounds := _polygon_bounds(local)
	var overlap := Rect2(Vector2.ZERO, cover.size).intersection(bounds)
	if not overlap.has_area(): return [piece]
	if overlap == bounds: return []
	# Four disjoint strips cover the remaining bounds. Each clipped piece is
	# convex, even when this cover cuts a hole in the middle of the original.
	var remaining: Array[PackedVector2Array] = []
	for strip: Rect2 in [
		Rect2(bounds.position, Vector2(bounds.size.x, overlap.position.y - bounds.position.y)),
		Rect2(Vector2(bounds.position.x, overlap.end.y), Vector2(bounds.size.x, bounds.end.y - overlap.end.y)),
		Rect2(Vector2(bounds.position.x, overlap.position.y), Vector2(overlap.position.x - bounds.position.x, overlap.size.y)),
		Rect2(Vector2(overlap.end.x, overlap.position.y), Vector2(bounds.end.x - overlap.end.x, overlap.size.y))]:
		# A rotated edge can leave a rounding sliver in local coordinates.
		if minf(strip.size.x, strip.size.y) > 0.0001:
			for fragment in Geometry2D.intersect_polygons(local, _rect_outline(strip)):
				remaining.append(transform * fragment)
	return remaining


func _piece_in_content(piece: PackedVector2Array, content: Rect2) -> bool:
	var outline := PackedVector2Array()
	for i in piece.size():
		# Include edge midpoints for the curved world sheet.
		for at: Vector2 in [piece[i], (piece[i] + piece[(i + 1) % piece.size()]) * 0.5]:
			var point: Vector2 = host.world.sheet_window_fraction(sheet_from_layout(at)) * size if host.world != null and host.world.has_method("sheet_window_fraction") else at
			if not point.is_finite(): continue
			if content.has_point(point) and point.x > content.position.x and point.y > content.position.y: return true
			outline.append(point)
	return outline.size() >= 3 and _polygon_bounds(outline).intersects(content) and not Geometry2D.intersect_polygons(outline, _rect_outline(content)).is_empty()


func pane_in_content(key: String) -> bool:
	var pane: Control = panes.get(key)
	if not is_instance_valid(pane) or not pane.visible or pane.size.x <= 0 or pane.size.y <= 0: return false
	var content := viewport_content_rect()
	if not content.has_area(): return false
	var shape := pane.get_transform() * _rect_outline(Rect2(Vector2.ZERO, pane.size))
	if not _piece_in_content(shape, content): return false
	var bounds := _polygon_bounds(shape)
	var pieces: Array[PackedVector2Array] = [shape]
	var overlapped := false
	for cover: Control in panes.values():
		if cover == pane or not cover.visible or cover.z_index < pane.z_index: continue
		if cover.z_index == pane.z_index and cover.get_index() <= pane.get_index(): continue
		var transform := cover.get_transform()
		if transform.determinant() == 0.0 or not cover.size.is_finite(): continue
		var cover_bounds := transform * Rect2(Vector2.ZERO, cover.size)
		if not bounds.intersects(cover_bounds): continue
		overlapped = true
		var remaining: Array[PackedVector2Array] = []
		for piece in pieces: remaining.append_array(_subtract_pane(piece, cover))
		if remaining.is_empty(): return false
		pieces = remaining
	# Most panes have no overlapping siblings and need just the first projection.
	if not overlapped: return true
	for piece in pieces:
		if _piece_in_content(piece, content): return true
	return false


## Titles compensate navigation zoom inside the sheet, so typing motion and
## depth of field still affect them together with the pane.
func _presentation_settled() -> bool:
	return host.world.fly_dur <= 0.0 and host.world.tab_fx_t < 0.0


## Headers and status strips lay out only while the presentation rests.
## Push/Pull draws its tab switch live, so the switch alone does not count
## as moving: arriving titles and strips stay shown in flight.
func _layout_settled(for_transition: bool) -> bool:
	return for_transition or _presentation_settled() \
		or (host.world.fly_dur <= 0.0 and _live_tab_switch())


func _update_compact_headers(for_transition := false) -> void:
	if not is_inside_tree() or host == null or not is_instance_valid(host.world):
		return
	for key in status_strips.keys():
		if not panes.has(key) or not is_instance_valid(panes[key]):
			pane_status.erase(key)
			var parent: Node = status_strips[key].get_parent()
			if parent is CanvasGroup: parent.queue_free()
			else: status_strips[key].queue_free()
			status_strips.erase(key)
			_status_placements.erase(key)
	for key in pane_titles.keys():
		if not panes.has(key) or not is_instance_valid(panes[key]):
			pane_titles[key].queue_free()
			pane_titles.erase(key)
	var settled := _layout_settled(for_transition)
	var navigation_transform := _status_navigation_transform()
	for key in panes:
		var pane: Control = panes[key]
		if not is_instance_valid(pane) or not pane.is_node_ready():
			continue
		if key in _departing_panes:
			# Hidden for the arriving tab, still drawn by the departing live
			# view: hold its header as laid out. A redraw would blank it.
			continue
		if pane.get("presentation_mode") == true:
			pane.header.visible = false
			if pane_titles.has(key):
				pane_titles[key].visible = false
			if host.pane_focus != key and pane.has_method("_cancel_presentation_focus"):
				pane._cancel_presentation_focus()
			continue
		# view_point falls back to sheet coordinates when a projection is unavailable.
		# Validate layout here; only the title bounds need projecting.
		var eligible: bool = settled and pane.visible and pane.get_transform().is_finite() \
			and pane.size.is_finite() and is_finite(pane.body.position.y)
		# Layout responds to deliberate navigation, never typing magnification.
		var header_height := navigation_transform.basis_xform(Vector2(0, pane.body.position.y)).length()
		var compact: bool = eligible and header_height < COMPACT_HEADER_THRESHOLD
		if preload("res://scenes/input/InteractionProfile.gd").touch_controls():
			# Each client compares against its own fitted footprint, not server pixels.
			var area := content_rect().intersection(Rect2(Vector2.ZERO, size))
			var fit := minf(area.size.x / pane.size.x, area.size.y / pane.size.y) * .9
			var shown := navigation_transform.x.length()
			compact = eligible and shown < fit * .5
		if not eligible:
			# Hold the header as it was last laid out while the presentation
			# moves (a tab switch, a camera flight) or the pane is hidden.
			# Transition captures mirror this live header, so a change here
			# would pop icons onto, or off, the panes in flight.
			compact = pane.compact_header
		if not pane_titles.has(key):
			var title := preload("res://scenes/mods/PaneTitle.gd").new()
			title.name = "PaneTitle"
			title.mouse_filter = Control.MOUSE_FILTER_IGNORE
			title.clip_text = true
			title.text_overrun_behavior = TextServer.OVERRUN_TRIM_ELLIPSIS
			title.vertical_alignment = VERTICAL_ALIGNMENT_CENTER
			title.add_theme_font_override("font", pane.handle.get_theme_font("font"))
			title.add_theme_font_size_override("font_size", pane.handle.get_theme_font_size("font_size"))
			title.add_theme_color_override("font_color", pane.handle.get_theme_color("font_color"))
			pane.add_child(title)
			pane_titles[key] = title
		var title: Label = pane_titles[key]
		var navigation := [host.world.get_instance_id(), host.world.active, size, overview, navigation_center, navigation_zoom, pane.position, pane.size, host.world.pose_eye, host.world.pose_forward, host.world.pose_up, host.world.pose_half_x]
		if title.get_meta("navigation", []) != navigation:
			title.scale = Vector2.ONE * host.world.title_navigation_scale(pane.position)
			title.set_meta("navigation", navigation)
		# Header actions share the title's readable scale.
		pane.header.scale = title.scale
		_layout_header_width(pane)
		var title_height := title.get_theme_font("font").get_height(title.get_theme_font_size("font_size"))
		if eligible: pane.set_compact_header(compact, title_height * title.scale.y)
		var handle_rect: Rect2 = pane.title_handle_rect()
		title.position = Vector2(maxf(2.0, handle_rect.position.x), 1.0)
		title.size = Vector2(maxf(0.0, minf(pane.size.x - 2.0, handle_rect.end.x) - title.position.x) / title.scale.x,
			title_height)
		title.text = pane.title_for_label(title)
		title.tooltip_text = pane.handle.tooltip_text
		title.visible = eligible and pane.size.y >= title.position.y + title.size.y * title.scale.y \
			and Rect2(Vector2.ZERO, size).intersects(title_screen_rect(title))
		title.refresh_title_glass()
		pane.handle.modulate.a = 0.0
		# Reserve room locally; no inverse camera samples or PTY resizing needed.
		var inset := 0.0
		if title.visible and host.is_terminal_pane(key):
			inset = maxf(0.0, title.position.y + title.size.y * title.scale.y + title.scale.y - pane.body.position.y)
		if not compact:
			inset = maxf(inset, pane.header.size.y * pane.header.scale.y - pane.body.position.y)
		pane.set_title_inset(inset)
	_update_status_strips(for_transition)
	_apply_live_switch_layers()


## Bake readable status placement in the deliberate navigation frame. The live
## camera then tilts, magnifies and blurs this canvas with the rest of the sheet.
## Layout to screen through the camera and the sheet's content transform
## (sheet_from_layout): status strips, headers and graph ports keep their
## screen size when a held camera scales the content.
func _status_navigation_transform() -> Transform2D:
	var navigating := uses_navigation_camera()
	var zoom := maxf(world_camera_zoom(), .01) if navigating else 1.0
	var center := world_camera_center() if navigating else canvas_size() * .5
	var content := drawn_sheet_scale()
	return _status_transform(center, zoom) * Transform2D(Vector2(content, 0), Vector2(0, content), drawn_sheet_offset())


func _status_transform(center: Vector2, zoom: float) -> Transform2D:
	var scale := size / canvas_size().max(Vector2.ONE) * zoom
	return Transform2D(Vector2(scale.x, 0), Vector2(0, scale.y), size * .5 - center * scale)


func _update_status_strips(for_transition := false) -> void:
	if not _status_motion.is_empty() and not for_transition: return
	if for_transition:
		# Session topology and agent identity can arrive in the same frame.
		# Measure the current mod tree before freezing its size and placement;
		# otherwise the newly added agent row is clipped out of the capture.
		for key in status_strips:
			_refresh_status(key)
			_measure_status_strip(status_strips[key])
	var settled := _layout_settled(for_transition)
	_layout_status_strips(_status_navigation_transform(), settled)


func _measure_status_strip(strip: Control) -> void:
	if strip.has_method("render_now"):
		strip.render_now()
	else:
		for child in strip.get_children():
			if child is Control: _measure_status_strip(child)


func _has_session_status(key: String) -> bool:
	var id := PaneAddress.id(key)
	return not host.chromiums.has(id) or host.chromiums[id].main_window


func _layout_status_strips(mapping: Transform2D, settled: bool) -> void:
	# The visible content area, not the whole foreground: docked panels cover
	# its sides, and a strip placed under one is cut off.
	var bounds := viewport_content_rect()
	var snapshot: Array = [host.world.get_instance_id(), host.world.active, mapping, bounds, settled]
	# Only pane stacking affects occlusion. Raising a pane past paint-only
	# siblings (for example while typing) must not invalidate status placement.
	snapshot.append(_capture_pane_scene())
	var displayed := _pane_scene.rectangles()
	for key in panes:
		var pane: Control = panes[key]
		if not is_instance_valid(pane) or not pane.is_node_ready(): continue
		var minimum: Vector2 = status_strips[key].get_combined_minimum_size() if status_strips.has(key) else Vector2.ZERO
		snapshot.append([key, pane.visible, pane.body.position.y, minimum, _has_session_status(key)])
	var port_rects: Array[Rect2] = []
	for output in [false, true]:
		var sockets: Dictionary = agent_links.sockets(output)
		for socket: String in sockets:
			var port: Control = sockets[socket]
			if port.is_visible_in_tree():
				# Use the socket's authored anchor and fixed hit-box offset. Its
				# current screen position includes the temporary camera effects.
				# Mid-slide the port shows where its pane shows.
				var anchor: Vector2 = agent_links.shown_anchor(Ports.node_id(socket), port.get_meta("sheet_anchor"))
				var offset: Vector2 = port.get_meta("anchor_offset")
				port_rects.append(Rect2(mapping * anchor + offset, port.size).grow(4))
	snapshot.append(port_rects)
	if snapshot == _status_layout_snapshot: return
	_status_layout_snapshot = snapshot
	status_layout_updates += 1
	var keys: Array[String] = []
	var desired: Array[Rect2] = []
	var owners: Array[Rect2] = []
	var previous: Array[Rect2] = []
	var obstacles: Array[Rect2] = []
	var exposed: Dictionary
	for key in displayed:
		if panes[key].is_node_ready(): obstacles.append(mapping * displayed[key])
	for key in panes:
		var pane: Control = panes[key]
		if not is_instance_valid(pane) or not pane.is_node_ready(): continue
		if status_strips.has(key): status_strips[key].modulate.a = 1.0
		var show_status: bool = _has_session_status(key) and settled and pane.visible and pane.get("presentation_mode") != true and pane.body.position.y * mapping.y.length() < STATUS_STRIP_THRESHOLD
		if not show_status:
			if status_strips.has(key): status_strips[key].hide()
			continue
		if not status_strips.has(key):
			var strip := create_status_strip(key)
			strip.z_index = 6
			canvas_root.add_child(strip)
			status_strips[key] = strip
			_update_strip_depth(key)
			strip.minimum_size_changed.connect(_invalidate_headers)
			_refresh_status(key)
			# Measure now: placement below needs the strip's extent this frame.
			_measure_status_strip(strip)
		if exposed.is_empty(): exposed = _pane_scene.exposed_headers(HEADER_HEIGHT)
		var frame: Rect2 = mapping * displayed.get(key, Rect2())
		var on_screen := (exposed.has(key) or covered_tile(key)) and Rect2(Vector2.ZERO, size).intersects(frame)
		var strip: Control = status_strips[key]
		strip.visible = show_status and on_screen
		if not strip.visible:
			continue
		# Use the requested extent for geometry. Container layout can round its
		# actual size by a subpixel after scaling; never feed that into history.
		var extent := Vector2(
			maxf(1, strip.get_combined_minimum_size().x),
			maxf(44, strip.get_combined_minimum_size().y),
		)
		strip.size = extent
		keys.append(key)
		owners.append(frame)
		var saved: Dictionary = _status_placements.get(key, {})
		previous.append(carry_status_strip(saved.get("rect", Rect2()), saved.get("owner", Rect2()), frame, extent))
		desired.append(Rect2(Vector2(frame.position.x, frame.position.y - extent.y - 3), extent))
	var positions := place_status_strips(
		desired,
		bounds,
		owners,
		obstacles,
		port_rects,
		previous,
	)
	for index in keys.size():
		var key := keys[index]
		var strip: Control = status_strips[key]
		strip.visible = positions[index].has_area()
		if strip.visible:
			_status_placements[key] = {"rect": positions[index], "owner": owners[index]}
			strip.scale = positions[index].size / strip.size.max(Vector2.ONE) / mapping.get_scale()
			strip.position = mapping.affine_inverse() * positions[index].position
	for key in panes: _refresh_header_agent(key)


func _status_appearance() -> Dictionary:
	var result := {}
	for key in status_strips:
		var strip: Control = status_strips[key]
		result[key] = {"rect": Rect2(strip.position, strip.size * strip.scale),
			"alpha": strip.modulate.a if strip.visible else 0.0, "visible": strip.visible}
	return result


func _begin_status_motion(center: Vector2, zoom: float) -> void:
	var start := _status_appearance()
	var placements := _status_placements.duplicate(true)
	var snapshot := _status_layout_snapshot.duplicate(true)
	var from_mapping := _status_navigation_transform()
	var to_mapping := _status_transform(center, zoom)
	# Measure the destination once, before any animation sample. Restore the
	# displayed geometry below, and commit remembered placement only on arrival.
	_layout_status_strips(to_mapping, true)
	var end := _status_appearance()
	_status_motion = {"items": {}, "alpha": {},
		"placements": _status_placements.duplicate(true), "snapshot": _status_layout_snapshot.duplicate(true)}
	_status_placements = placements
	_status_layout_snapshot = snapshot
	var displayed := _pane_scene.rectangles()
	for key in end:
		if not displayed.has(key): continue
		var owner: Rect2 = displayed[key]
		var to: Dictionary = end[key]
		var from: Dictionary = start.get(key, {"visible": false, "alpha": 0.0})
		if not from.visible and not to.visible: continue
		# Appearing/disappearing strips stay on their chosen edge while fading;
		# their readable size and margin evolve with the navigation zoom.
		if not from.visible or not to.visible:
			var shown: Rect2 = from.rect if from.visible else to.rect
			var mapping := to_mapping if from.visible else from_mapping
			var extent: Vector2 = status_strips[key].size / mapping.get_scale()
			var hidden: Rect2 = Layout._core().status_reanchor(shown, owner, extent, Vector2.ONE * 3.0 / mapping.get_scale())
			if from.visible: to.rect = hidden
			else: from.rect = hidden
		var path: RefCounted = Layout._core().status_motion(owner, from.rect, to.rect)
		if path == null: continue
		_status_motion.items[key] = {"path": path,
			"from_alpha": from.alpha, "to_alpha": to.alpha, "visible": to.visible}
	_animate_status_motion(0.0)


func _animate_status_motion(weight: float) -> void:
	for key in _status_motion.get("items", {}):
		if not status_strips.has(key): continue
		var item: Dictionary = _status_motion.items[key]
		var rect: Rect2 = item.path.sample(weight)
		var strip: Control = status_strips[key]
		strip.position = rect.position
		strip.scale = rect.size / strip.size.max(Vector2.ONE)
		strip.visible = weight < 1.0 or item.visible
		var alpha := lerpf(item.from_alpha, item.to_alpha, weight)
		_status_motion.alpha[key] = alpha
		strip.modulate.a = 0.0 if host.world.tab_fx_t >= 0.0 and not _live_tab_switch() else alpha


func _finish_inspection(main_view: bool) -> void:
	overview_fade = 1.0
	_animate_status_motion(1.0)
	if not _status_motion.is_empty():
		_status_placements = _status_motion.placements
		_status_layout_snapshot = _status_motion.snapshot
	_status_motion = {}
	_inspect_tween = null
	_main_zoom = {}
	var claim := _claim_on_main and main_view
	_claim_on_main = false
	if main_view: show_main(true)
	else: _invalidate_headers()
	# The stretch has reached none: the live workspace shows as it is.
	_end_fit_reflow()
	if claim and not overview: host.session_backend.note_activity(host)


## Transition captures share the sheet coordinates of baked controls. Fixed
## overlays such as the monitor still need the displayed camera's inverse.
func control_canvas_rect(control: Control) -> Rect2:
	if control.get_viewport() == canvas:
		return control.get_global_transform() * Rect2(Vector2.ZERO, control.size)
	var at := canvas_point_at(control.position)
	return Rect2(at, canvas_point_at(control.position + control.size) - at)


func control_screen_rect(control: Control) -> Rect2:
	var rect := Rect2(view_point(control.get_global_transform() * Vector2.ZERO), Vector2.ZERO)
	for corner in [Vector2(control.size.x, 0), control.size, Vector2(0, control.size.y)]:
		rect = rect.expand(view_point(control.get_global_transform() * corner))
	return rect


func title_screen_rect(title: Label) -> Rect2:
	return control_screen_rect(title)


func _compact_header_at(point: Vector2) -> String:
	for index in range(canvas_root.get_child_count() - 1, -1, -1):
		var child := canvas_root.get_child(index)
		if _is_current_pane(child) and pane_titles.has(child.key):
			var title: Label = pane_titles[child.key]
			if title.visible and title_screen_rect(title).has_point(point):
				# A readable title can overlap an action after projection. Buttons
				# win on press as well as hover; never turn their click into a drag.
				if not child.header.action_at(canvas_point_at(point)).is_empty(): return ""
				return child.key
	return ""


static func spans_main_area(rect: Rect2, area: Rect2) -> bool:
	if not area.grow(1.0).encloses(rect):
		return false
	return (
		(absf(rect.position.x - area.position.x) <= 1.0 and absf(rect.end.x - area.end.x) <= 1.0)
		or (absf(rect.position.y - area.position.y) <= 1.0 and absf(rect.end.y - area.end.y) <= 1.0)
	)


func toggle_fit_pane(key: String) -> void:
	if not pane_rects.has(key):
		return
	host.focus_pane(key)
	_toggle_fit_frame(key, pane_rects[key], _inspection_target(key), _inspection_target(key, 0.3))


func _toggle_fit_frame(key: String, rect: Rect2, target: Dictionary, fallback: Dictionary = {}) -> void:
	var tab: int = host.workspace_layout.active
	var previous := _fit_return
	# Programmatic navigation may replace a settled view without using the
	# gesture helpers. Retain endpoints only while animating or at that endpoint.
	if not previous.is_empty() and not (_inspect_tween != null and _inspect_tween.is_running()):
		var endpoint: Dictionary = previous.target
		if navigation_center.distance_to(endpoint.center) > 0.01 or absf(navigation_zoom - endpoint.zoom) > 0.0001:
			previous = {}
	_cancel_main_magnet()
	var was_main := not overview
	_take_over_adaptive_navigation()
	_begin_navigation()
	_zoomed_by_user()
	_fit_return = { }
	if (
			previous.get("key", "") == key and previous.get("tab", -1) == tab \
				and previous.get("rect") == rect
		and previous.get("size") == size
	):
		# Swap intended endpoints, never the currently displayed tween sample.
		# Keep both ends even while returning so repeated presses only reverse.
		var destination := {"center": previous.center, "zoom": previous.zoom, "main": previous.main}
		var return_view: Dictionary = previous.target
		previous.center = return_view.center
		previous.zoom = return_view.zoom
		previous.main = return_view.main
		previous.target = destination
		_fit_return = previous
		_animate_fit(destination.center, destination.zoom, destination.main)
		return
	previous = {
		"key": key,
		"tab": tab,
		"rect": rect,
		"size": size,
		"center": navigation_center,
		"zoom": navigation_zoom,
		"main": was_main,
	}
	# A fresh session may already be fitted. Give its first toggle a useful
	# return view instead of animating from Main View back to Main View.
	if (
		not fallback.is_empty() and navigation_center.distance_to(target.center) < 1.0
		and absf(navigation_zoom - target.zoom) < 0.001
	):
		target = fallback
	previous.target = target
	_fit_return = previous
	_animate_fit(target.center, target.zoom, target.main)


## Godot's fit animation. Landing on Main View with a new Main View for this
## window (it claims one there) first holds the frame on screen, as Cmd+B
## does: no half-reflowed frame ever shows.
func _animate_fit(target_center: Vector2, target_zoom: float, main_view: bool) -> void:
	var backend: RefCounted = host.session_backend
	var shown := _world_page_and_lens() if main_view and _world_reads_page() else {}
	# Main View takes the area docks left after a toggle while navigated.
	if main_view: _camera_docks.release_layout()
	if main_view and backend != null and backend.has_method("main_refit_needed") and backend.main_refit_needed(host):
		_hold_fit_reflow()
		return
	_world_before_main = shown
	_animate_inspection(target_center, target_zoom, main_view)
	_world_before_main = {}


## Captures the frame on screen, claims Main View's new area, and animates
## once the server's `layout_applied` for the claim is in.
func _hold_fit_reflow() -> void:
	_end_fit_reflow()
	const FitReflow := preload("res://scenes/FitReflowTransition.gd")
	const Layers := preload("res://scenes/WorkspaceLayers.gd")
	var anchor := _fit_anchor()
	var layer: CanvasLayer = Layers.for_window(get_window()).create_layer(Layers.Order.WORKSPACE_HOLD)
	var transition: Control = FitReflow.new()
	layer.add_child(transition)
	_fit_reflow = transition
	transition.captured.connect(_claim_fit_area)
	transition.resumed.connect(_animate_reflowed_fit.bind(transition, anchor))
	transition.begin(self, _workspace_bounds())


## What a fit's reflow keeps in place, as the frame on screen shows it: the
## focused pane's top-left (`key`), and Main View's centre for when that pane
## is gone after the reflow. `at` in view coordinates; `scale` in screen
## pixels per canvas pixel.
func _fit_anchor() -> Dictionary:
	var key: String = host.pane_focus
	var center := content_rect().get_center()
	var anchor := {"key": key if pane_rects.has(key) else "", "area_at": view_point(center), "area_scale": _drawn_scale(center)}
	if not anchor.key.is_empty():
		# Where the pane shows: mid-slide, its tile's shown corner.
		var corner: Vector2 = shown_rect(key).position
		anchor.at = view_point(corner)
		anchor.scale = _drawn_scale(corner)
	return anchor


## Screen pixels per canvas pixel where the camera draws canvas `point`.
func _drawn_scale(point: Vector2) -> float:
	return (view_point(point + Vector2(100, 0)) - view_point(point)).length() / 100.0


## Claims need Main View; the camera stays where it is until the reflow.
func _claim_fit_area() -> void:
	var was_overview := overview
	overview = false
	host.session_backend.claim_area(host)
	overview = was_overview


## The reflow is in: start the camera with the anchor (the focused pane's
## top-left) where the held frame shows it, at the same scale, and animate to
## Main View. The held frame fades out over it (FitReflowTransition).
func _animate_reflowed_fit(transition: Control, anchor: Dictionary) -> void:
	if transition != _fit_reflow: return
	var area := content_rect()
	var main := main_frame()
	var pane: bool = pane_rects.has(anchor.key)
	var point: Vector2 = shown_rect(anchor.key).position if pane else area.get_center()
	var at: Vector2 = anchor.at if pane else anchor.area_at
	var scale: float = anchor.scale if pane else anchor.area_scale
	_place_camera_on(point, at, scale)
	transition.anchor = point
	transition.anchor_key = anchor.key if pane else ""
	transition.captured_point = get_global_rect().position + at
	transition.captured_scale = scale
	transition.sample(0.0)
	# The toggle's Main endpoint is the reflowed one.
	var target: Dictionary = _fit_return.get("target", {})
	if target.get("main", false):
		target.center = main.center
		target.zoom = main.zoom
		if _fit_return.get("key", "") == "@main": _fit_return.rect = area
		elif pane_rects.has(_fit_return.get("key", "")): _fit_return.rect = pane_rects[_fit_return.key]
	_animate_inspection(main.center, main.zoom, true)


## Moves the camera so it draws canvas `point` at `at` (view coordinates),
## `scale` screen pixels per canvas pixel. A 3D world's projection needs a
## few rounds.
func _place_camera_on(point: Vector2, at: Vector2, scale: float) -> void:
	if not (scale > 0.0) or not at.is_finite(): return
	for i in 3:
		var actual := _drawn_scale(point)
		if actual > 0.0 and is_finite(actual): navigation_zoom *= scale / actual
		_apply_navigation()
		actual = _drawn_scale(point)
		if actual > 0.0 and is_finite(actual): navigation_center += (view_point(point) - at) / actual
		_apply_navigation()


func _end_fit_reflow() -> void:
	if is_instance_valid(_fit_reflow):
		_fit_reflow._generation += 1
		_fit_reflow.set_process(false)
		_fit_reflow.hide()
		_fit_reflow.get_parent().queue_free()
	_fit_reflow = null


## The workspace below the tab bar, in global coordinates.
func _workspace_bounds() -> Rect2:
	var rect := get_global_rect()
	var top := rect.position.y
	for chrome in [tab_bar, toolbar]:
		if chrome != null and chrome.is_visible_in_tree(): top = maxf(top, chrome.get_global_rect().end.y)
	return Rect2(rect.position.x, top, rect.size.x, maxf(rect.end.y - top, 1.0))


## Keyboard focus can reach every shown pane, including outside Main View.
## At Main View's zoom, panes inside its bounds always use the exact Main frame.
## Other zoom levels retain the cursor/visibility-based reveal policy.
## `instant` frames the pane without animating, for a session arrival whose
## flight should land directly on it.
func reveal_navigation_target(key: String, instant := false) -> void:
	if not pane_rects.has(key): return
	# A second focus change supersedes an unfinished reveal, even if its new
	# target is already readable at the current animation sample.
	_cancel_inspect()
	var main := main_frame()
	# A held camera's Main View, in layout coordinates: its content's fit.
	if main.has("sheet_scale"): main = main.slid
	# Use deliberate navigation zoom, not transient typing magnification. Main
	# framing depends on current geometry/zoom, never how the camera got here.
	var stable := {"center": navigation_center, "zoom": navigation_zoom} if overview else main
	if is_equal_approx(float(stable.zoom), float(main.zoom)) and content_rect().grow(1.0).encloses(pane_rects[key]):
		if not overview: return # Already Main; leave typing effects alone.
		_fit_return = {}
		_cancel_main_magnet()
		if instant: _jump_inspection(main.center, main.zoom, true)
		else: _animate_inspection(main.center, main.zoom, true)
		return
	var center := canvas_point_at(size * 0.5)
	# The world's zoom in layout pixels (see drawn_sheet_scale).
	var zoom: float = maxf((host.world._navigation_camera_zoom() if uses_navigation_camera() else host.world.fx_cam_zoom * host.world.gesture_zoom) * drawn_sheet_scale() if host.world != null else 1.0, 0.01)
	# Work in layout pixels, independent of transient tilt and pane animation.
	var viewport: Rect2 = workspace_region().canvas_rect(center, zoom)
	var cursor := Rect2()
	if host.is_terminal_pane(key):
		var pair: Dictionary = host.sessions.get(PaneAddress.id(key), {})
		if not pair.is_empty() and pair.term.get_cursor_cell().x >= 0:
			var term: Control = pair.term
			var scale_value := terminal_scale(key)
			var cell_size: Vector2 = term.get_cell_size() * scale_value
			var anchor: Vector2 = terminal_origin(key) + (term.position + term.get_cursor_anchor_local()) * scale_value
			# The terminal exposes the IME anchor at the cell's bottom-left.
			cursor = Rect2(anchor - Vector2(0, cell_size.y), cell_size)
	var delta: Vector2 = Layout._core().navigation_reveal(viewport, pane_rects[key], cursor, 24.0 / zoom)
	if delta.is_zero_approx(): return
	# Temporary typing magnification must not become the saved navigation zoom.
	# Test the displayed frame above, but aim using the user's stable view.
	var stable_zoom: float = maxf(stable.zoom, 0.01)
	var stable_viewport: Rect2 = workspace_region().canvas_rect(stable.center, stable_zoom)
	delta = Layout._core().navigation_reveal(stable_viewport, pane_rects[key], cursor, 24.0 / stable_zoom)
	if delta.is_zero_approx(): return
	_fit_return = {}
	_cancel_main_magnet()
	navigation_center = stable.center
	navigation_zoom = stable_zoom
	_leave_main(stable_zoom)
	if instant: _jump_inspection(navigation_center + delta, navigation_zoom, false)
	else: _animate_inspection(navigation_center + delta, navigation_zoom, false)


func inspect_pane(key: String) -> void:
	_fit_return = { }
	_cancel_main_magnet()
	if not pane_rects.has(key):
		return
	host.focus_pane(key)
	_take_over_adaptive_navigation()
	_begin_navigation()
	_zoomed_by_user()
	var target := _inspection_target(key)
	_animate_inspection(target.center, target.zoom, target.main)


## Closing selects a neighbor; it is neither a fit command nor typing input.
## Leave the user's pointer where it is when focus and camera change.
func pan_after_close(key: String, origin: Dictionary) -> void:
	if not pane_rects.has(key):
		return
	_fit_return = { }
	_cancel_main_magnet()
	# Staying inside Main View must keep its camera, including an ongoing typing
	# zoom.
	#
	# Starting navigation here would save that temporary zoom/pan as the base for
	# every later animation instead of returning to the main framing.
	if not origin.overview and content_rect().grow(1.0).encloses(pane_rects[key]):
		overview = false
		_show_main_frame(main_frame())
		_apply_navigation()
		return
	if origin.overview:
		# Closing keeps the excursion's kind: a pan-only one may still return.
		overview = true
		navigation_center = origin.center
		navigation_zoom = origin.zoom
	else:
		_begin_navigation()
	# From the view the close left, frame the survivor exactly as keyboard
	# focus does: the smallest pan that shows it and its cursor inside the
	# visible region, clear of side panels.
	reveal_navigation_target(key)


static func fit_frame(rect: Rect2, visible: Rect2, viewport_size: Vector2, coverage: float) -> Dictionary:
	var region := preload("res://scenes/WorkspaceRegion.gd").new()
	region.configure(viewport_size, Vector4(visible.position.x, visible.position.y,
		viewport_size.x - visible.end.x, viewport_size.y - visible.end.y))
	return region.fit(rect, coverage)

## Main View: the camera centre and zoom. `content` and `region` (the top-left
## corners of the content and of the area the docks leave) let a slide that
## starts or reverses later continue from this frame.
func main_frame() -> Dictionary:
	if _main_zoom.get("follows", false): return _main_zoom_goal()
	return _main_frame_for(content_rect())

## main_frame() for Main View's area `area`.
func _main_frame_for(area: Rect2) -> Dictionary:
	var slid := _slid_main_frame(area)
	if _camera_held():
		# Another owner's fixed area with the camera held: the content takes
		# Main View's fit to the docks' area, at rest and mid-slide, even
		# where that fit rests unscaled at the window centre.
		var held := Vector3(_camera_hold.center.x, _camera_hold.center.y, _camera_hold.zoom)
		var content: Vector3 = Layout._core().held_camera_content(held, Vector3(slid.center.x, slid.center.y, slid.zoom))
		return {"center": _camera_hold.center, "zoom": _camera_hold.zoom, "content": slid.content, "region": slid.region,
				"slid": slid, "sheet_offset": Vector2(content.x, content.y), "sheet_scale": content.z}
	if _local_slide_shift(slid) == null: return slid
	# A local layout keeps its camera (scenery, glass, typing framing) at
	# rest: the tiles' edges follow the docks instead; see tile_slide.
	return {"center": slid.rest_center, "zoom": slid.rest_zoom, "content": slid.content, "region": slid.region,
			"slid": slid, "tile_slide": true}

## Main View of `area` with the docks' slide in the camera.
func _slid_main_frame(area: Rect2) -> Dictionary:
	var region := workspace_region()
	var rest: Dictionary = region.fit(area)
	var origin: Vector2 = region.rect().position
	rest.content = area.position
	rest.region = origin
	if _slide_insets == null or _slide_from.is_empty(): return rest
	# Cmd+B and sidebar folds: the content's corner rides the docks' moving
	# edges. See motion::dock_slide_framing.
	var visual: Vector4 = _slide_insets
	var corner := _slide_corner(visual)
	var core: RefCounted = Layout._core()
	var framed: Vector3 = core.dock_slide_framing(_slide_from.placement,
			Vector3(rest.center.x, rest.center.y, rest.zoom), area.position, region.viewport_size, origin,
			corner, core.dock_slide_progress(_slide_from.visual, dock_insets, visual))
	return {"center": Vector2(framed.x, framed.y), "zoom": framed.z, "content": area.position, "region": corner,
			"rest_center": rest.center, "rest_zoom": rest.zoom}

## While the docks slide over a workspace that rests unscaled at the window
## centre (a local layout), the translation the camera framing would add to
## Main View, in sheet pixels; null otherwise.
func _local_slide_shift(main: Dictionary) -> Variant:
	if overview and not _main_zoom.get("follows", false): return null
	if _slide_insets == null or not main.has("rest_center"): return null
	if not _rests_locally(main.rest_center, float(main.rest_zoom)): return null
	if not is_equal_approx(float(main.zoom), float(main.rest_zoom)): return null
	return Vector2(main.center) - Vector2(main.rest_center)

## Whether Main View at rest shows the sheet unscaled at the window centre.
func _rests_locally(center: Vector2, zoom: float) -> bool:
	return absf(zoom - 1.0) <= .0001 and center.distance_to(size * .5) <= .01

## Main View's tiles as shown while the docks slide over a local layout
## (Cmd+B, sidebar folds): a TileSlidePath (WorkspaceLayoutCore.tile_slide)
## from the laid-out pane_rects into the docks' moving area; null otherwise.
## The camera stays at rest meanwhile. Panes, the Main boundary and the graph
## overlay (AgentGraphOverlay.set_tile_slide) show through it; a dragged pane
## stays under the pointer. shown_rect() gives a pane's rect as shown.
var tile_slide: RefCounted = null
var _shown_rects := {}
var _tile_slide_area := Rect2()
## _shown_area() as the last refresh left it. A slide starts where it is
## drawn (_slide_start).
var _last_shown_area := Rect2()
## What _update_tile_slide() last mapped: [area, current, tiled, floating,
## dragged pane], or empty.
var _tile_slide_inputs: Array = []
## Panes this refresh lands from a slide: their bodies take the new size
## when their containers sort, after this refresh.
var _landed_tiles: Array = []
## Every pane this refresh lands from a slide, held grids included: their
## columns sort again at the landed size (WorkspacePane.settle_layout()).
var _settling_tiles: Array = []

## A pane's rect as shown (sheet pixels): its layout rect except mid-slide.
func shown_rect(key: String) -> Rect2:
	return _shown_rects.get(key, pane_rects.get(key, Rect2()))

## Whether this window's area claims wait for the docks to land: Main View's
## tiles slide with them, and the landing refresh claims once. A freeze left
## by navigating mid-slide holds the tiles, not the claims.
func holds_area_claim() -> bool:
	return tile_slide != null and _slide_insets != null

## Terminals a sliding Main View shows at their grid from the slide's start:
## key -> grid (TerminalViewportUpdates.hold_grid). A PTY resize answered
## mid-slide (an area claim still open when the slide began) waits there,
## its last frame shown, until the area settles after landing.
var _grid_hold := preload("res://scenes/SlideGridHold.gd").new()

## The sliding terminals' grids now: key -> grid, for `keys`.
func _terminal_grids(keys: Array) -> Dictionary:
	var grids := {}
	for key in keys:
		var id := PaneAddress.id(key)
		if host.is_terminal_pane(key) and host.sessions.has(id): grids[key] = host.sessions[id].term.get_grid_size()
	return grids


## Their resize counts now (`_handed_over`): key -> int.
func _terminal_resizes(keys: Array) -> Dictionary:
	var counts := {}
	for key in keys:
		var term: Object = host.sessions[PaneAddress.id(key)].term
		if term.has_method("get_resize_count"): counts[key] = term.get_resize_count()
	return counts

func _hold_slide_grids() -> void:
	if not is_instance_valid(host) or not is_inside_tree(): return
	if holds_area_claim():
		var grids := _terminal_grids(_shown_rects.keys())
		for key in _grid_hold.slide(grids, _terminal_resizes(grids.keys())):
			ViewportUpdates.hold_grid(host.sessions[PaneAddress.id(key)].vp, _grid_hold.grids[key])
		return
	if _grid_hold.grids.is_empty(): return
	# Landed (or frozen): each keeps its last frame until the area settles;
	# the first landing refresh fixes the deadline.
	var landing := _grid_hold.deadline == 0
	_show_slide_grids(_grid_hold.land(_terminal_grids(_grid_hold.grids.keys()), Time.get_ticks_msec()), false)
	if _grid_hold.grids.is_empty(): return
	# They still ask the owner for their laid-out grid now (as a landing
	# resize would), so the area can settle; only their display waits.
	if landing and not overview:
		for key in _grid_hold.grids: _request_held_grid.call_deferred(key)
	if not get_tree().process_frame.is_connected(_poll_slide_grids):
		get_tree().process_frame.connect(_poll_slide_grids)


func _request_held_grid(key: String) -> void:
	if is_instance_valid(host) and _grid_hold.holds(key) and host.is_terminal_pane(key):
		host.session_backend.sync_pane_grid(host, key)


## `keys` show their terminals' current frames again; `resize`: at their
## laid-out size, now that they no longer slide.
func _show_slide_grids(keys: Array, resize := true) -> void:
	for key in keys:
		var id := PaneAddress.id(key)
		if host.sessions.has(id): ViewportUpdates.release_grid(host.sessions[id].vp)
		if resize and panes.has(key): panes[key]._resize_terminal_preview()


## A resized grid shows once the area settles (no open claim, every grid at
## the owner's size), at its laid-out size: one reflow after landing. Without
## a connection nothing will settle it.
func _poll_slide_grids() -> void:
	var done := not is_instance_valid(host) or holds_area_claim() or _grid_hold.grids.is_empty()
	if not done:
		var backend: Object = host.session_backend
		var connection: Variant = backend.get("connection") if "connection" in backend else null
		var lost: bool = connection != null and "connected" in connection and not connection.connected
		# Without a connection no frame will come: show what there is.
		_show_slide_grids(_grid_hold.release_all() if lost else _grid_hold.poll(backend.transition_layout_ready(host), Time.get_ticks_msec(), _handed_over))
		done = _grid_hold.grids.is_empty()
	if done and get_tree().process_frame.is_connected(_poll_slide_grids):
		get_tree().process_frame.disconnect(_poll_slide_grids)


## Whether a terminal still shows its frame from before a mid-slide resize
## (until the area settles after landing, or the fallback).
func holding_slide_grids() -> bool:
	return not _grid_hold.grids.is_empty()


## Whether `key`'s terminal, in a settled area, can show now: its grid is the
## one it is held at (the landing left it alone; the owner's resizes came
## before its answer), or it shows the size it resized to since it had
## `resizes` resizes: a shell's reflow, or a full-screen program's own repaint
## (a resize alone shows its old screen reflowed, colour lost).
func _handed_over(key: String, resizes: int) -> bool:
	var id := PaneAddress.id(key)
	if not host.sessions.has(id): return true
	if ViewportUpdates.shows_held_grid(host.sessions[id].vp): return true
	var term: Object = host.sessions[id].term
	return not term.has_method("drawn_at_new_size") or term.drawn_at_new_size(resizes)


## Input on a held terminal shows it at once: typing must see its echo.
func show_slide_grids() -> void:
	if not holds_area_claim() and not _grid_hold.grids.is_empty(): _show_slide_grids(_grid_hold.release_all())


## Whether `key` shows through tile_slide: its terminal keeps its grid.
func sliding_tile(key: String) -> bool:
	if _grid_hold.holds(key): return true
	return _shown_rects.has(key)

## Main View's area as shown: the docks' moving area mid-slide.
func _shown_area() -> Rect2:
	return _tile_slide_area if tile_slide != null else content_rect()

## Maps this refresh's pane_rects into the area the docks' drawn edges leave.
##
## The area moves from where the tiles showed when the slide started or
## turned (_slide_from.area) to where Main View lands, as far as the docks
## have gone: a slide that starts after a return to Main View, or reverses,
## continues from the frame on screen. Navigated mid-slide, the tiles stay
## where they show until Main View returns.
func _update_tile_slide(sliding: bool) -> void:
	var was := _shown_rects
	var current: Variant = null
	if sliding and _slide_insets != null and _slide_from.has("area"):
		var start: Rect2 = _slide_from.area
		var end := _landing_content_rect() if overview else content_rect()
		var progress := clampf(Layout._core().dock_slide_progress(_slide_from.visual, dock_insets, _slide_insets), 0.0, 1.0)
		# Drawn there whatever sheet offset is left: a 3D Zoom To Main's
		# offset until its next step drops it.
		current = Rect2(start.position.lerp(end.position, progress) - drawn_sheet_offset(), start.size.lerp(end.size, progress))
		# A Zoom To Main following the docks keeps the slide's last frame
		# until it lands (_main_zoom_goal).
		if overview and _main_zoom.get("follows", false): _main_zoom.tiles_slid = true
	elif sliding and overview and _main_zoom.get("tiles_slid", false):
		var landing := _landing_content_rect()
		current = Rect2(landing.position - drawn_sheet_offset(), landing.size)
	elif overview and not _main_zoom.get("follows", false) and tile_slide != null:
		current = _tile_slide_area
	var area := content_rect()
	var tiled := {}
	var floating := {}
	if current != null:
		for key in pane_rects:
			if key == moving: continue
			if key in _main_tiles: tiled[key] = pane_rects[key]
			else: floating[key] = pane_rects[key]
	# The same map (a freeze, a refresh between slide frames) keeps the
	# overlay's mapped wires and ports.
	var inputs: Array = [area, current, tiled, floating, moving] if current != null else []
	if inputs.is_empty() or inputs != _tile_slide_inputs:
		var slid := tile_slide != null
		_tile_slide_inputs = inputs
		tile_slide = null
		_shown_rects = {}
		if current != null:
			var slide: RefCounted = Layout._core().tile_slide(area, current, tiled)
			if not slide.is_identity():
				tile_slide = slide
				_tile_slide_area = current
				_shown_rects = slide.rects(tiled, floating)
		# Floating panes only move with the area; a dragged pane stays under
		# the pointer. refresh() syncs the graph next, placing the ports once.
		agent_links.set_tile_slide(tile_slide, floating.keys(), [moving] if not moving.is_empty() else [], false)
		# A drag's target and outline follow the tiles under a still pointer.
		if (slid or tile_slide != null) and not _preview_args.is_empty():
			preview_window_move.callv(_preview_args)
	_hold_slide_grids()
	_landed_tiles = was.keys().filter(func(key): return not _shown_rects.has(key) and not _grid_hold.holds(key))
	_settling_tiles = was.keys().filter(func(key): return not _shown_rects.has(key))
	_last_shown_area = _shown_area()

## Whether the world moves the sheet's content (3D) rather than its camera
## (Flat 2D) for a Zoom To Main that lands on an area the panes do not hold
## yet; see _main_zoom_goal.
func _world_slides_sheet() -> bool:
	return is_instance_valid(host) and is_instance_valid(host.world) \
			and host.world.has_method("slides_sheet_content") and host.world.slides_sheet_content()

## Shows `target` (a main_frame()) as Main View: the camera, the frame a
## later slide continues from, and the sheet offset.
func _show_main_frame(target: Dictionary) -> void:
	_carried = {}
	_world_hold = {}
	navigation_center = target.center
	navigation_zoom = target.zoom
	_shown_main = target.get("slid", target)
	sheet_offset = target.get("sheet_offset", Vector2.ZERO)
	sheet_scale = target.get("sheet_scale", 1.0)

## Intentional framing, not temporary typing effects or camera drift. Main's
## outline disappears only when both navigation pan and zoom match its fit.
func main_boundary_visible() -> bool:
	if not overview: return false
	var main := main_frame()
	var area := content_rect()
	var projected := Rect2((area.position - navigation_center) * navigation_zoom + size * .5, area.size * navigation_zoom)
	var fitted := Rect2((area.position - Vector2(main.center)) * float(main.zoom) + size * .5, area.size * float(main.zoom))
	return Layout._core().main_boundary_visible(projected, fitted)


func uses_navigation_camera() -> bool:
	if overview or _world_settle_applies(): return true
	var target := main_frame()
	return absf(float(target.zoom) - 1.0) > 0.0001 or Vector2(target.center).distance_to(size * 0.5) > 0.01

func _inspection_target(key: String, coverage := 0.9) -> Dictionary:
	var rect: Rect2 = pane_rects[key]
	var main_area := content_rect()
	var visible := viewport_content_rect()
	var tree: Dictionary = host.workspace_layout.tab(host.workspace_layout.containing(key)).get("tree", {})
	var bounds := Layout.tiling_area(tree, main_area) if tree.get("tiling", false) else main_area
	var main_view := coverage == 0.9 and spans_main_area(rect, bounds)
	var target := fit_frame(main_area if main_view else rect, visible, size, 1.0 if main_view else coverage)
	target.main = main_view
	return target


func _jump_inspection(target_center: Vector2, target_zoom: float, main_view: bool) -> void:
	navigation_center = target_center
	navigation_zoom = target_zoom
	_apply_navigation()
	_finish_inspection(main_view)


func _animate_inspection(target_center: Vector2, target_zoom: float, main_view: bool) -> void:
	var start_center := navigation_center
	var start_zoom := navigation_zoom
	var from_alpha := boundary.modulate.a if boundary.visible else 0.0
	var to_alpha := 0.0 if main_view else 1.0
	overview_fade = from_alpha
	var from_ports: float = agent_links.port_opacity if is_instance_valid(agent_links) else from_alpha
	_begin_status_motion(target_center, target_zoom)
	if main_view: _begin_main_zoom(start_center, start_zoom, target_center, target_zoom)
	else: _main_zoom = {}
	_inspect_tween = create_tween()
	_inspect_clock_from = -1.0
	set_process(true)
	# The curve and fades are shared with GPUI (scene-core `inspection`).
	_inspect_tween.tween_method(
		func(progress: float):
			var weight: float = _inspection.weight(progress)
			# Animated navigation changes the same crop as a pinch. Keep its
			# render targets until the camera settles instead of reallocating
			# the canvas and terminal textures at every tween sample.
			begin_navigation_render()
			var camera: Vector3
			if _main_zoom.is_empty():
				camera = _inspection.sample(start_center, start_zoom, target_center, target_zoom, progress)
			elif _main_zoom.has("carried"):
				camera = _carried_zoom_sample(progress, weight)
			else:
				var goal := _main_zoom_goal()
				camera = _inspection.sample(_main_zoom.start_center, _main_zoom.start_zoom, goal.center, goal.zoom, progress)
				sheet_offset = goal.get("sheet_offset", Vector2.ZERO)
				_main_zoom.weight = weight
				# The page blends too (sheet_page_region): refit the sheet to it
				# before the camera frames it.
				if _main_zoom.has("world_from") and is_instance_valid(host.world) and host.world.has_method("sync_sheet_window"):
					host.world.sync_sheet_window()
			navigation_center = Vector2(camera.x, camera.y)
			navigation_zoom = camera.z
			overview_fade = _inspection.fade(from_alpha, to_alpha, progress)
			agent_links.port_opacity = _inspection.fade(from_ports, to_alpha, progress)
			_apply_navigation()
			if is_instance_valid(_fit_reflow): _fit_reflow.sample(weight)
			_animate_status_motion(weight),
		0.0,
		1.0,
		_inspection.seconds(),
	)
	_inspect_tween.finished.connect(_finish_inspection.bind(main_view))


func _bind_projection_world() -> void:
	if _projection_world == host.world:
		return
	_disconnect_projection_world()
	_projection_world = host.world
	if is_instance_valid(_projection_world):
		if _projection_world.has_signal("workspace_projection_changed"):
			_projection_world.workspace_projection_changed.connect(_projection_changed)
		if _projection_world.has_signal("workspace_typed"):
			_projection_world.workspace_typed.connect(_typing_started)
	_projection_changed()


func _disconnect_projection_world() -> void:
	if is_instance_valid(_projection_world):
		if _projection_world.has_signal("workspace_projection_changed"):
			_projection_world.workspace_projection_changed.disconnect(_projection_changed)
		if _projection_world.has_signal("workspace_typed"):
			_projection_world.workspace_typed.disconnect(_typing_started)
	_projection_world = null
	_typing_timer.stop()
	physics_typing = false
	_typing_tab = -1
	# A replacement world frees the canvas and all its panes before this
	# view exits. Only a live canvas needs its zoom and blur reset.
	if is_instance_valid(canvas): _reset_pane_zoom()


## World animation owns projection changes. Coalesce its camera/sheet updates
## with container layout notifications after the final pose for this frame.
func _projection_changed() -> void:
	_projection_serial += 1
	_raster_dirty = true
	_dirty_links(&"camera")
	_invalidate_headers(true)


## `camera`: the displayed projection moved. Layout that re-invalidates during a
## flush waits for the next frame. A camera move after this frame's flush (wheel
## easing runs in _process) flushes once more before the draw, so graph ports,
## titles and status strips stay on their panes instead of trailing a frame.
func _invalidate_headers(camera := false) -> void:
	_headers_dirty = true
	if not is_inside_tree():
		return
	var frame := Engine.get_process_frames()
	var reflush := camera and _last_presentation_frame == frame and _camera_reflush_frame != frame
	var waiting := get_tree().process_frame.is_connected(_flush_presentation_updates)
	if _presentation_pending and not (reflush and waiting):
		return
	if waiting: get_tree().process_frame.disconnect(_flush_presentation_updates)
	_presentation_pending = true
	if _last_presentation_frame == frame and not reflush:
		get_tree().process_frame.connect(_flush_presentation_updates, CONNECT_ONE_SHOT)
	else:
		if reflush: _camera_reflush_frame = frame
		_flush_presentation_updates.call_deferred()


func _presentation_paused_for_transition() -> bool:
	return is_instance_valid(host) and is_instance_valid(host.world) and host.world.tab_fx_t >= 0.0


## refresh() syncs the graph at once, after its camera and canvas mapping, so
## picking and this frame's draw see the new layout. The flush that mapping
## queued has nothing left to sync unless the camera moves again. Deferring
## this to the flush left Flat 2D ports a frame behind during a dock slide.
## While a zoom or a held fit frame syncs at the draw (_links_sync_at_draw),
## it joins that frame's draw flush instead, still before the draw.
func _sync_links_after_refresh() -> void:
	if _links_after_refit or _links_for_shared_move:
		_links_dirty = true
		_links_left_for_move = _links_for_shared_move
		return
	_links_dirty = false
	_sync_links_from(&"refresh" if _refreshing else &"refit")


func _flush_presentation_updates() -> void:
	_last_presentation_frame = Engine.get_process_frames()
	if not is_inside_tree() or not is_instance_valid(host) or not host.presentation_active:
		_presentation_pending = false
		return
	# Live sheet, headers and graph are hidden during transitions. Skipping
	# per-frame projection flushes avoids re-syncing hidden graph chrome and
	# dirtying the hidden canvas on every animation frame.
	if _presentation_paused_for_transition():
		_presentation_pending = false
		return
	# A camera that moved this frame (Flat 2D's Cmd+B slide) moves the sheet
	# under a held pane drag after refresh() placed it.
	var notices := _projection_serial
	var passes := _refresh_passes
	_follow_held_drag()
	# Its refresh() rastered this camera after any camera move of its own. The
	# region follows the camera, not the panes: only a later notice needs more.
	if _refresh_passes != passes and _projection_serial == notices: _raster_dirty = false
	if _raster_dirty:
		_raster_dirty = false
		update_raster_region()
	# Panes physics moved sync at this frame's draw (_flush_before_draw): a
	# topology later this frame then syncs them with its own layout. A pane's
	# rect signal can flush earlier, in the same frame.
	if _links_dirty and (_flushing_before_draw or not _links_wait_for_draw()):
		_links_dirty = false
		_sync_links_from(&"flush")
	_headers_dirty = false
	_update_compact_headers()
	_presentation_pending = false
	# Header/container layout can synchronously invalidate the new presentation.
	# Drain it once more instead of losing that update inside the current pass.
	if _headers_dirty or _raster_dirty or (_links_dirty and (_flushing_before_draw or not _links_wait_for_draw())):
		_invalidate_headers()


func _typing_started() -> void:
	# input_activity arrives before the cursor effect, even with a hidden cursor.
	# Release settled effects now. Explicit holds still block the first key.
	host.effect_control.pulse()
	show_slide_grids()
	_typing_tab = host.workspace_layout.active
	_typing_timer.start()
	_return_to_main_for_typing()
	if is_instance_valid(host.world) and host.world.fx_enabled and host.effect_control.allows("pane_zoom") and panes.has(host.pane_focus) and host.world.fx_cfg.typing_settings().pane_zoom > 1.0:
		if _pane_zoom_tab != host.workspace_layout.active: _reset_pane_zoom()
		_pane_zoom_tab = host.workspace_layout.active
		_pane_zoom.pulse(host.pane_focus, float(host.world.fx_cfg.behavior.idle_after))
		raise_window(host.pane_focus)
		set_process(true)
	if not physics_typing:
		physics_typing = true
		wake_pane_physics()


## Typing in a pane inside Main returns a pan-only excursion to Main View.
##
## Result: a focus reveal, a trackpad nudge or a hand pan never leaves the
## window in Overview for good, where it would stop sizing Main. Only an
## excursion that left Main and only panned counts: any wheel, pinch, keyboard
## zoom or fit since then makes it a chosen view. Overview chosen outright
## (the Overview action, pinch, wheel, fit, a restored tab) stays until Fit to
## Main View, even when its zoom happens to equal Main's.
##
## Once back, the window claims Main as the keystroke would have in Main View
## (in Overview the claim was refused), so one keystroke is enough.
func _return_to_main_for_typing() -> void:
	if not pane_rects.has(host.pane_focus): return
	if not _main_nav.should_return_to_main(
		overview, navigation_in_progress(), navigation_zoom, _departure_zoom,
		content_rect(), pane_rects[host.pane_focus],
	):
		return
	var main := main_frame()
	_fit_return = {}
	_cancel_main_magnet()
	_animate_inspection(main.center, main.zoom, true)
	_claim_on_main = true


func _typing_finished() -> void:
	physics_typing = false
	_typing_tab = -1
	wake_pane_physics()


func cancel_pane_zoom() -> void:
	_pane_zoom.cancel()


func cancel_typing_effects() -> void:
	cancel_pane_zoom()
	if is_instance_valid(_typing_timer): _typing_timer.stop()
	_typing_finished()


func _reset_pane_zoom() -> void:
	for key in _pane_zoom.keys():
		if panes.has(key):
			panes[key].scale = Vector2.ONE
			panes[key].pivot_offset = Vector2.ZERO
	_pane_zoom = TypingPaneZoom.new()
	_apply_background_depth()
	_pane_zoom_tab = -1
	set_process(_expansion_started_usec >= 0 or _inspecting())


func toggle_expansion(key: String) -> void:
	var group: Dictionary = host.workspace_layout.tab(host.workspace_layout.active)
	if not group.has("tree") or not Layout._core().toggle_expanded(group.tree, key): return
	host.focus_pane(key)
	refresh()
	if host.session_backend.is_remote: host.session_backend.commit_workspace(host)
	host.ui_changed.emit()


func _sync_expansion(tree: Dictionary) -> void:
	var target := str(tree.get("expanded", ""))
	var tab: int = host.workspace_layout.active
	var old := _expanded_tile
	var changed := target != old or tab != _expanded_tab
	# The depths shown now, before the new sheet and tiles replace them.
	var shown := {old: _background_depth(old), target: _background_depth(target)} if changed else {}
	_main_tiles.clear()
	if tree.get("tiling", false): _main_tiles = Layout.main_keys(tree)
	if not changed: return
	_expansion_started_usec = -1
	_expansion_previous = ""
	_swap_depths = {}
	var key := old if target.is_empty() else target
	var animate := tab == _expanded_tab and key in _main_tiles and panes.has(key) and pane_rects.has(key)
	_expanded_tab = tab
	_expanded_tile = target
	_expansion_key = key if animate else target
	_expansion_fraction = 1.0
	if not animate:
		_expansion_blur = 0.0 if target.is_empty() else 1.0
		return
	_expansion_from = Rect2(panes[key].position, panes[key].size)
	_expansion_start_blur = _expansion_blur
	_expansion_fraction = 0.0
	_expansion_started_usec = Time.get_ticks_usec()
	panes[key].prepare_expansion(pane_rects[key].size)
	if not target.is_empty() and not old.is_empty() and old in _main_tiles and panes.has(old) and pane_rects.has(old):
		_expansion_previous = old
		_previous_from = Rect2(panes[old].position, panes[old].size)
		_swap_depths = {old: shown[old], target: shown[target]}
		panes[old].prepare_expansion(pane_rects[old].size)
	set_process(true)


func _step_expansion(seconds: float) -> void:
	_expansion_fraction = Layout._core().expansion_progress(seconds)
	_expansion_blur = Layout._core().expansion_fade(_expansion_fraction, _expansion_start_blur, not _expanded_tile.is_empty())
	if _expansion_fraction >= 1.0:
		_expansion_started_usec = -1
		_expansion_blur = 0.0 if _expanded_tile.is_empty() else 1.0
		_expansion_fraction = 1.0
	_apply_expansion()
	_sync_links_from(&"expansion")
	_invalidate_headers()
	if _expansion_started_usec < 0: expansion_finished.emit()


func animating_expansion(key: String) -> bool:
	return not key.is_empty() and (key == _expansion_key or key == _expansion_previous) and _expansion_started_usec >= 0


func _background_depth(key: String) -> float:
	if not _expansion_key.is_empty():
		# A moved Expand: the old sheet frosts and the new one clears with their
		# shared edge progress, each from the depth it showed.
		if _swap_depths.has(key):
			return Layout._core().expansion_fade(_expansion_fraction, _swap_depths[key], key == _expansion_previous)
		return _expansion_blur if covered_tile(key) else 0.0
	var sheet := _pane_zoom.raised()
	if sheet.is_empty() or key == sheet or not panes.has(sheet): return 0.0
	return _pane_zoom.weight(sheet)


func covered_tile(key: String) -> bool:
	return not _expansion_key.is_empty() and key != _expansion_key and key in _main_tiles


# Group only covered strips. Keep the mod controls and their layout intact.
func _update_strip_depth(key: String) -> void:
	var strip: Control = status_strips[key]
	var group := strip.get_parent() as CanvasGroup
	var amount := _background_depth(key) if covered_tile(key) or _swap_depths.has(key) else 0.0
	if amount <= 0.0:
		if group != null:
			strip.reparent(canvas_root, false)
			group.queue_free()
		strip.mouse_behavior_recursive = Control.MOUSE_BEHAVIOR_INHERITED
		return
	if group == null:
		group = CanvasGroup.new()
		group.fit_margin = 3.0
		group.material = ShaderMaterial.new()
		group.material.shader = preload("res://scenes/strip_depth.gdshader")
		canvas_root.add_child(group)
		strip.reparent(group, false)
	strip.mouse_behavior_recursive = Control.MOUSE_BEHAVIOR_DISABLED if covered_tile(key) else Control.MOUSE_BEHAVIOR_INHERITED
	group.material.set_shader_parameter("amount", amount)


func _apply_background_depth() -> void:
	for key in status_strips: _update_strip_depth(key)
	for key in pane_rects:
		var pane = panes[key]
		var covered := covered_tile(key)
		# The new sheet of a moved Expand clears from under the old one. It keeps
		# the covered glass and dimming until its depth reaches zero.
		var clearing := key == _expansion_key and _swap_depths.has(key)
		var amount := _background_depth(key)
		var cover := Rect2()
		var fronts: Array[String] = [_expansion_key if covered else _pane_zoom.raised()]
		if clearing: fronts = [_expansion_previous]
		# Other tiles stay under both sheets, so their glass never drops between them.
		elif covered and not _expansion_previous.is_empty() and key != _expansion_previous: fronts.append(_expansion_previous)
		var fronted := false
		for front in fronts:
			if amount <= 0.0 or not panes.has(front): continue
			var sheet: Control = panes[front]
			var local: Transform2D = pane.get_transform().affine_inverse() * sheet.get_transform()
			var rect: Rect2 = local * Rect2(Vector2.ZERO, sheet.size)
			cover = cover.merge(rect) if fronted else rect
			fronted = true
		if fronted and not cover.intersects(Rect2(Vector2.ZERO, pane.size)): amount = 0.0
		var glass: Vector2 = Layout._core().pane_glass(amount, covered or clearing) if amount > 0.0 else Vector2(1.0, 0.0)
		pane.set_expansion_blur(glass, covered, cover, covered or clearing)
		if pane_titles.has(key):
			pane_titles[key].set_title_glass(glass, cover)


func _layout_header_width(pane: Control) -> void:
	var row: Vector2 = Layout._core().pane_header_row(pane.size.x, pane.header.scale.x)
	pane.header.position.x = row.x
	pane.header.layout_width(row.y)


func _apply_expansion() -> void:
	# A moved Expand returns the old sheet to its tile on the same edge progress.
	var sheets := {_expansion_key: _expansion_from}
	if not _expansion_previous.is_empty(): sheets[_expansion_previous] = _previous_from
	for key in sheets:
		if not pane_rects.has(key): continue
		var pane = panes[key]
		if not (pane._dragging or pane._resizing):
			var frame: Rect2 = shown_rect(key)
			if _expansion_fraction < 1.0:
				var from: Rect2 = sheets[key]
				frame = Rect2(from.position.lerp(frame.position, _expansion_fraction), from.size.lerp(frame.size, _expansion_fraction))
			pane.position = frame.position
			pane.size = frame.size
			pane.scale = Vector2.ONE
			# The deferred header flush can fall a frame behind the moving left edge.
			# Resize the toolbar now so its right-aligned actions stay under the pointer.
			_layout_header_width(pane)
			if not animating_expansion(key): pane._resize_terminal_preview.call_deferred()
	# Land the old sheet first, then restore sibling input in this same frame.
	if _expansion_started_usec < 0:
		_expansion_key = _expanded_tile
		_expansion_previous = ""
		_swap_depths = {}
	_apply_background_depth()
	if not _expansion_key.is_empty(): raise_window(_expansion_key)


func _apply_pane_zoom(key: String) -> void:
	if not panes.has(key) or not pane_rects.has(key): return
	if key == _expansion_key:
		panes[key].scale = Vector2.ONE
		return
	var amount := 1.0
	var bounds := Rect2()
	if not _pane_zoom.is_empty() and _pane_zoom.weight(key) > 0.0 and is_instance_valid(host.world):
		amount = host.world.fx_cfg.typing_settings().pane_zoom
		bounds = _pane_zoom_bounds(key)
	_pane_zoom.apply(panes[key], key, shown_rect(key), amount, bounds)
	# Render every sample from canonical geometry, never the previous sample.
	# Adding offsets cumulatively sends the pane backwards and leaves it there.
	if not (panes[key]._dragging or panes[key]._resizing):
		panes[key].position = shown_rect(key).position
	if _remote_move_tab == host.workspace_layout.active and not (panes[key]._dragging or panes[key]._resizing):
		panes[key].position += Vector2(_remote_move_offsets.get(key, Vector2.ZERO)) * _remote_move_weight


## A tiled pane grows within the tiling area; others grow about their centre.
func _pane_zoom_bounds(key: String) -> Rect2:
	var tree: Dictionary = host.workspace_layout.tab(host.workspace_layout.active).get("tree", {})
	var item := Layout.find(tree, key)
	if tree.get("tiling", false) and not item.get("stashed", false) and not item.get("graph_floating", false):
		return Layout.tiling_area(tree, content_rect())
	return Rect2()


## The canvas rectangle typing pane zoom draws `key` in once its current
## animation lands; empty while the pane is not magnified.
##
## A full-width tile grows past Main View's edges. Adaptive framing must
## contain that footprint, and must aim at the landing size rather than chase
## the animation.
func typing_zoom_rect(key: String) -> Rect2:
	if _pane_zoom.is_empty() or not pane_rects.has(key) or not is_instance_valid(host.world): return Rect2()
	var focused: String = host.pane_focus if host.world.fx_enabled else ""
	return _pane_zoom.landing(key, focused, pane_rects[key], host.world.fx_cfg.typing_settings().pane_zoom, _pane_zoom_bounds(key))


## True while lay_out_then_shared_move() lays out: the move's first frame
## syncs the graph, so the layout's own sync would only be redone.
var _links_for_shared_move := false
## The layout lay_out_then_shared_move() ran left its graph sync to the move.
var _links_left_for_move := false

## Lays out a received topology with `lay_out`, then starts its shared move
## from `previous`: one graph sync, with the move's offsets, or the layout's
## when nothing moves.
func lay_out_then_shared_move(lay_out: Callable, previous: Dictionary) -> void:
	_links_for_shared_move = true
	_links_left_for_move = false
	lay_out.call()
	_links_for_shared_move = false
	animate_shared_move(previous)
	# Nothing moved, so no sync covered the layout's (a sync clears
	# _links_dirty). A pending refit still syncs after itself.
	var left := _links_left_for_move
	_links_left_for_move = false
	if left and _links_dirty and not _links_after_refit:
		_sync_links_from(&"refresh")


## Animate received geometry only. Neither intermediate frames nor camera state
## mutate workspace data or generate network edits.
func animate_shared_move(previous: Dictionary) -> void:
	var current: Dictionary = host.workspace_layout.tab(host.workspace_layout.active)
	if previous.is_empty() or int(previous.get("id", -1)) != int(current.get("id", -2)): return
	var offsets := {}
	for key in pane_rects:
		if panes[key]._dragging or panes[key]._resizing: continue
		var old := Layout.find(previous.get("tree", {}), key)
		var next := Layout.find(current.get("tree", {}), key)
		if old.is_empty() or next.is_empty(): continue
		var delta: Vector2 = old.get("rect", Rect2()).position - next.get("rect", Rect2()).position
		if delta.length_squared() > 0.01: offsets[key] = delta
	var bends := {}
	var before: Dictionary = previous.get("graph_visual", {}).get("reroutes", {})
	var after: Dictionary = current.get("graph_visual", {}).get("reroutes", {})
	for id in before:
		if after.has(id) and before[id].position != after[id].position:
			bends[id] = before[id].position - after[id].position
	if offsets.is_empty() and bends.is_empty(): return
	if _remote_move_tween != null: _remote_move_tween.kill()
	_remote_move_offsets = offsets
	_remote_move_tab = host.workspace_layout.active
	agent_links.tools.remote_offsets = bends
	agent_links.tools.remote_tab = _remote_move_tab
	_remote_move_tween = create_tween().set_trans(Tween.TRANS_CUBIC).set_ease(Tween.EASE_OUT)
	var render := func(weight: float):
		_remote_move_weight = weight
		agent_links.tools.remote_weight = weight
		for key in _remote_move_offsets:
			_apply_pane_zoom(key)
		_sync_links_from(&"remote_move")
		_invalidate_headers()
	render.call(1.0)
	_remote_move_tween.tween_method(render, 1.0, 0.0, 0.15)


func _process(dt: float) -> void:
	var profiled_started := Time.get_ticks_usec()
	_take_held_dock_refresh()
	_pace_inspection(dt)
	if _expansion_started_usec >= 0:
		_step_expansion((profiled_started - _expansion_started_usec) / 1000000.0)
	_process_body(dt)
	preload("res://graffitty/frame_profile.gd").add("WorkspaceView", Time.get_ticks_usec() - profiled_started)


func _process_body(dt: float) -> void:
	_advance_wheel_zoom(dt)
	if not is_instance_valid(host) or _pane_zoom_tab != host.workspace_layout.active:
		_reset_pane_zoom()
		if _main_nav.wheel_active(): set_process(true)
		return
	var world: Node = host.world
	var focused: String = host.pane_focus if is_instance_valid(world) and world.fx_enabled else ""
	var behavior: Dictionary = world.fx_cfg.behavior if is_instance_valid(world) else {}
	var previous_sheet := _pane_zoom.raised()
	var changed := _pane_zoom.advance(dt, focused, float(behavior.get("enter_duration", 0.5)), float(behavior.get("leave_duration", 1.5)))
	for key in changed:
		_apply_pane_zoom(key)
		if panes.has(key): panes[key]._resize_terminal_preview()
	if not changed.is_empty():
		_apply_background_depth()
		_dirty_links(&"pane_zoom")
		_invalidate_headers()
	if not previous_sheet.is_empty() and _pane_zoom.raised().is_empty() and previous_sheet != focused:
		raise_window(focused)
	if _pane_zoom.is_empty() and not _main_nav.wheel_active() and _expansion_started_usec < 0 and not _inspecting(): set_process(false)


## Sets the speed of this frame's fit step (tweens step after every node's
## _process, by this frame's dt) so the tween reaches the clock's time. The
## first step, in the frame the fit began, stays Godot's; the clock counts
## from there. Steady frames step at speed 1, exactly as before.
func _pace_inspection(dt: float) -> void:
	if not _inspecting() or dt <= 0.0: return
	var elapsed := _inspect_tween.get_total_elapsed_time()
	if elapsed <= 0.0: return
	if _inspect_clock_from < 0.0:
		_inspect_clock_from = elapsed
		_inspect_clock_time = 0.0
		_inspect_clock.start(0.0)
	_inspect_clock_time += dt
	var target: float = _inspect_clock_from + _inspect_clock.tick(_inspect_clock_time)
	_inspect_tween.set_speed_scale(maxf(target - elapsed, 0.0) / dt)


func _inspecting() -> bool:
	return _inspect_tween != null and _inspect_tween.is_running()


## Wheel notches ease out like a trackpad pinch instead of jumping: each notch
## adds to a pending zoom, spent exponentially toward the pointer it turned at.
func wheel_zoom(notches: float, at: Vector2) -> void:
	# Navigated, the notch stops where the detent snaps (_magnetize_navigation).
	var main_zoom := float(_detent_landing().main.zoom if overview else main_frame().zoom)
	_main_nav.queue_wheel_zoom(notches, at, navigation_zoom, main_zoom)
	# The first frame's share lands at once, so a notch responds without delay.
	_advance_wheel_zoom(1.0 / 60.0)
	set_process(true)


func _cancel_wheel_zoom() -> void:
	_main_nav.cancel_wheel_zoom()


func _advance_wheel_zoom(dt: float) -> void:
	if not _main_nav.wheel_active(): return
	if (
		not is_instance_valid(host) or not moving.is_empty() or not tile_resize.is_empty()
		or not host.application.drag.is_empty()
		or (host.world != null and (host.world.fly_dur > 0.0 or host.world.tab_fx_t >= 0.0))
	):
		_main_nav.cancel_wheel_zoom()
		return
	var step: Dictionary = _main_nav.advance_wheel_zoom(dt)
	# The detent applies once, where the notch lands.
	_zoom_about(float(step.factor), Vector2(step.anchor), bool(step.settled))


func _chromium_owners() -> Dictionary:
	var owners := { }
	for id in host.chromiums:
		var owner_id: int = host.chromiums[id].owner_id
		if owner_id != id: owners[PaneAddress.key(id)] = PaneAddress.key(owner_id)
	for id in host.sessions:
		var owner_id: int = host.sessions[id].term.get_meta("filetree_owner", -1)
		if owner_id >= 0: owners[PaneAddress.key(id)] = PaneAddress.key(owner_id)
		# A pane started by `gft pane run` hangs off its parent like a chromium or filetree.
		var parent_id: int = host.sessions[id].term.get_meta("spawned_by", -1)
		if owner_id < 0 and parent_id >= 0 and host.sessions.has(parent_id): owners[PaneAddress.key(id)] = PaneAddress.key(parent_id)
	return owners


func set_connection_transition(transitioning: bool) -> void:
	# Screen-space sockets must yield to the captured graph during flight.
	agent_links.modulate.a = 0.0 if transitioning else 1.0
	# Wire layers are reparented beneath panes, outside their overlay controls.
	# Only the captured transition layers should draw during a session switch;
	# Push/Pull draws the arriving graph and status strips live (LiveWorkspaceView).
	var hidden := transitioning and not _live_tab_switch()
	agent_links.wire_layer.visible = not hidden
	agent_links.marker_layer.visible = not hidden
	chromium_links.wire_layer.visible = not hidden
	for key in status_strips:
		status_strips[key].modulate.a = 0.0 if hidden else float(_status_motion.get("alpha", {}).get(key, 1.0))
	if is_instance_valid(canvas):
		var active: bool = not transitioning and host.get("presentation_active") != false
		RenderUpdates.set_enabled(canvas, active)
		if active: RenderUpdates.prepare(canvas)
	if not transitioning and (_headers_dirty or _raster_dirty or _links_dirty):
		_invalidate_headers()


## The world shows this tab switch through live workspace views (Push/Pull).
func _live_tab_switch() -> bool:
	return is_instance_valid(host) and is_instance_valid(host.world) and host.world.has_method("live_tab_switch") and host.world.live_tab_switch()


## Push/Pull's live tab switch draws this canvas through LiveWorkspaceView,
## once per tab: the real panes, headers, terminals, pages and graph, never
## copies. ARRIVING_LAYER marks what the arriving tab draws (its panes, status
## strips and graph layers); DEPARTING_LAYER the departing tab's panes and
## strips, which keep drawing while hidden (no input or focus), and its graph
## as routed at the switch: the overlay routes only the shown tab. The canvas
## itself skips DEPARTING_LAYER. Items on layer 1 show in both. Main View's
## outline draws on MAIN_OUTLINE_LAYER, which neither view draws: tab switches
## hide it until the tab settles. Canvas visibility layers 11 to 13; terminals
## draw on 18 to 20 in their own viewports.
const ARRIVING_LAYER := 1 << 10
const DEPARTING_LAYER := 1 << 11
const MAIN_OUTLINE_LAYER := 1 << 12
## The departing tab's panes while a live switch holds them, and who holds them.
var _departing_panes: Array[String] = []
var _live_switch_owner: Object = null
var _departing_graph: Array[Node2D] = []
var _held_cull_mask := 0


func live_switch_active() -> bool:
	return is_instance_valid(_live_switch_owner)


## Holds `keys` (the panes on screen, before the arriving tab installs)
## drawing for `owner`, the departing LiveWorkspaceView, until
## end_live_switch(owner). A newer switch freezes the previous holder first.
func begin_live_switch(keys: Array, owner: Object) -> void:
	var previous := _live_switch_owner
	if is_instance_valid(previous) and previous != owner and previous.has_method("freeze"): previous.freeze()
	end_live_switch(_live_switch_owner)
	_live_switch_owner = owner
	_departing_panes.assign(keys)
	_held_cull_mask = canvas.canvas_cull_mask
	canvas.canvas_cull_mask = _held_cull_mask & ~DEPARTING_LAYER
	for drawing in _copy_departing_graph():
		drawing.visibility_layer = DEPARTING_LAYER
		# Below the panes, as the live wires and sockets are.
		canvas_root.add_child(drawing)
		canvas_root.move_child(drawing, 0)
		_departing_graph.append(drawing)
	_apply_live_switch_layers()


## Lets `owner`'s held panes go: every item back on layer 1, hidden panes
## hidden again, the canvas drawing every layer.
func end_live_switch(owner: Object) -> void:
	if owner == null or owner != _live_switch_owner: return
	_live_switch_owner = null
	var departing := _departing_panes.duplicate()
	_departing_panes.clear()
	canvas.canvas_cull_mask = _held_cull_mask
	for drawing in _departing_graph:
		if is_instance_valid(drawing): drawing.queue_free()
	_departing_graph.clear()
	for key in panes:
		for item in _live_switch_items(key):
			_live_switch_top(item).visibility_layer = 1
			if key in departing: _restore_drawn(item)
	for layer in _live_graph_layers(): layer.visibility_layer = 1


## Push/Pull draws each tab's graph along its paths, as captured switches do
## (GraphWireLayer.set_connected): `value` of every wire from its output, and
## only the queue indicators and pulses on that part. `owner` is a
## LiveWorkspaceView. The departing view clips its graph copies; the arriving
## view the live wires and the live, still animating markers. The latest
## arriving view owns the live graph until release_live_graph(owner).
var _live_graph_owner: Object = null


func set_live_graph_connected(owner: Object, departing: bool, value: float) -> void:
	value = clampf(value, 0.0, 1.0)
	if departing:
		if owner != _live_switch_owner: return
		for drawing in _departing_graph:
			if is_instance_valid(drawing) and drawing.get_meta("graph_layer", "") == "wires": drawing.set_connected(value)
		return
	_live_graph_owner = owner
	_set_arriving_graph_connected(value)


## Shows the whole live graph again if `owner` still draws it.
func release_live_graph(owner: Object) -> void:
	if owner == null or owner != _live_graph_owner: return
	_live_graph_owner = null
	_set_arriving_graph_connected(1.0)


func live_graph_connected() -> float:
	return agent_links.wire_layer._connected if is_instance_valid(agent_links) and agent_links.wire_layer != null else 1.0


func _set_arriving_graph_connected(value: float) -> void:
	if is_instance_valid(agent_links):
		for layer in [agent_links.wire_layer, agent_links.marker_layer]:
			if is_instance_valid(layer): layer.set_connected(value)
	if is_instance_valid(chromium_links) and is_instance_valid(chromium_links.wire_layer): chromium_links.wire_layer.set_connected(value)


## The departing graph as routed now: wires with owner links and selection,
## then sockets, as retained drawing commands in canvas pixels.
func _copy_departing_graph() -> Array[Node2D]:
	var drawings: Array[Node2D] = []
	if not is_instance_valid(agent_links) or agent_links.wire_layer == null: return drawings
	var wires: Node2D = agent_links.wire_layer.still_copy(true, true)
	if is_instance_valid(chromium_links) and chromium_links.wire_layer != null:
		var owners: Node2D = chromium_links.wire_layer.still_copy()
		wires.commands.append_array(owners.commands)
		owners.free()
	var sockets: Node2D = agent_links.wire_layer.get_script().new()
	sockets.frozen = true
	sockets.unproject = agent_links.wire_layer.unproject
	agent_links.draw_sockets(sockets)
	wires.set_meta("graph_layer", "wires")
	for drawing in [wires, sockets]:
		if drawing.commands.is_empty() and drawing.get_child_count() == 0: drawing.free()
		else: drawings.append(drawing)
	return drawings


## Puts every pane and strip on its tab's layer; departing ones hidden by
## refresh() or the status layout still draw (for the departing view only).
func _apply_live_switch_layers() -> void:
	if not live_switch_active(): return
	for key in panes:
		var departing: bool = key in _departing_panes
		for item in _live_switch_items(key):
			_live_switch_top(item).visibility_layer = DEPARTING_LAYER if departing else ARRIVING_LAYER
			if departing and not item.visible: _draw_hidden(item)
	for layer in _live_graph_layers(): layer.visibility_layer = ARRIVING_LAYER


## A pane and its status strip.
func _live_switch_items(key: String) -> Array[CanvasItem]:
	var items: Array[CanvasItem] = []
	if is_instance_valid(panes.get(key)): items.append(panes[key])
	if is_instance_valid(status_strips.get(key)): items.append(status_strips[key])
	return items


## The item canvas_root holds: a strip may sit in its own CanvasGroup.
func _live_switch_top(item: CanvasItem) -> CanvasItem:
	return item.get_parent() if item.get_parent() is CanvasGroup else item


func _live_graph_layers() -> Array[CanvasItem]:
	var layers: Array[CanvasItem] = []
	for layer in [agent_links.wire_layer, agent_links.marker_layer, chromium_links.wire_layer]:
		if is_instance_valid(layer): layers.append(layer)
	return layers


## Draws a hidden item and its subtree; the Controls stay hidden to input
## and focus. Hiding a node hides every descendant's canvas item too
## (CanvasItem::_handle_visibility_change), so the whole subtree needs it.
func _draw_hidden(item: CanvasItem) -> void:
	for drawn in hidden_draw_items(item):
		RenderingServer.canvas_item_set_visible(drawn.get_canvas_item(), true)


func _restore_drawn(item: CanvasItem) -> void:
	for drawn in hidden_draw_items(item):
		RenderingServer.canvas_item_set_visible(drawn.get_canvas_item(), drawn.is_visible_in_tree())


## `item` and the descendants it would draw if shown: children hidden on
## their own stay hidden. Viewports end the walk; they draw their own canvas.
static func hidden_draw_items(item: CanvasItem) -> Array[CanvasItem]:
	var items: Array[CanvasItem] = [item]
	var index := 0
	while index < items.size():
		for child in items[index].get_children(true):
			if child is CanvasItem and child.visible: items.append(child)
		index += 1
	return items


## Graph syncs so far (ports, wire projection, receipts). Tests compare it per
## frame; `--render-stats` reports the cost as WorkspaceView.graph_sync.
var graph_syncs := 0
## Counts by source, for tests that set graph_sync_probe_enabled:
## "sync:<caller>", "dirty:<reason>" (what asked the flush to sync),
## "refresh" and "refresh<-<caller><-<its caller>" (passes), "dock_request"
## and "skip:flush".
var graph_sync_probe := {}
var graph_sync_probe_enabled := false

func _probe(label: String) -> void:
	if not graph_sync_probe_enabled: return
	graph_sync_probe[label] = int(graph_sync_probe.get(label, 0)) + 1
	# Ordered too, with the engine phase (physics or idle) and process frame.
	graph_sync_order.append("%s@%s%d" % [label, "physics" if Engine.is_in_physics_frame() else "idle", Engine.get_process_frames()])
	graph_sync_order_count += 1
	if graph_sync_order.size() > 256: graph_sync_order = graph_sync_order.slice(-128)

## With the probe on, the latest probe labels in order (at most 256), and how
## many were ever appended: a reader keeps the count it saw last.
var graph_sync_order: Array[String] = []
var graph_sync_order_count := 0
## _sync_key()'s parts, named for the probe's "flush-why" labels.
const SYNC_KEY_PARTS := ["projection", "size", "area", "sheet_offset", "sheet_scale", "scene", "pane_rects", "layout_transform",
	"opacity", "overview", "tab_fx", "expansion_started", "expansion_key", "remote_weight"]

## With the probe on, which functions called refresh(). Script backtraces
## exist in debug builds; without them this records "?".
func _probe_refresh_caller() -> void:
	if not graph_sync_probe_enabled: return
	var callers := PackedStringArray()
	var traces: Array = Engine.capture_script_backtraces()
	if not traces.is_empty():
		var trace: ScriptBacktrace = traces[0]
		for frame in trace.get_frame_count():
			var function := trace.get_frame_function(frame)
			if function in ["_probe_refresh_caller", "_note_refresh_pass", "refresh"]: continue
			callers.append(function)
			if callers.size() == 2: break
	_probe("refresh<-" + ("<-".join(callers) if not callers.is_empty() else "?"))

## Why the links are dirty since the last sync; empty: unknown, always sync.
var _links_dirty_reasons := {}
## _sync_key() as of the last sync; empty: never skip.
var _synced_key: Array = []

## The graph must follow `reason` at this frame's presentation flush.
func _dirty_links(reason: StringName) -> void:
	_links_dirty = true
	_links_dirty_reasons[reason] = true
	if graph_sync_probe_enabled: _probe("dirty:%s" % reason)
	if _links_sync_at_draw(): _sync_links_before_draw()

## A fit's reflow hold shows the frame captured before it (FitReflowTransition):
## the server's layout for the claim and a camera step can both land in one
## held frame, and each synced the graph (two syncs before one draw). While it
## holds, every graph sync waits for this frame's draw (_flush_before_draw):
## one sync covers them all, the ports placed before the draw and before the
## next input picks them.
func _fit_frame_held() -> bool:
	return is_instance_valid(_fit_reflow) and _fit_reflow.has_method("holding") and _fit_reflow.holding()

## Every graph sync waits for this frame's draw flush (_flush_before_draw),
## which syncs once with all the frame moved: in a held fit frame
## (_fit_frame_held), and while a fit or Zoom To Main animates the camera. Its
## tween steps after _process, and a camera move after the frame's flush
## flushes the next frame first (_invalidate_headers): a dock refresh in the
## Cmd+B slide, or that early flush, synced before the step's own flush (two
## syncs before one draw). The draw flush runs after the world copies the
## tween's final camera (_prepare_ink_frame), so the ports sit where this
## frame draws them and the next input picks them.
func _links_sync_at_draw() -> bool:
	return _fit_frame_held() or _inspecting()

## The graph syncs at this frame's frame_pre_draw, once, with what is then laid out.
func _sync_links_before_draw() -> void:
	_links_dirty = true
	if not RenderingServer.frame_pre_draw.is_connected(_flush_before_draw):
		RenderingServer.frame_pre_draw.connect(_flush_before_draw, CONNECT_ONE_SHOT)

## Only camera or raster notices dirtied the links since the last sync.
func _links_follow_projection_only() -> bool:
	if _links_dirty_reasons.is_empty(): return false
	for reason in _links_dirty_reasons:
		if reason != &"camera" and reason != &"raster": return false
	return true

## Everything a graph sync reads apart from the graph, whose changes sync on
## their own: the world's projection, this view's size, area and sheet offset,
## the panes as laid out and drawn, the overlay's measure, opacity and mode,
## and the expansion and remote-move animations. Empty when the world cannot
## vouch for its projection (no projection_key(), or null).
func _sync_key(area: Rect2, scene_revision: int, layout_transform: Transform2D, opacity: float) -> Array:
	var world: Node = host.world
	if world == null or not world.has_method("projection_key"): return []
	var projection: Variant = world.projection_key()
	if projection == null: return []
	return [projection, size, area, drawn_sheet_offset(), drawn_sheet_scale(), scene_revision, pane_rects.hash(), layout_transform, opacity,
		is_overview(), world.tab_fx_t >= 0.0, _expansion_started_usec, _expansion_key, _remote_move_weight]

## The caller of the running _sync_chromium_links(), if it said.
var _sync_source := &""

## A flush for camera or raster notices that left everything where the last
## sync put the graph (`key`): syncing again would change nothing.
func _flush_sync_unchanged(source: StringName, key: Array) -> bool:
	return source == &"flush" and _links_follow_projection_only() and not key.is_empty() and key == _synced_key

## _sync_chromium_links() from `source`, counted in graph_sync_probe.
func _sync_links_from(source: StringName) -> void:
	if _links_sync_at_draw() and not _flushing_before_draw:
		_dirty_links(&"held_fit" if _fit_frame_held() else &"zoom")
		return
	if graph_sync_probe_enabled: _probe("sync:%s" % source)
	# This sync reads everything as it is now: a flush queued earlier (physics
	# at frame_pre_draw) has nothing left, unless the sync dirties it again or
	# a refit still has to sync after itself.
	if not _links_after_refit: _links_dirty = false
	_sync_source = source
	_sync_chromium_links()
	_sync_source = &""

func _sync_chromium_links() -> void:
	var source := _sync_source
	_sync_source = &""
	var area := content_rect()
	var scene_revision := _capture_pane_scene()
	# Only the node overlay reads the camera's layout transform and port
	# opacity; without an agent API, nothing asks the camera for them.
	var agents: bool = host.agent_api != null
	var layout_transform := _status_navigation_transform() if agents else Transform2D.IDENTITY
	var opacity: float = (agent_links.port_opacity if _inspect_tween != null else float(is_overview())) if agents else 0.0
	var key := _sync_key(area, scene_revision, layout_transform, opacity)
	var unchanged := _flush_sync_unchanged(source, key)
	if graph_sync_probe_enabled and source == &"flush" and not unchanged:
		# Why a flush synced: its dirty reasons and the key parts that changed.
		var changed := PackedStringArray()
		for i in key.size():
			if i >= _synced_key.size() or key[i] != _synced_key[i]: changed.append(SYNC_KEY_PARTS[i] if i < SYNC_KEY_PARTS.size() else str(i))
		_probe("flush-why:%s|%s" % [",".join(PackedStringArray(_links_dirty_reasons.keys().map(func(r): return str(r)))), ",".join(changed)])
	_links_dirty_reasons.clear()
	if unchanged:
		_probe("skip:flush")
		return
	_synced_key = key
	var profiled_started := Time.get_ticks_usec()
	graph_syncs += 1
	set_connection_transition(host.world != null and host.world.tab_fx_t >= 0.0)
	chromium_links.visible_area = area
	var displayed := _pane_scene.rectangles()
	var visual_rects := pane_rects.duplicate()
	for key_name in visual_rects:
		if displayed.has(key_name): visual_rects[key_name] = displayed[key_name]
	var graph_edges: Array = host.agent_api.graph.edges.values() if host.agent_api != null else []
	var routes := pane_rects
	if _expansion_started_usec >= 0 and visual_rects.has(_expansion_key):
		routes = pane_rects.duplicate()
		routes[_expansion_key] = visual_rects[_expansion_key]
		if visual_rects.has(_expansion_previous): routes[_expansion_previous] = visual_rects[_expansion_previous]
	chromium_links.sync(visual_rects, _chromium_owners(), view_point, routes, graph_edges)
	if host.agent_api != null:
		agent_links.graph = host.agent_api.graph
		agent_links.tools.view = self
		# The overlay measures lengths with this, never positions. Without the
		# camera's translation, a far pan cannot round port pitch or receipt scale.
		# Mid-slide the overlay shows the laid-out rects through tile_slide
		# (set_tile_slide): give it those, so a slide neither reroutes nor
		# moves a socket twice.
		var graph_rects := visual_rects
		if tile_slide != null:
			graph_rects = visual_rects.duplicate()
			# As displayed at rest: the pane scene snaps origins to pixels
			# (_capture_pane_scene), so an unsnapped -9.8 would reroute twice.
			var snap: bool = canvas_root.is_inside_tree() and canvas_root.get_viewport().gui_snap_controls_to_pixels
			for key_name in _shown_rects:
				if not pane_rects.has(key_name): continue
				var laid: Rect2 = pane_rects[key_name]
				if snap: laid.position = (laid.position + Vector2(.5, .5)).floor()
				graph_rects[key_name] = laid
		agent_links.sync(graph_rects, host.agent_api.graph.edges.values(), view_point, is_overview(), routes, opacity, func(p: Vector2): return layout_transform.basis_xform(p))
	preload("res://graffitty/frame_profile.gd").add("WorkspaceView.graph_sync", Time.get_ticks_usec() - profiled_started)


func physics_enabled() -> bool:
	return host.workspace_layout.tab(host.workspace_layout.active).get("tree", { }).get(
		"physics",
		true,
	)


func toggle_physics() -> void:
	var group: Dictionary = host.workspace_layout.tab(host.workspace_layout.active)
	if group.is_empty():
		return
	group.tree["physics"] = not physics_enabled()
	pane_physics.reset()
	wake_pane_physics()
	host.ui_changed.emit()


func wake_pane_physics() -> void:
	if host != null:
		set_physics_process(physics_enabled())


func anchor_physics_pane(key: String) -> void:
	var group: Dictionary = host.workspace_layout.tab(host.workspace_layout.containing(key))
	if not group.is_empty():
		# Latest explicit placement wins; other panes yield only on collision.
		group.tree["physics_anchor"] = key
	wake_pane_physics()


func _physics_process(dt: float) -> void:
	if host == null or not is_node_ready() or not physics_enabled():
		return
	if physics_tab != host.workspace_layout.active:
		physics_tab = host.workspace_layout.active
		pane_physics.reset()
	# Transfers, tile divider edits and flight captures own their whole layout.
	if host.layout_transaction or not tile_resize.is_empty() or not host.application.drag.is_empty():
		return
	# A dock slide holds the layout area until it lands. Stepping here would
	# nudge resting floating panes against mid-slide bounds and reroute every
	# wire; contacts resume from the landed area (refresh wakes physics).
	if holds_area_claim():
		return
	var pinned := { }
	if not moving.is_empty():
		pinned[moving] = true
	for key in panes:
		if panes[key]._pressed or panes[key]._resizing:
			pinned[key] = true
	# A held content click pins its pane without stopping its neighbours.
	if _held != 0 and not host.pane_focus.is_empty():
		pinned[host.pane_focus] = true
	var world: Node = host.world
	if world != null and (world.fly_dur > 0 or world.tab_fx_t >= 0):
		return
	# Keep a typing terminal steady while the rest of the layout continues.
	if physics_typing:
		pinned[host.pane_focus] = true
	var group: Dictionary = host.workspace_layout.tab(host.workspace_layout.active)
	if group.is_empty():
		return
	var movable := { }
	var anchor: String = group.tree.get("physics_anchor", "")
	if pane_rects.has(anchor):
		# Connections travel together across tabs, but each floating pane must
		# yield independently to contact inside its workspace.
		pinned[anchor] = true
	var items := { }
	for item in Layout.windows(group.tree):
		items[item.pane] = item
	for key in pane_rects:
		if pinned.has(key):
			continue
		var item: Dictionary = items[key]
		if item.get("stashed", false) or item.get("graph_floating", false) or not group.tree.get(
				"tiling",
				false,
			):
			movable[key] = item.get("stashed", false)
	var next := pane_physics.step(pane_rects, movable, content_rect(), dt, reachable_rect)
	if pane_physics.sleeping:
		set_physics_process(false)
	if next == pane_rects:
		return
	for key in movable:
		if pane_rects[key] == next[key]:
			continue
		pane_rects[key] = next[key]
		items[key]["rect"] = next[key]
		panes[key].position = next[key].position
		_apply_pane_zoom(key)
		panes[key]._resize_terminal_preview()
		# A tiling preview must not restore stale stash positions on release.
		if not preview_plan.is_empty() and key not in preview_plan.incoming:
			var preview_item := Layout.find(preview_plan.tree, key)
			if not preview_item.is_empty() and preview_item.get("stashed", false):
				preview_item["rect"] = next[key]
				preview_plan.rectangles[key] = next[key]
				layout_preview.queue_redraw()
	# One graph sync per frame, before this frame's draw: a refresh() later in
	# this frame (a topology reply) syncs the moved panes with its own layout,
	# else the flush at frame_pre_draw does (two physics ticks share it too).
	_dirty_links(&"drag")
	_headers_dirty = true
	if not RenderingServer.frame_pre_draw.is_connected(_flush_before_draw):
		RenderingServer.frame_pre_draw.connect(_flush_before_draw, CONNECT_ONE_SHOT)


## The presentation flush physics left for this frame's draw: graph sync, then
## status strips at the synced ports. Nothing if a sync already covered it.
func _flush_before_draw() -> void:
	if not is_inside_tree() or not is_instance_valid(host): return
	if not (_links_dirty or _headers_dirty or _raster_dirty): return
	_flushing_before_draw = true
	_flush_presentation_updates()
	_flushing_before_draw = false

var _flushing_before_draw := false

## Only physics dirtied the links, or syncs wait for the draw
## (_links_sync_at_draw), and this frame's draw flush will sync them.
func _links_wait_for_draw() -> bool:
	if not RenderingServer.frame_pre_draw.is_connected(_flush_before_draw): return false
	return _links_sync_at_draw() or (_links_dirty_reasons.size() == 1 and _links_dirty_reasons.has(&"drag"))


## Canvas pixels, which are the windows' layout coordinates, under a point of
## this view, through the displayed camera.
func canvas_point_at(local: Vector2) -> Vector2:
	if host.world != null and host.world.has_method('sheet_point_at'):
		var point: Vector2 = host.world.sheet_point_at(local / size.max(Vector2.ONE))
		if point.is_finite():
			return layout_from_sheet(point)
	return local


## Window-layout coordinates under a desktop point.
func layout_point(screen: Vector2) -> Vector2:
	return canvas_point_at(ScreenSpace.into(self, screen))


## Where a canvas point is drawn in this view (the inverse of canvas_point_at).
func view_point(point: Vector2) -> Vector2:
	if host.world != null and host.world.has_method('sheet_window_fraction'):
		var fraction: Vector2 = host.world.sheet_window_fraction(sheet_from_layout(point))
		if fraction.is_finite():
			return fraction * size
	return point


## A world with set_video_layers() composites Chromium pages beneath this
## canvas, where their panes cut holes (WorkspacePane.set_video_layer). Runs at
## frame_pre_draw, after RenderUpdates.before_draw() presented page frames.
func _sync_video_layers() -> void:
	if not is_instance_valid(host) or not canvas.is_inside_tree(): return
	var world: Node = host.world
	var layered: bool = is_instance_valid(world) and world.has_method("set_video_layers") and host.presentation_active
	var texels := canvas.get_final_transform()
	var geometry := {}
	var changed := false
	for pane: Control in panes.values():
		var layer: Dictionary = pane.video_layer_geometry(texels) if layered and not pane.in_drag_preview else {}
		if not layer.is_empty():
			geometry[pane] = layer
		elif pane.video_layer:
			changed = pane.set_video_layer(false) or changed

	if layered:
		# Only drawable pages compete for compositor slots. Preserve draw order
		# even when a previously accepted page moves behind the slot limit.
		var pages := geometry.keys()
		pages.sort_custom(func(a: Control, b: Control) -> bool:
			return a.z_index > b.z_index or (a.z_index == b.z_index and a.get_index() > b.get_index()))
		var layers: Array[Dictionary] = []
		for pane in pages: layers.append(geometry[pane])
		var accepted: int = world.set_video_layers(layers)
		for i in pages.size():
			changed = pages[i].set_video_layer(i < accepted) or changed
	if changed: RenderUpdates.prepare(canvas)


## Terminal viewports render before the canvas that samples them only when
## they are its children; a window can receive terminals before it has one.
func adopt_terminal_viewports() -> void:
	for id in host.sessions:
		var vp: SubViewport = host.sessions[id].vp
		if vp.get_parent() != canvas:
			vp.reparent(canvas)


## Where a canvas point appears in the host window's viewport coordinates.
func window_point(point: Vector2) -> Vector2:
	return get_global_transform_with_canvas() * view_point(point)


## Where a terminal window's viewport sits on the canvas.
func terminal_origin(key: String) -> Vector2:
	var pane: Control = panes.get(key)
	if pane == null or not pane.is_inside_tree():
		return Vector2.ZERO
	return canvas_root.get_global_transform().affine_inverse() * (pane.body.get_global_transform() * pane.texture.position)


func terminal_scale(key: String) -> float:
	return panes[key].scale.x if panes.has(key) else 1.0


func _cancel_navigation_drag() -> void:
	_navigation_drag = false
	_navigation_press = null
	_navigation_delta = Vector2.ZERO
	pointer.mouse_default_cursor_shape = Control.CURSOR_ARROW


func _terminal_owns_modified_wheel(event: InputEvent) -> bool:
	if not event is InputEventMouseButton:
		return false
	var point := canvas_point_at(pointer.get_transform() * event.position)
	var key := window_at(point)
	if not host.is_terminal_pane(key):
		return false
	var pair: Dictionary = host.sessions.get(PaneAddress.id(key), {})
	if pair.is_empty():
		return false
	var scale_value := terminal_scale(key)
	var body := Rect2(terminal_origin(key) + pair.term.position * scale_value, pair.term.size * scale_value)
	if not body.has_point(point):
		return false
	for binding in host.world.terminal_config.mouse_bindings:
		if binding.button == event.button_index and binding.modifiers == int(event.get_modifiers_mask()):
			return true
	return false


func _forward_pointer(event: InputEvent, replay_click := false) -> void:
	replay_click = replay_click or bool(event.get_meta("direct_touch", false))
	if not (event is InputEventMouse or event is InputEventGesture):
		return
	pointer.accept_event()
	if host.world != null and host.world.has_method("pointer_activity"):
		host.world.pointer_activity()
	if event is InputEventGesture:
		# Godot 4.7 dispatches every trackpad gesture twice in one frame. Acting
		# on both doubled each pinch step and each two-finger scroll.
		var signature := [
			event.get_class(),
			event.position,
			event.factor if event is InputEventMagnifyGesture else event.get("delta"),
			event.meta_pressed,
			event.ctrl_pressed,
			event.get_meta("pinch_previous") if event.has_meta("pinch_previous") else null,
			event.get_meta("pinch_center") if event.has_meta("pinch_center") else null,
			event.get_meta("touch_scroll_sequence") if event.has_meta("touch_scroll_sequence") else null,
			event.get_meta("scroll_phase") if event.has_meta("scroll_phase") else null,
			event.get_meta("momentum_phase") if event.has_meta("momentum_phase") else null,
			Engine.get_process_frames(),
		]
		if signature == _last_gesture:
			# The second delivery of one event. Forget it: a touchpad can send
			# several events with equal values within a frame (Wayland batches
			# them when a frame runs late), and each of those arrives twice too.
			_last_gesture = []
			return
		_last_gesture = signature
	pointer_screen = host.application.screen_point(
		get_viewport(),
		pointer.get_global_transform_with_canvas() * event.position,
	)
	var command: bool = event.meta_pressed or (OS.get_name() != "macOS" and event.ctrl_pressed)
	if event is InputEventMouseButton and event.pressed:
		_pinch_anchor = Vector2.INF
	var pinch_pan: bool = event is InputEventPanGesture and not command and event.delta.is_finite() and _pinch_anchor.is_finite() and Time.get_ticks_msec() - _pinch_last_msec < PINCH_IDLE_MSEC
	var scroll_zoom: bool = (
		command
		and not _terminal_owns_modified_wheel(event)
		and (
			event is InputEventPanGesture
			or (
				event is InputEventMouseButton
				and event.button_index in [MOUSE_BUTTON_WHEEL_UP, MOUSE_BUTTON_WHEEL_DOWN]
			)
		)
	)
	var drag_start: bool = (
		not replay_click and event is InputEventMouseButton
		and event.button_index == MOUSE_BUTTON_RIGHT and event.pressed
		and not (
			event.ctrl_pressed or event.alt_pressed or event.shift_pressed or event.meta_pressed
		)
	)
	if not replay_click and _navigation_press != null:
		if (
			event is InputEventMouseButton
			and event.button_index == MOUSE_BUTTON_RIGHT and not event.pressed
		):
			var press := _navigation_press
			var was_dragging := _navigation_drag
			_cancel_navigation_drag()
			if not was_dragging:
				_forward_pointer(press, true)
				_forward_pointer(event, true)
		elif event is InputEventMouseMotion:
			if not event.button_mask & MOUSE_BUTTON_MASK_RIGHT:
				_cancel_navigation_drag()
			else:
				_navigation_delta += event.relative
				var delta: Vector2 = event.relative
				if not _navigation_drag:
					if _navigation_delta.length() < 5.0:
						return
					_navigation_drag = true
					delta = _navigation_delta
					pointer.mouse_default_cursor_shape = Control.CURSOR_DRAG
				var at: Vector2 = pointer.get_transform() * event.position
				pan_workspace(-delta, at)
		return
	if scroll_zoom or drag_start or pinch_pan or event is InputEventMagnifyGesture:
		if (
			not moving.is_empty() or not tile_resize.is_empty()
			or not host.application.drag.is_empty()
		):
			return
		if host.world != null and (host.world.fly_dur > 0.0 or host.world.tab_fx_t >= 0.0):
			return
		var at: Vector2 = pointer.get_transform() * event.position
		# Direct gestures take over from a wheel zoom still easing out.
		if not (event is InputEventMouseButton and event.button_index in [MOUSE_BUTTON_WHEEL_UP, MOUSE_BUTTON_WHEEL_DOWN]):
			_cancel_wheel_zoom()
		if pinch_pan:
			var previous := _pinch_anchor
			_pinch_anchor += event.delta * pinch_pan_speed
			_pinch_last_msec = Time.get_ticks_msec()
			pinch_workspace(previous, _pinch_anchor, 1.0)
		elif drag_start:
			_navigation_press = event.duplicate()
			_navigation_delta = Vector2.ZERO
		elif event is InputEventMagnifyGesture:
			# The anchor starts at the mouse and travels with shared finger pan.
			# Continuing magnification uses that imaginary point, never snaps back.
			var previous := at
			var center := at
			if event.has_meta("pinch_pan"):
				_pinch_anchor = Vector2.INF
				var to_local := get_global_transform_with_canvas().affine_inverse() * get_viewport().get_final_transform().affine_inverse()
				previous = to_local * Vector2(event.get_meta("pinch_previous"))
				center = to_local * Vector2(event.get_meta("pinch_center"))
			else:
				if not _pinch_anchor.is_finite() or Time.get_ticks_msec() - _pinch_last_msec >= PINCH_IDLE_MSEC:
					_pinch_anchor = at
				_pinch_last_msec = Time.get_ticks_msec()
				previous = _pinch_anchor
				center = _pinch_anchor
			if not is_equal_approx(event.factor, 1.0) or not previous.is_equal_approx(center):
				pinch_workspace(previous, center, event.factor)
		elif event is InputEventPanGesture:
			zoom_workspace(exp(clampf(-event.delta.y * 0.0024, -1.0, 1.0)), at)
		elif event.pressed:
			var direction := 1.0 if event.button_index == MOUSE_BUTTON_WHEEL_UP else -1.0
			wheel_zoom(direction * maxf(event.factor, 1.0), at)
		return
	if event is InputEventMouseButton:
		if event.pressed:
			_held |= 1 << event.button_index
		else:
			_held &= ~(1 << event.button_index)
		wake_pane_physics()
	var forwarded: InputEvent = event.duplicate()
	var local: Vector2 = pointer.get_transform() * event.position
	var sheet_point := canvas_point_at(local)
	if event is InputEventMouse and not event.get_meta("direct_touch", false):
		_update_header_hover(sheet_point)
	if event is InputEventMouseButton and event.button_index in [MOUSE_BUTTON_LEFT, MOUSE_BUTTON_RIGHT] and event.pressed:
		var pointed := window_at(sheet_point)
		if host.is_chromium_pane(pointed):
			var chromium: Node = host.chromiums.get(PaneAddress.id(pointed))
			if chromium != null:
				chromium.context_menu_screen = pointer_screen
	if event is InputEventMouseButton and event.button_index == MOUSE_BUTTON_RIGHT and event.pressed:
		var pointed := window_at(sheet_point)
		if panes.has(pointed) and panes[pointed].secondary_split_at(sheet_point):
			return
		var title_key := _compact_header_at(local)
		if title_key.is_empty():
			var candidate := window_at(sheet_point)
			if panes.has(candidate):
				var pane: Control = panes[candidate]
				if sheet_point.y < pane.position.y + pane.body.position.y:
					title_key = candidate
		if not title_key.is_empty():
			panes[title_key].show_title_menu()
			return
	if event is InputEventMouseButton and event.button_index == MOUSE_BUTTON_LEFT and event.pressed:
		var compact_key := _compact_header_at(local)
		if not compact_key.is_empty():
			if event.double_click:
				panes[compact_key]._cancel_drag()
				_held = 0
				toggle_fit_pane(compact_key)
			else:
				panes[compact_key].begin_header_drag(sheet_point, event.shift_pressed)
			return
		if _start_tile_resize(sheet_point, bool(event.get_meta("direct_touch", false))):
			return
	forwarded.position = canvas.canvas_transform * sheet_point
	if forwarded is InputEventMouse:
		forwarded.global_position = forwarded.position
	if forwarded is InputEventMouseMotion:
		forwarded.relative = forwarded.position - canvas.canvas_transform * canvas_point_at(
			local - event.relative
		)
	if forwarded is InputEventPanGesture and event.has_meta("touch_travel"):
		# A finger's travel across this view, measured through the camera.
		var travel: Vector2 = get_global_transform_with_canvas().affine_inverse().basis_xform(event.get_meta("touch_travel"))
		forwarded.set_meta("touch_travel", canvas.canvas_transform * canvas_point_at(local + travel) - forwarded.position)
	canvas.push_input(forwarded, true)
	if forwarded is InputEventMouseMotion:
		# Controls on the canvas choose the cursor shown over the sheet; a
		# window's edges show which way they resize it.
		var hovered := canvas.gui_get_hovered_control()
		var shape: int = (
			hovered.get_cursor_shape(
				hovered.get_global_transform_with_canvas().affine_inverse() * forwarded.position
			)
			if hovered != null
			else Control.CURSOR_ARROW
		)
		var edge := _resize_cursor(sheet_point)
		pointer.follow_terminal(hovered.get_meta("terminal_control") if hovered != null and hovered.has_meta("terminal_control") and edge < 0 else null)
		pointer.mouse_default_cursor_shape = edge if edge >= 0 else shape


func _resize_cursor(point: Vector2) -> int:
	if _held == 0:
		if not _compact_header_at(view_point(point)).is_empty():
			return Control.CURSOR_DRAG
		var dividers := dividers_at(point)
		if not dividers.is_empty():
			return divider_cursor(dividers, point)
	for pane in panes.values():
		if pane._resizing:
			return pane.resize_cursor(point)
	# A held button belongs to whatever it pressed, not to the edge it crosses.
	if _held != 0:
		return -1
	var key := resize_window_at(canvas_root.get_global_transform().affine_inverse() * point)
	return panes[key].resize_cursor(point) if key != '' else -1


func _pointer_entered() -> void:
	# A held drag keeps the canvas entered even if the window briefly loses
	# the pointer. Re-entering must not notify the viewport a second time.
	if not _pointer_in_canvas:
		_pointer_in_canvas = true
		canvas.notify_mouse_entered()


func _pointer_left() -> void:
	pointer.follow_terminal(null)
	# Clear hover inside the canvas, unless a drag still owns the pointer.
	if _held != 0:
		return
	_update_header_hover(Vector2.INF)
	var away := InputEventMouseMotion.new()
	away.position = Vector2(-1e6, -1e6)
	away.global_position = away.position
	canvas.push_input(away, true)
	if _pointer_in_canvas:
		_pointer_in_canvas = false
		canvas.notify_mouse_exited()


## Match visible GUI stacking before raw graph handlers can consume a click.
## Touch chrome (floating buttons, scrollbars, notifications) owns the touches
## on it, and a held gesture raises a full-screen shield in the same group. The
## graph reads input before GUI, so it checks both here: no wire highlight or
## tooltip under a finger that is sliding a floating button.
func _over_touch_chrome(point: Vector2) -> bool:
	var shown := get_tree().get_nodes_in_group(&"touch_chrome").filter(func(control):
		return control is Control and control.get_viewport() == get_viewport() and control.is_visible_in_tree())
	return covers(shown, point)


static func covers(controls: Array, point: Vector2) -> bool:
	return controls.any(func(control: Control):
		return Rect2(Vector2.ZERO, control.size).has_point(control.get_global_transform_with_canvas().affine_inverse() * point))


func graph_pointer_allowed(point: Vector2) -> bool:
	if not is_visible_in_tree() or not foreground_clip.is_visible_in_tree(): return false
	if _over_touch_chrome(point): return false
	var local := foreground_clip.get_global_transform_with_canvas().affine_inverse() * point
	if not Rect2(Vector2.ZERO, foreground_clip.size).has_point(local): return false
	return not preload("res://scenes/mods/PanelWindow.gd").blocks_workspace_pointer(host, point)


func _input(event: InputEvent) -> void:
	if (
		_navigation_press != null and event is InputEventKey
		and event.pressed and event.keycode == KEY_ESCAPE
	):
		_cancel_navigation_drag()
		get_viewport().set_input_as_handled()
		return
	if not tile_resize.is_empty():
		if event is InputEventKey and event.pressed and event.keycode == KEY_ESCAPE:
			cancel_tile_resize()
			get_viewport().set_input_as_handled()
			return
		if event is InputEventMouseMotion:
			_update_tile_resize(
				canvas_point_at(
					get_global_transform_with_canvas().affine_inverse() * event.position
				)
			)
			# Handled here, before the host sees it: keep the owner's Main View hold.
			host.session_backend.note_activity(host, false)
			get_viewport().set_input_as_handled()
			return
		if (
			event is InputEventMouseButton
			and event.button_index == MOUSE_BUTTON_LEFT and not event.pressed
		):
			tile_resize = { }
			agent_links.tools.finish_edit()
			_held = 0
			pointer.mouse_default_cursor_shape = Control.CURSOR_ARROW
			host.session_backend.resize_tiles(host)
			host.ui_changed.emit()
			get_viewport().set_input_as_handled()
			return
	# Escape reaches a window being dragged or resized inside the canvas.
	if event is InputEventKey and event.keycode == KEY_ESCAPE and _held != 0:
		canvas.push_input(event.duplicate(), true)
		if canvas.is_input_handled():
			get_viewport().set_input_as_handled()


func _unhandled_key_input(event: InputEvent) -> void:
	# Address bars and dialogs inside the canvas.
	if canvas.gui_get_focus_owner() == null:
		return
	canvas.push_input(event.duplicate(), true)
	get_viewport().set_input_as_handled()


func has_text_focus() -> bool:
	return (
		get_viewport().gui_get_focus_owner() is RichTextLabel
		or host.is_chromium_pane(host.pane_focus) or canvas.gui_get_focus_owner() != null
	)


func handle_workspace_key(event: InputEvent) -> bool:
	if not event is InputEventKey:
		return false
	var pane: Control = panes.get(host.pane_focus)
	if pane == null:
		return false
	if pane.chrome != null and pane.chrome.handle_shortcut(event):
		return true
	if pane.has_method("handle_presentation_escape") and pane.handle_presentation_escape(event):
		return true
	return false


func drop_zone(screen: Vector2) -> Dictionary:
	var local := ScreenSpace.into(self, screen)
	if not _foreground_rect().has_point(local):
		return { }
	var point := canvas_point_at(local)
	return {
		'tab': host.workspace_layout.active,
		'pane': '',
		'edge': '',
		'rect': Rect2(point - Vector2(80, 30), Vector2(160, 100)),
	}


var dock_insets := Vector4.ZERO # left, right, top, bottom
var _region := preload("res://scenes/WorkspaceRegion.gd").new()

# Only the visual fit follows the sliding panels. The server receives the final
# layout once, and the live world keeps its camera and glass compositing.
var _slide_insets: Variant = null
## Where the slide's framing starts: the docks' edges (`visual`) and the
## placement of Main View as last shown, when the slide began or changed
## direction. ListDockSpace changes the reservation (and a local layout)
## before the slide starts, so it is the last refresh's frame.
var _slide_from := {}
## Main View as the last refresh applied it; see main_frame().
var _shown_main := {}
## A Zoom To Main under way: its start and fixed destination. A side panel
## toggle during it (`follows`) makes Main View slide at once and the zoom
## land on it wherever the slide is; see _follow_toggle_into_main_zoom.
var _main_zoom := {}

## Starts a Zoom To Main (see _main_zoom). Main View may land on another area
## than the one the panes keep while navigated: the docks changed after this
## window's area was last applied (Cmd+B while a fit holds its reflow). The
## zoom then lands on Main View as it will show, as after a toggle during it.
func _begin_main_zoom(start_center: Vector2, start_zoom: float, target_center: Vector2, target_zoom: float) -> void:
	# The 3D world blends from its page and lens on screen: as before Fit To
	# Main View released the layout (_world_before_main), else as now (a
	# reveal keeps the layout's pre-toggle area, an interrupted zoom its
	# _world_hold, a zoom restarted mid-way its blend).
	var world := {}
	if not _carrying() and _world_reads_page():
		world = _world_before_main.duplicate(true) if not _world_before_main.is_empty() else _world_page_and_lens()
	_main_zoom = {"start_center": start_center, "start_zoom": start_zoom, "center": target_center, "zoom": target_zoom}
	if _carrying(): _main_zoom.carried = _carried.duplicate()
	elif not world.is_empty(): _main_zoom.world_from = world
	_world_hold = {}
	_world_settle = {}
	_end_world_settle()
	if _landing_content_rect() == content_rect(): return
	var drawn := drawn_sheet_offset()
	_main_zoom.follows = true
	# Carried navigation stays in layout coordinates: the carried transform
	# takes the step on its way to the landing (_carried_landing).
	if _main_zoom.has("carried"): return
	# A 3D world shows the step between the two areas in the sheet offset. The
	# camera takes the same step, so nothing moves before the zoom does.
	sheet_offset = _main_zoom_goal().get("sheet_offset", Vector2.ZERO)
	var step := sheet_offset - drawn
	if step == Vector2.ZERO: return
	_main_zoom.start_center += step
	navigation_center += step
	if _main_zoom.has("world_from"):
		# The world stays too: its page and lens take the camera's step.
		var from: Dictionary = _main_zoom.world_from
		from.page.origin = Vector2(from.page.origin) + step
		from.lens.center = Vector2(from.lens.center) + step
	if is_instance_valid(host): _apply_navigation()

## Whether a Zoom To Main runs.
func _zooming_to_main() -> bool:
	return not _main_zoom.is_empty() and _inspect_tween != null and _inspect_tween.is_running()

## Where the Zoom To Main lands now: its destination, or Main View sliding
## with the side panels after a toggle during the zoom.
func _main_zoom_goal() -> Dictionary:
	if not _main_zoom.get("follows", false): return {"center": _main_zoom.center, "zoom": _main_zoom.zoom}
	# Main View as it shows on landing, a 3D world's sheet offset included.
	var landing := _landing_content_rect()
	var goal := _main_frame_for(landing)
	# A 3D world keeps its camera and sheet at rest mid-slide: the tiles of
	# the area held show in the landing area's moving frame
	# (_update_tile_slide). Flat 2D frames the slide with its camera below.
	if goal.get("tile_slide", false) and _world_slides_sheet(): return goal
	# The docks stopped before the zoom lands: the tiles stay where their
	# slide left them, in the landing area (_update_tile_slide), and the camera
	# at rest. The held area's tiles at their own size under a sheet offset
	# made the far edges jump (58 px) and jump back on landing (60 px).
	if _main_zoom.get("tiles_slid", false) and _slide_insets == null and _world_slides_sheet() \
			and _rests_locally(goal.center, float(goal.zoom)):
		return {"center": goal.center, "zoom": goal.zoom, "content": goal.get("content", landing.position),
				"region": goal.get("region", Vector2.ZERO), "tile_slide": true}
	# Navigated, the panes keep the area last applied until landing. Show its
	# corner where Main View shows the landing area's; the layout keeps each
	# pane's place from that corner, so the focused terminal lands in place.
	var held := content_rect().position
	var delta := held - landing.position
	if delta == Vector2.ZERO: return goal
	var slid: Dictionary = goal.get("slid", goal).duplicate()
	slid.center = Vector2(slid.center) + delta
	slid.content = held
	# A 3D world keeps the camera at rest and moves the sheet, also once the
	# panels stop: a camera that took the delta mid-zoom would get only part
	# of it.
	var sheet := _world_slides_sheet() and _rests_locally(goal.center, float(goal.zoom))
	if not sheet: return slid
	return {"center": goal.center, "zoom": goal.zoom, "content": held, "region": goal.region,
			"sheet_offset": Vector2(goal.get("sheet_offset", Vector2.ZERO)) - delta, "slid": slid}

## The area Main View lays the panes out in once a Zoom To Main lands. A
## navigated window keeps the area last applied (RemoteSessionBackend: Overview
## cannot fit); read it as Main View, as _claim_fit_area does. Nothing is
## claimed: another owner's size stays.
func _landing_content_rect() -> Rect2:
	var was_overview := overview
	overview = false
	_reading_landing = true
	var area := content_rect()
	_reading_landing = false
	overview = was_overview
	return area

## [tab, session backend, area corner] of the panes as refresh() last laid
## them out.
var _laid_corner := []

## Navigated, the camera was placed against the panes as last laid out. When
## refresh() lays them out in an area at another corner, keep that corner on
## screen; each pane keeps its place from it, as in _main_zoom_goal. Leaving a
## Main View this window drives before the server applies its area, a reply
## that comes late, another owner's area or none at all each move it.
## A Zoom To Main and a fit's held reflow frame the area themselves.
## Returns whether the camera moved.
func _keep_laid_corner() -> bool:
	var laid := [host.workspace_layout.active, host.session_backend, content_rect().position]
	var previous := _laid_corner
	_laid_corner = laid
	if not overview or previous.size() != 3 or previous[0] != laid[0] or previous[1] != laid[1]: return false
	if not _main_zoom.is_empty() or (_inspect_tween != null and _inspect_tween.is_running()) or is_instance_valid(_fit_reflow): return false
	var shift: Vector2 = laid[2] - previous[2]
	if shift == Vector2.ZERO: return false
	navigation_center += shift
	save_navigation()
	return true

## True while _landing_content_rect reads Main View's area: a read, taken on
## every gesture step, must not end a navigated Cmd+B's layout hold.
var _reading_landing := false
## Where the sheet draws layout point p: at p + sheet_offset. Zero except
## while side panels slide over a local workspace in a 3D world, which keeps
## its camera at rest and moves only the sheet's content. The canvas mapping,
## canvas_point_at() and view_point() all apply it.
var sheet_offset := Vector2.ZERO
var _mapped_sheet_offset := Vector2.ZERO
## With sheet_offset: layout point p draws at p * sheet_scale + sheet_offset.
## 1 except under a held camera (_camera_hold).
var sheet_scale := 1.0
var _mapped_sheet_scale := 1.0
## A 3D world keeps its camera while the docks change around another owner's
## fixed area in Main View: Main View's camera as the docks began to change
## ({center, zoom, tab, size}), or empty. The sheet's content takes Main
## View's fit to the docks' area instead (motion::held_camera_content), so
## the camera, scenery and glass never move with the docks. It lasts while
## the area stays fixed or unchanged (an ownership change at rest keeps it)
## and through navigation (_carried); a tab or window size change ends it.
var _camera_hold := {}
## Navigation that left a held camera: the content transform as Main View
## drew it ({offset, scale}), or empty. Navigation runs in layout coordinates
## as always; the sheet keeps drawing them through this transform and the 3D
## world's camera is navigation's seen through it (world_camera_center), so
## the world and the content stay together. Main View takes over on return.
var _carried := {}

## The sheet scale as drawn, with drawn_sheet_offset().
func drawn_sheet_scale() -> float:
	if _carrying(): return float(_carried.scale)
	return sheet_scale if not overview or _main_zoom.get("follows", false) else 1.0

## Where the sheet draws layout point `point` (sheet pixels).
func sheet_from_layout(point: Vector2) -> Vector2:
	return point * drawn_sheet_scale() + drawn_sheet_offset()

## The layout point the sheet draws at sheet point `point`.
func layout_from_sheet(point: Vector2) -> Vector2:
	return (point - drawn_sheet_offset()) / drawn_sheet_scale()

## Whether _camera_hold applies now (Main View).
func _camera_held() -> bool:
	return not overview and _hold_applies()

## Whether _camera_hold still fits this tab, window and area.
func _hold_applies() -> bool:
	return not _camera_hold.is_empty() and is_instance_valid(host) and _world_slides_sheet() \
			and _camera_hold.tab == host.workspace_layout.active and _camera_hold.size == size \
			and (_shows_fixed_area() or content_rect() == _camera_hold.area)

## Navigation's camera as the 3D world shows it, in sheet pixels: the
## navigation camera itself, seen through _carried, or easing in _world_settle.
func world_camera_center() -> Vector2:
	if _world_settle_applies():
		return Vector2(_world_settle.camera.center).lerp(navigation_center, float(_world_settle.weight))
	if not _carrying(): return navigation_center
	return navigation_center * float(_carried.scale) + Vector2(_carried.offset)

func world_camera_zoom() -> float:
	if _world_settle_applies():
		return lerpf(float(_world_settle.camera.zoom), navigation_zoom, float(_world_settle.weight))
	if not _carrying(): return navigation_zoom
	return navigation_zoom / float(_carried.scale)

## A Zoom To Main from carried navigation keeps carrying, also when it
## follows the docks or a pending area: _carried blends into the content
## transform Main View shows on landing (_carried_landing).
func _carrying() -> bool:
	return overview and not _carried.is_empty()

## Main View's camera as the 3D world fits its lens to it, in sheet pixels
## (TerminalWorld._navigation_frame_inputs): main_frame(), or under a held
## camera, also carried into navigation, the held camera. Navigation's world
## camera (world_camera_center) is relative to it; a lens refitted to Main
## View's layout fit would move the world when navigation leaves Main View
## or the docks change while zoomed out.
func world_main_frame() -> Dictionary:
	# A Zoom To Main from carried navigation moves the lens to its landing's.
	if _carrying() and _main_zoom.has("lens"): return _main_zoom.lens
	if not _camera_hold.is_empty() and (_camera_held() or _carrying()):
		return {"center": _camera_hold.center, "zoom": _camera_hold.zoom}
	# A Zoom To Main blends the lens shown into Main View's on landing, as
	# sheet_page_region does the page (_world_before_main).
	if _main_zoom.has("world_from"):
		var from: Dictionary = _main_zoom.world_from.lens
		var to := _main_frame_for(_landing_content_rect())
		var weight := _world_blend_weight()
		return {"center": Vector2(from.center).lerp(to.center, weight), "zoom": lerpf(float(from.zoom), float(to.zoom), weight)}
	if _world_settle_applies():
		var from: Dictionary = _world_settle.lens
		var to := main_frame()
		var weight := float(_world_settle.weight)
		return {"center": Vector2(from.center).lerp(to.center, weight), "zoom": lerpf(float(from.zoom), float(to.zoom), weight)}
	if _world_hold_applies(): return _world_hold.lens.duplicate()
	return _layout_main_frame()

## world_main_frame() outside a Zoom To Main's blend.
func _layout_main_frame() -> Dictionary:
	# Zoomed out, Main View as the shared layout keeps it: the docks' area from
	# before a toggle (_layout_region) until Main View, as the page keeps it
	# (sheet_page_region). Main View's own fit to the new docks refit the lens.
	if overview and not _main_zoom.get("follows", false):
		var area := content_rect()
		var frame: Dictionary = _layout_region().fit(area)
		frame.content = area.position
		return frame
	return main_frame()

## A Fit To Main View that left a navigated Cmd+B without a claim's held
## frame (_animate_fit): the 3D world's page and lens as they showed before
## Main View took the docks' area ({page: {origin, size}, lens: {center,
## zoom}}), for _begin_main_zoom; empty otherwise. The zoom blends both into
## Main View's on landing (_main_zoom.world_from), so the wall and scenery
## move with it instead of jumping at its start (525 px and more) and again
## at landing (167 px) once the server lays out the docks' area.
var _world_before_main := {}

## A pan, pinch or reveal stopped that blend mid-zoom (_cancel_inspect): the
## page and lens it showed, kept while navigating this tab at this size and
## area ({page, lens, tab, size, area}), or empty. Without it the world snapped to the
## docks' area (as at the zoom's start). The next Zoom To Main blends from it;
## Main View (_show_main_frame) ends it.
var _world_hold := {}

func _world_hold_applies() -> bool:
	if _world_hold.is_empty() or not overview or not is_instance_valid(host): return false
	# Another tab, window size or area ends it for good: it never revives.
	if _world_hold.tab != host.workspace_layout.active or _world_hold.size != size or content_rect() != _world_hold.area:
		_world_hold = {}
		return false
	return true

## An instant way back into Main View (show_main's `settle_world`): the page
## and lens the 3D world showed, seen from Main View's camera, easing into
## Main View's by `weight` over a Zoom To Main's time ({page, lens, weight,
## tab, size}), or empty. The camera and input are Main View's at once; the
## detent snapped the page and lens instead (153-180 px after a navigated
## Cmd+B). Main View's own refreshes keep it; another tab or window size, a
## Zoom To Main or leaving Main View (_hold_world_settle keeps it as
## _world_hold) ends it.
var _world_settle := {}
var _world_settle_tween: Tween

func _world_settle_applies() -> bool:
	if _world_settle.is_empty() or overview or not is_instance_valid(host): return false
	if _world_settle.tab != host.workspace_layout.active or _world_settle.size != size:
		_end_world_settle()
		return false
	return true

## The world on screen for _settle_world_from: its page, lens and camera.
func _world_shown() -> Dictionary:
	var lens := world_main_frame()
	return {"page": _page_of(content_rect(), sheet_page_region()),
			"lens": {"center": lens.center, "zoom": lens.zoom},
			"camera": {"center": world_camera_center(), "zoom": world_camera_zoom()}}

## Starts the settle from `shown` (_world_shown before the camera landed):
## the 3D world eases from `shown` into Main View's page, lens and camera
## while Main View's input and navigation are already at rest.
func _settle_world_from(shown: Dictionary) -> void:
	_world_settle = {}
	_end_world_settle()
	var page: Dictionary = shown.page
	var lens: Dictionary = shown.lens
	var camera: Dictionary = shown.camera
	var main := main_frame()
	var target_page := _page_of(content_rect(), viewport_content_rect())
	if Vector2(page.origin).is_equal_approx(target_page.origin) \
			and Vector2(page.size).is_equal_approx(target_page.size) \
			and Vector2(lens.center).is_equal_approx(main.center) \
			and is_equal_approx(float(lens.zoom), float(main.zoom)) \
			and Vector2(camera.center).is_equal_approx(navigation_center) \
			and is_equal_approx(float(camera.zoom), navigation_zoom):
		return
	_world_settle = {"page": page, "lens": lens, "camera": camera, "weight": 0.0,
			"tab": host.workspace_layout.active, "size": size}
	_refit_world()
	if not is_inside_tree(): return
	_world_settle_tween = create_tween()
	_world_settle_tween.tween_method(_step_world_settle, 0.0, 1.0, _inspection.seconds())
	_world_settle_tween.finished.connect(_end_world_settle)

## One step of the settle at `progress`: only the world refits; the camera,
## layout and navigation stay.
func _step_world_settle(progress: float) -> void:
	if not _world_settle_applies(): return
	_world_settle.weight = _inspection.weight(progress)
	_refit_world()

## Captures the settled world on screen before `overview` turns true, then
## clears _world_settle so _apply_world_hold can bind _world_hold to Overview's
## content_rect().
func _take_world_settle() -> Dictionary:
	if not _world_settle_applies(): return {}
	var world := _world_page_and_lens()
	world.camera = {"center": world_camera_center(), "zoom": world_camera_zoom()}
	_world_settle = {}
	_end_world_settle()
	return world

## Installs `held` (from _take_world_settle) once `overview` is true, keeping
## the page, lens and world camera as shown.
func _apply_world_hold(held: Dictionary) -> void:
	if held.is_empty(): return
	navigation_center = Vector2(held.camera.center)
	navigation_zoom = float(held.camera.zoom)
	_world_hold = {"page": held.page, "lens": held.lens,
			"tab": host.workspace_layout.active, "size": size, "area": content_rect()}

func _end_world_settle() -> void:
	if _world_settle_tween != null:
		_world_settle_tween.kill()
		_world_settle_tween = null
	if _world_settle.is_empty(): return
	_world_settle = {}
	_refit_world()

func _refit_world() -> void:
	if not _world_reads_page(): return
	host.world.sync_sheet_window()
	host.world._apply_camera_fx()

## The blend's eased progress into Main View's page and lens. A Cmd+B during
## the zoom restarts it from the world on screen (`weight` there).
func _world_blend_weight() -> float:
	var from := float(_main_zoom.world_from.get("weight", 0.0))
	if from >= 1.0: return 1.0
	return clampf((float(_main_zoom.get("weight", 0.0)) - from) / (1.0 - from), 0.0, 1.0)

## `world` (as _world_page_and_lens) seen from a camera `step` further on, so
## the wall and scenery stay where they are.
static func _world_moved(world: Dictionary, step: Vector2) -> Dictionary:
	return {"page": {"origin": Vector2(world.page.origin) + step, "size": world.page.size},
			"lens": {"center": Vector2(world.lens.center) + step, "zoom": world.lens.zoom}}

## Whether a 3D world fits its page and lens to this view
## (TerminalWorld._sheet_window and _navigation_frame_inputs).
func _world_reads_page() -> bool:
	return is_instance_valid(host) and "world" in host and is_instance_valid(host.world) and host.world.has_method("sync_sheet_window")

## The page and lens the 3D world shows now (see _world_before_main).
func _world_page_and_lens() -> Dictionary:
	var lens := world_main_frame()
	return {"page": _page_of(content_rect(), sheet_page_region()), "lens": {"center": lens.center, "zoom": lens.zoom}}

## TerminalWorld._sheet_window's page for the area laid out (`retained`)
## measured against `visible`: its origin and size in layout pixels.
func _page_of(retained: Rect2, visible: Rect2) -> Dictionary:
	return {"origin": retained.position - visible.position, "size": retained.size + size - visible.size}

## The inverse of _page_of for the area laid out now: the region that
## measures it as `page`.
func _region_showing(page: Dictionary) -> Rect2:
	var retained := content_rect()
	return Rect2(retained.position - Vector2(page.origin), retained.size + size - Vector2(page.size))

## A Zoom To Main from carried navigation at `progress` (eased `weight`):
## the camera moves in layout coordinates while the content transform blends
## into Main View's, so the world lands on Main View's camera. Returns the
## navigation camera (center, zoom).
func _carried_zoom_sample(progress: float, weight: float) -> Vector3:
	var land := _carried_landing()
	var from: Dictionary = _main_zoom.carried
	if not _main_zoom.has("lens_from"): _main_zoom.lens_from = world_main_frame()
	# The lens lands on Main View's as the world sees it there: the held
	# camera, else the landing camera through its content transform.
	var lens: Dictionary = _main_zoom.lens_from
	var to := {"center": Vector2(land.center) * float(land.scale) + Vector2(land.offset), "zoom": float(land.zoom) / float(land.scale)}
	_main_zoom.lens = {"center": Vector2(lens.center).lerp(to.center, weight), "zoom": lerpf(float(lens.zoom), to.zoom, weight)}
	_carried = {"offset": Vector2(from.offset).lerp(land.offset, weight), "scale": lerpf(float(from.scale), float(land.scale), weight)}
	return _inspection.sample(_main_zoom.start_center, _main_zoom.start_zoom, land.center, land.zoom, progress)

## Where a Zoom To Main from carried navigation lands: navigation's layout
## camera ({center, zoom}) and the content transform ({offset, scale}) that
## Main View shows there, so the world camera (world_camera_center) lands
## where Main View holds it: the held camera, or a follow's camera at rest.
func _carried_landing() -> Dictionary:
	var goal := _main_zoom_goal()
	var layout: Dictionary = goal.get("slid", goal) if goal.has("sheet_offset") else goal
	var landing := {"center": Vector2(layout.center), "zoom": float(layout.zoom), "offset": goal.get("sheet_offset", Vector2.ZERO), "scale": 1.0}
	# The held camera, unless the zoom lands on another area.
	if _hold_applies() and _landing_content_rect() == content_rect():
		var held := Vector3(_camera_hold.center.x, _camera_hold.center.y, _camera_hold.zoom)
		var content: Vector3 = Layout._core().held_camera_content(held, Vector3(landing.center.x, landing.center.y, landing.zoom))
		landing.offset = Vector2(content.x, content.y)
		landing.scale = content.z
	return landing

## The docks just changed in Main View, before the camera follows: a 3D
## world showing another owner's fixed area holds its camera (see
## _camera_hold). A camera at rest that lands at rest again has nothing to
## hold: the tiles slide (tile_slide).
func _hold_camera_for_docks() -> void:
	if _camera_held() or overview or not is_instance_valid(host) or not _world_slides_sheet(): return
	if not _shows_fixed_area(): return
	if _rests_locally(navigation_center, navigation_zoom):
		var landing: Dictionary = workspace_region().fit(content_rect())
		if _rests_locally(landing.center, float(landing.zoom)): return
	_camera_hold = {"center": navigation_center, "zoom": navigation_zoom, "tab": host.workspace_layout.active, "size": size,
			"area": content_rect()}

## Ends _camera_hold. A camera still showing the held view takes the
## content's transform over, so nothing on screen moves: overview, a graph
## frame or an adaptive takeover starts from the view as shown. Navigation
## that already framed the view (_begin_navigation) and Main View framing
## afresh set the camera themselves.
func _release_camera_hold() -> void:
	if not _camera_hold.is_empty() and sheet_scale > 0.0 and navigation_center.is_equal_approx(_camera_hold.center) \
			and is_equal_approx(navigation_zoom, _camera_hold.zoom):
		navigation_center = (navigation_center - sheet_offset) / sheet_scale
		navigation_zoom *= sheet_scale
		sheet_offset = Vector2.ZERO
	_camera_hold = {}
	_carried = {}
	sheet_scale = 1.0

## Navigation leaves Main View under a held camera: it carries the content
## transform (_carried). A camera still at the held view moves to layout
## coordinates first; the world sees it where it was.
func _carry_camera_hold() -> void:
	if not _carried.is_empty(): return
	if not _hold_applies() or not _world_slides_sheet() or is_equal_approx(sheet_scale, 1.0) and sheet_offset == Vector2.ZERO:
		_release_camera_hold()
		return
	if sheet_scale > 0.0 and navigation_center.is_equal_approx(_camera_hold.center) and is_equal_approx(navigation_zoom, _camera_hold.zoom):
		navigation_center = (navigation_center - sheet_offset) / sheet_scale
		navigation_zoom *= sheet_scale
	_carried = {"offset": sheet_offset, "scale": sheet_scale}
	sheet_offset = Vector2.ZERO
	sheet_scale = 1.0

## Main View shows another owner's area, fixed in size: the docks do not
## reflow it.
func _shows_fixed_area() -> bool:
	if not is_instance_valid(host) or not "session_backend" in host or not "workspace_layout" in host: return false
	var backend: Object = host.session_backend
	return backend != null and backend.has_method("size_owner") and backend.size_owner(host.workspace_layout.active) == "other"

## The region a 3D world measures its sheet's page against
## (TerminalWorld._sheet_window): Main View's region; for another owner's
## fixed area, the same region without the docks, so the page on the wall
## does not change when they show or hide. Zoomed out, the region the shared
## layout keeps (_layout_region): a toggle there resizes the page only once
## Main View takes the docks' area, together with the layout and the lens.
func sheet_page_region() -> Rect2:
	if _shows_fixed_area(): return _region_for_docks(Vector4.ZERO, _page_region).rect()
	if _main_zoom.has("world_from"):
		# Blending into Main View's page (_world_before_main): the region that
		# measures the area laid out now as that page.
		var from: Dictionary = _main_zoom.world_from.page
		var to := _page_of(_landing_content_rect(), viewport_content_rect())
		var weight := _world_blend_weight()
		return _region_showing({"origin": Vector2(from.origin).lerp(to.origin, weight), "size": Vector2(from.size).lerp(to.size, weight)})
	if _world_settle_applies():
		var from: Dictionary = _world_settle.page
		var to := _page_of(content_rect(), viewport_content_rect())
		var weight := float(_world_settle.weight)
		return _region_showing({"origin": Vector2(from.origin).lerp(to.origin, weight), "size": Vector2(from.size).lerp(to.size, weight)})
	if _world_hold_applies(): return _region_showing(_world_hold.page)
	return _layout_region().rect() if overview else viewport_content_rect()
var _page_region := preload("res://scenes/WorkspaceRegion.gd").new()

## The sheet offset as drawn: Main View only. Navigation that starts mid-slide
## moves the camera to the point on screen (see _begin_navigation) and drops
## the offset in the same frame, before any refresh.
func drawn_sheet_offset() -> Vector2:
	if _carrying(): return _carried.offset
	return sheet_offset if not overview or _main_zoom.get("follows", false) else Vector2.ZERO

# A side panel toggle while navigated keeps the camera's area; see CameraDockHold.
var _camera_docks := preload("res://scenes/CameraDockHold.gd").new()
var _camera_region := preload("res://scenes/WorkspaceRegion.gd").new()
var _layout_docks_region := preload("res://scenes/WorkspaceRegion.gd").new()

func set_slide_insets(value: Variant) -> void:
	# Navigated, Main View does not follow the panels, except as a Zoom To
	# Main's destination.
	if overview and not _main_zoom.get("follows", false): value = null
	if _slide_insets == value: return
	if value == null: _slide_from = {}
	elif _slide_insets == null: _slide_from = _slide_start(value)
	_slide_insets = value
	# A Zoom To Main that follows the docks shows its tiles sliding too.
	if is_inside_tree() and (not overview or _main_zoom.get("follows", false)):
		_queue_dock_refresh(false)

func set_dock_insets(value: Vector4) -> void:
	if dock_insets.is_equal_approx(value): return
	var zooming := overview and _zooming_to_main()
	var before: Dictionary = _main_zoom_goal() if zooming else {}
	var world: Dictionary = _world_page_and_lens() if zooming and _main_zoom.has("world_from") else {}
	if zooming:
		# The slide starts at the zoom's destination as it is now.
		_shown_main = {"center": before.center, "zoom": before.zoom, "content": content_rect().position}
		if _slide_insets == null: _slide_insets = dock_insets
		_main_zoom.follows = true
	# A reversed slide continues from the frame on screen.
	if _slide_insets != null: _slide_from = _slide_start(_slide_insets)
	dock_insets = value
	_hold_camera_for_docks()
	if zooming: _follow_toggle_into_main_zoom(before, world)
	cancel_tile_resize()
	# A dock changes the usable area, not the viewport. Preserve a navigated
	# camera, including the projection taken over from adaptive zoom. During a
	# Zoom To Main the slide's first frame joins this refresh.
	_queue_dock_refresh(not overview, zooming)

## Side panels are about to show or hide.
func hold_camera_docks() -> void:
	# A Zoom To Main takes the docks' new area at once, as Main View does.
	var navigated := overview and not _zooming_to_main()
	_camera_docks.hold(navigated, dock_insets, navigation_center, navigation_zoom, host.workspace_layout.active)

## The docks changed during a Zoom To Main: the shared layout reflowed into
## their new area, and Main View, the zoom's destination, slid to keep that
## content where it was (`before`). Move the zoom's start and its current
## frame with it, so nothing jumps, and let the zoom land on Main View as
## the panels slide; neither animation outlasts its own deadline.
## The 3D world's page and lens blend on into Main View's from where they
## showed (`world`, before the toggle), seen past the camera's shift.
func _follow_toggle_into_main_zoom(before: Dictionary, world := {}) -> void:
	# Carried navigation samples its landing afresh each frame.
	if _main_zoom.has("carried"): return
	var after := _main_zoom_goal()
	var same_zoom := is_equal_approx(float(after.zoom), float(before.zoom))
	var shift: Vector2 = Vector2(after.center) - Vector2(before.center) if same_zoom else Vector2.ZERO
	if not world.is_empty():
		_main_zoom.world_from = _world_moved(world, shift)
		_main_zoom.world_from.weight = float(_main_zoom.get("weight", 0.0))
	if not same_zoom: return
	_main_zoom.start_center += shift
	navigation_center += shift
	sheet_offset = after.get("sheet_offset", Vector2.ZERO)
	if is_instance_valid(host): _apply_navigation()

## The area the navigation camera frames: the workspace region, except that a
## navigated view keeps its pre-toggle docks until the next input.
func camera_region(typing: bool) -> RefCounted:
	var docks: Vector4 = _camera_docks.insets(dock_insets, typing, overview, navigation_center, navigation_zoom, host.workspace_layout.active)
	var region := workspace_region()
	if docks == dock_insets: return region
	var delta := docks - dock_insets
	_camera_region.configure(region.viewport_size, region.insets + Vector4(delta.x, delta.z, delta.y, delta.w))
	return _camera_region

## The workspace region the shared layout is offered: a navigated view keeps
## its pre-toggle docks until it returns to Main View.
func _layout_region() -> RefCounted:
	var region := workspace_region()
	# Main View takes the docks' area; reading it releases nothing.
	var docks: Vector4 = dock_insets if _reading_landing else _camera_docks.layout_insets(dock_insets, overview, host.workspace_layout.active)
	if docks == dock_insets: return region
	var delta := docks - dock_insets
	_layout_docks_region.configure(region.viewport_size, region.insets + Vector4(delta.x, delta.z, delta.y, delta.w))
	return _layout_docks_region

## Where the last refresh showed Main View, for a slide to continue from.
## The placement is measured from the corner the docks at `visual` leave, the
## corner the slide's first frame rides, so that frame is the one on screen
## even when Main View was entered after the docks were reserved.
func _slide_start(visual: Vector4) -> Dictionary:
	var shown: Dictionary = _shown_main if not _shown_main.is_empty() else main_frame().get("slid", main_frame())
	var placement: Vector3 = Layout._core().dock_slide_placement(Vector3(shown.center.x, shown.center.y, shown.zoom),
			shown.get("content", Vector2.ZERO), size, _slide_corner(visual))
	# Where the tiles are drawn now: a Zoom To Main can have moved the sheet
	# offset and the camera by the same step since the last refresh.
	var area := _last_shown_area
	area.position += drawn_sheet_offset()
	return {"visual": visual, "placement": placement, "area": area}

## The top-left corner of the area the docks leave while their edges are at
## `visual` (screen).
func _slide_corner(visual: Vector4) -> Vector2:
	return workspace_region().rect().position + Vector2(visual.x - dock_insets.x, visual.z - dock_insets.z)

func workspace_region() -> RefCounted:
	return _region_for_docks(dock_insets, _region)

## `region` configured for this view's chrome and `docks` (as dock_insets).
func _region_for_docks(docks: Vector4, region: RefCounted) -> RefCounted:
	var top := _foreground_rect().position.y
	for chrome in [tab_bar, toolbar]:
		if chrome != null and chrome.is_visible_in_tree():
			top = maxf(top, chrome.get_global_rect().end.y - global_position.y)
	var reserved := Vector4(docks.x, top + docks.z, docks.y, docks.w)
	region.configure(size, reserved)
	return region

func viewport_content_rect() -> Rect2:
	return workspace_region().rect()

## Main View this window offers when it sizes the shared layout, in whole
## logical pixels.
##
## The active Android client reflows the shared layout into the space above
## its keyboard and accessory bar, just as a window resize does.
func window_fit_rect() -> Rect2:
	return _layout_region().layout_rect()


func content_rect() -> Rect2:
	return host.session_backend.content_rect(host, viewport_content_rect())


## Keeps part of a window's drag handle inside the frame and its header below
## the tab bar.
##
## A pointer drag supplies the visible canvas bounds, so pan/zoom never turns
## the main-area border into a barrier. Bodies may extend outside.
func reachable_rect(key: String, rect: Rect2, bounds := Rect2()) -> Rect2:
	var unconstrained := not bounds.has_area() and is_overview()
	if not bounds.has_area() and not unconstrained:
		bounds = workspace_region().rect()
		if host.session_backend.is_remote and host.session_backend.authoritative():
			bounds = content_rect()
	var pane: Control = panes.get(key)
	var controls := 180.0
	if pane != null:
		controls = pane.header.get_combined_minimum_size().x - pane \
				.handle \
				.get_combined_minimum_size() \
				.x
	return ScenePanePhysics.constrain_floating(rect, bounds, unconstrained, controls)


func set_window_rect(key: String, rect: Rect2, resizing := false) -> void:
	var group: Dictionary = host.workspace_layout.tab(host.workspace_layout.containing(key))
	var item := Layout.find(group.get('tree', { }), key)
	if item.is_empty():
		return
	rect.size = rect.size.max(Vector2(320, 200))
	# Terminal sizing follows the requested rectangle, not a container preview.
	if resizing:
		host.session_backend.resize_pane(host, key, rect)
	if moving != key and not is_overview() and not item.get("stashed", false) and not resizing:
		rect = reachable_rect(key, rect)
	item.rect = rect
	# A resize is not a drop. Reclassifying by the new center can unstash or
	# re-tile a floating pane as soon as its edge crosses the Main boundary.
	if moving != key and not resizing:
		Layout.place(group.tree, key, rect, content_rect())
	if moving == key and not resizing: _held_mapping = _held_drag_mapping()
	refresh()


## Camera notices so far: the drawn projection moved this many times.
var _projection_serial := 0
## _held_drag_mapping() when the pointer last placed the moving window.
var _held_mapping: Array = []

## What maps the held pointer onto the layout: the moving window, the sheet
## offset, the docks' area and the camera.
func _held_drag_mapping() -> Array:
	return [moving, drawn_sheet_offset(), drawn_sheet_scale(), content_rect(), _projection_serial]

## The sheet moved under a held pane drag (a Cmd+B slide: Main View's sheet
## offset, the docks' area, or Flat 2D's camera): put the window back under
## the pointer. Normal drag motion places it with the current mapping, so
## this does nothing then.
func _follow_held_drag() -> void:
	if moving.is_empty() or not panes.has(moving) or _held_drag_mapping() == _held_mapping: return
	panes[moving].follow_held_pointer()


## A window edge is being dragged: its rectangle is still a preview.
func resizing_window() -> bool:
	return panes.values().any(func(pane: Control) -> bool: return pane._resizing)


## What a held gesture on `tab` (a tab dictionary, which need not be in
## workspace_layout any more) is editing, as owner layout fields:
## {"windows": [keys whose rect it edits], "fields": [names]}; empty when
## nothing is held.
func held_layout(tab: Dictionary) -> Dictionary:
	return held_fields(tab, panes, tile_resize, moving)


## See held_layout(). A pane drag holds that window and the physics anchor,
## a pane resize that window, a divider drag the tiles, a tile move its
## window, the tiles and the anchor.
static func held_fields(tab: Dictionary, held_panes: Dictionary, divider: Dictionary, moved: String) -> Dictionary:
	var keys: Array[String] = Layout.keys(tab.get("tree", {}))
	var windows: Array[String] = []
	var fields: Array[String] = []
	if not divider.is_empty() and int(divider.get("tab", -1)) == int(tab.get("id", -2)): fields.append("tiles")
	if not moved.is_empty() and moved in keys:
		windows.append(moved)
		fields.append_array(["tiles", "physics_anchor"])
	for key in held_panes:
		var pane: Object = held_panes[key]
		if key not in keys or not (pane._dragging or pane._resizing): continue
		if key not in windows: windows.append(key)
		if pane._dragging: fields.append("physics_anchor")
	var unique: Array[String] = []
	for field in fields:
		if field not in unique: unique.append(field)
	fields = unique
	return {} if windows.is_empty() and fields.is_empty() else {"windows": windows, "fields": fields}


func raise_window(key: String) -> void:
	for other_key in panes:
		if other_key != key:
			var other: Control = panes[other_key]
			if is_instance_valid(other) and other.get("presentation_mode") == true and other.has_method("_cancel_presentation_focus"):
				other._cancel_presentation_focus()
	if not _expansion_key.is_empty() and key in _main_tiles: key = _expansion_key
	elif panes.has(_pane_zoom.raised()): key = _pane_zoom.raised()
	if panes.has(key) and panes[key].get_index() != canvas_root.get_child_count() - 1:
		canvas_root.move_child(panes[key], canvas_root.get_child_count() - 1)


## A resize target may extend into empty canvas, but never across another
## pane's content. In empty gaps prefer the closest edge, then the front pane.
func resize_window_at(point: Vector2, touch := false) -> String:
	var over := window_at(point)
	if not over.is_empty():
		var pane: Control = panes[over]
		return over if pane._edge_at(pane.get_transform().affine_inverse() * point, touch) != Vector2.ZERO else ""
	if not touch:
		if not agent_links.editing: return ""
		var focused: Control = panes.get(host.pane_focus)
		if is_instance_valid(focused) and focused.visible and focused._edge_at(focused.get_transform().affine_inverse() * point) != Vector2.ZERO:
			return focused.key
		return ""
	var closest := ""
	var distance := INF
	var screen := window_point(point)
	for index in range(canvas_root.get_child_count() - 1, -1, -1):
		var child := canvas_root.get_child(index)
		if not _is_current_pane(child) or not child.visible: continue
		var local: Vector2 = child.get_transform().affine_inverse() * point
		if child._edge_at(local, true) == Vector2.ZERO: continue
		var edge: Vector2 = child.get_transform() * local.clamp(Vector2.ZERO, child.size)
		var candidate := screen.distance_to(window_point(edge))
		if candidate < distance:
			distance = candidate
			closest = child.key
	return closest


## The canvas also contains overlays and can still hold a retired pane until frame end.
func _is_current_pane(child: Node) -> bool:
	return "key" in child and panes.get(child.key) == child


func _pane_order_changed() -> void:
	_pane_members_dirty = true


func _capture_pane_scene() -> int:
	if _pane_members_dirty:
		if not canvas_root.child_order_changed.is_connected(_pane_order_changed):
			canvas_root.child_order_changed.connect(_pane_order_changed)
		var layers: Array[Control] = []
		for child in canvas_root.get_children():
			if _is_current_pane(child): layers.append(child)
		_pane_scene.set_members(layers)
		_pane_members_dirty = false
	return _pane_scene.capture(canvas_root.is_inside_tree() and canvas_root.get_viewport().gui_snap_controls_to_pixels)


## Use the same sheet coordinates and stacking rules as status attachments.
func window_at(point: Vector2) -> String:
	_capture_pane_scene()
	var picked := _pane_scene.pick(point)
	if not _expansion_key.is_empty() and picked != _expansion_key and picked in _main_tiles:
		return ""
	return picked


func show_drop(zone: Dictionary) -> void:
	if zone.is_empty():
		clear_layout_preview()
	drop_hint.visible = not zone.is_empty()
	if zone.is_empty():
		return
	drop_hint.position = zone.rect.position
	drop_hint.size = zone.rect.size
	hint_text.text = zone.get('label', 'Join workspace')


func toggle_tiling() -> void:
	var group: Dictionary = host.workspace_layout.tab(host.workspace_layout.active)
	if group.is_empty():
		return
	var tree: Dictionary = group.tree
	if tree.get("tiling", false):
		for key in pane_rects:
			Layout.find(tree, key)["rect"] = pane_rects[key]
	tree["tiling"] = not tree.get("tiling", false)
	if tree.tiling:
		for item in Layout.windows(tree):
			item.erase("graph_floating")
	refresh()
	host.session_backend.set_tiling(host, tree.tiling)


func balance_tile_sizes() -> void:
	if not _main_tiles.is_empty(): resize_to_fit_main(_main_tiles[0])


func resize_to_fit_main(key := "") -> void:
	if host.layout_transaction or not tile_resize.is_empty() or not moving.is_empty() or not host.application.drag.is_empty():
		return
	if key.is_empty(): key = host.pane_focus
	var group: Dictionary = host.workspace_layout.tab(host.workspace_layout.active)
	var item := Layout.find(group.get("tree", {}), key)
	if item.is_empty() or not item.get("shown", true): return
	if not Layout.resize_to_fit_main(group.tree, key, content_rect(), group.get("focused", "")): return
	anchor_physics_pane(key)
	refresh()
	host.session_backend.commit_workspace(host)
	host.ui_changed.emit()


func split_window(axis: String, beside := "", before := false) -> void:
	if (
		not axis in ["h", "v"] or not tile_resize.is_empty()
		or not moving.is_empty() or not host.application.drag.is_empty()
	):
		return
	var group: Dictionary = host.workspace_layout.tab(host.workspace_layout.active)
	if group.is_empty():
		return
	if beside.is_empty():
		beside = host.pane_focus
	var focused := Layout.find(group.tree, beside)
	if focused.is_empty() or not focused.get("shown", true):
		return
	# The same command splits managed tiles or spawns a floating neighbor.
	# Preserve stashed/group-floating placement and the tab's selected mode.
	host.create_terminal_window(beside, axis, before)


## Zooms out just far enough to show every pane of the tab; again, back to
## the view before.
func toggle_fit_all() -> void:
	var tree: Dictionary = host.workspace_layout.tab(host.workspace_layout.active).get("tree", {})
	var bounds := Rect2()
	for key in Layout.keys(tree, true):
		if not pane_rects.has(key): continue
		bounds = pane_rects[key] if bounds.size == Vector2.ZERO else bounds.merge(pane_rects[key])
	if bounds.size == Vector2.ZERO: return
	var target := fit_frame(bounds, viewport_content_rect(), size, 0.92)
	target.main = false
	_toggle_fit_frame("*all", bounds, target)


func show_overview() -> void:
	_fit_return = { }
	_cancel_main_magnet()
	var region := overview_region()
	navigation_center = region.get_center()
	navigation_zoom = minf(size.x / region.size.x, size.y / region.size.y)
	enter_overview()
	_apply_navigation()
	refresh()


## Overview chosen outright, not reached by panning: typing keeps it.
func enter_overview() -> void:
	var held := _take_world_settle()
	overview = true
	_apply_world_hold(held)
	_departure_zoom = NAN
	_carry_camera_hold()


## A wheel, pinch, keyboard zoom or fit changed the scale on purpose: even
## zooming back to the departure scale is no longer a pan-only excursion.
func _zoomed_by_user() -> void:
	_departure_zoom = NAN


func _begin_navigation() -> void:
	if overview:
		return
	navigation_center = canvas_point_at(size * 0.5)
	navigation_zoom = (host.world._navigation_camera_zoom() if uses_navigation_camera() else host.world.fx_cam_zoom * host.world.gesture_zoom) if host.world != null else 1.0
	# A held camera's content scale becomes the navigation camera's: the view
	# stays as shown while the content returns to the sheet's own scale.
	navigation_zoom *= drawn_sheet_scale()
	_leave_main(navigation_zoom)
	_apply_navigation()


## Navigation (a pan, gesture or focus reveal) leaves Main View; `departure`
## is the zoom it leaves at. Already in Overview, the excursion keeps its kind.
## Overview chosen outright uses `enter_overview()`.
func _leave_main(departure: float) -> void:
	if not overview: _departure_zoom = departure
	var held := _take_world_settle()
	overview = true
	_apply_world_hold(held)
	_carry_camera_hold()


## Store intentional navigation, never an in-flight camera sample. Keeping it on
## the tab also carries the view with a reordered or detached workspace.
func save_navigation() -> void:
	var group: Dictionary = host.workspace_layout.tab(host.workspace_layout.active)
	if not group.is_empty():
		var center := navigation_center - inset_shift / maxf(navigation_zoom, .01)
		var navigation := {
			"overview": overview,
			"center": [center.x, center.y],
			"zoom": navigation_zoom,
			# A pan-only excursion still returns to Main on typing after a tab
			# switch or reconnect.
			"pan_only": _main_nav.is_pan_only(overview, navigation_zoom, _departure_zoom),
		}
		if group.get("navigation") != navigation:
			group.navigation = navigation
			navigation_changed.emit()


## A pause with a button/finger still held is not the end of navigation.
## Tab flights only interpolate presentation; their saved destination is ready.
func navigation_in_progress() -> bool:
	return (
		_navigation_drag or not moving.is_empty()
		or (is_instance_valid(mobile_pointer) and not mobile_pointer.gestures.fingers.is_empty())
		or (_inspect_tween != null and _inspect_tween.is_running())
	)


func restore_navigation(tab_id: int) -> void:
	# Ends the old tab's zoom, its status strip motion and a fit's held frame.
	_cancel_main_magnet()
	# The cancel ran with this tab already active: what it held is the old
	# tab's world.
	_world_hold = {}
	_end_world_settle()
	_pinch_anchor = Vector2.INF
	_fit_return = { }
	var saved: Dictionary = host.workspace_layout.tab(tab_id).get("navigation", { })
	overview = saved.get("overview", false)
	# Another tab's camera, or this one's on return, is framed afresh.
	_release_camera_hold()
	_departure_zoom = NAN
	# A new tab starts at the same fitted Main View as Cmd+Enter, including
	# when the owner's sheet differs from this frontend's viewport.
	var main := main_frame()
	if not overview:
		_show_main_frame(main)
		return
	sheet_offset = Vector2.ZERO
	var center: Array = saved.get("center", [main.center.x, main.center.y])
	navigation_zoom = saved.get("zoom", main.zoom)
	if saved.get("pan_only", false): _departure_zoom = navigation_zoom
	navigation_center = Vector2(center[0], center[1]) + inset_shift / maxf(navigation_zoom, .01)


func _apply_navigation() -> void:
	save_navigation()
	if host.world != null:
		host.world._apply_camera_fx()
		update_raster_region()


## Android's keyboard and compact chrome moved this view's edges from
## `previous`. Navigated content keeps its place on screen; Main View refits.
## The resize refits the camera, and saved navigation already omits the shift.
func keep_screen_position(previous: Rect2) -> void:
	var shift := get_global_rect().get_center() - previous.get_center()
	inset_shift += shift
	if overview: navigation_center += shift / maxf(navigation_zoom, .01)


func pan_workspace(delta: Vector2, at: Vector2) -> void:
	begin_navigation_render()
	# Read the point under the fingers from the frame on screen, before Main
	# View's camera (typing framing, a Cmd+B slide's sheet offset) hands over to
	# navigation; that handover matches the old camera only at the view's centre.
	var grabbed := canvas_point_at(at)
	_begin_magnetic_navigation()
	var before := canvas_point_at(at)
	var after := canvas_point_at(at + delta)
	# The handover's error at the fingers, then the pan itself.
	navigation_center += after - before + grabbed - before
	_apply_navigation()
	_magnetize_navigation()


func pinch_workspace(previous_center: Vector2, center: Vector2, factor: float) -> void:
	if not is_finite(factor) or factor <= 0.0:
		return
	begin_navigation_render()
	# Direct manipulation: retain the sheet point under the old centroid at the
	# new centroid after scaling, then apply the same Main detent as pan/wheel.
	# Before the handover to navigation; see pan_workspace.
	var anchor := canvas_point_at(previous_center)
	_begin_magnetic_navigation()
	navigation_zoom = clampf(navigation_zoom * factor, 0.05, 6.0)
	if _main_nav.changes_zoom(factor): _zoomed_by_user()
	# Only update the camera for the anchor calculation. Allocate and draw once
	# after both zoom and translation have been resolved.
	if host.world != null: host.world._apply_camera_fx()
	navigation_center += anchor - canvas_point_at(center)
	_apply_navigation()
	_magnetize_navigation()


func zoom_workspace(factor: float, at: Vector2) -> void:
	_zoom_about(factor, at, true)


## `magnetize` false leaves the Main detent to the caller: an eased wheel notch
## knows its destination and decides once, instead of sticking then jumping.
func _zoom_about(factor: float, at: Vector2, magnetize: bool) -> void:
	if not is_finite(factor) or factor <= 0.1 or factor > 10.0:
		return
	begin_navigation_render()
	# Before the handover to navigation; see pan_workspace.
	var anchor := canvas_point_at(at)
	_begin_magnetic_navigation()
	navigation_zoom = _main_nav.clamp_zoom(navigation_zoom * factor)
	if _main_nav.changes_zoom(factor): _zoomed_by_user()
	if host.world != null: host.world._apply_camera_fx()
	# Keep the point under the fingers fixed instead of snapping to Main View.
	navigation_center += anchor - canvas_point_at(at)
	_apply_navigation()
	if magnetize:
		_magnetize_navigation()
	else:
		_main_nav.release_detent()


func _cancel_main_magnet() -> void:
	_main_nav.release_detent()
	_cancel_inspect()


func _cancel_inspect() -> void:
	_claim_on_main = false
	_end_fit_reflow()
	overview_fade = 1.0
	if _inspect_tween != null:
		_inspect_tween.kill()
		_inspect_tween = null
		_status_motion = {}
		_status_layout_snapshot.clear()
		_invalidate_headers()
	# The world blending into Main View stays as shown (_world_hold).
	var world: Dictionary = _world_page_and_lens() if overview and _main_zoom.has("world_from") else {}
	# A zoom that followed the docks drew a 3D sheet offset; the camera takes
	# it over so the view stays where it is.
	if overview and _main_zoom.get("follows", false):
		if not world.is_empty(): world = _world_moved(world, -sheet_offset)
		navigation_center -= sheet_offset
		sheet_offset = Vector2.ZERO
	_main_zoom = {}
	if not world.is_empty() and is_instance_valid(host):
		_world_hold = world
		_world_hold.tab = host.workspace_layout.active
		_world_hold.size = size
		_world_hold.area = content_rect()


## Move the displayed framing into navigation before the next camera update.
## Comparing the same sheet span preserves the world's authored perspective.
func _take_over_adaptive_navigation() -> void:
	var world: Node = host.world
	if world == null or not world.has_method("take_over_adaptive_camera") or not world.take_over_adaptive_camera(): return
	var midpoint := size * .5
	var anchor := canvas_point_at(midpoint)
	var span := Vector2(0, 32)
	var shown := view_point(anchor + span).distance_to(view_point(anchor - span))
	var at_main := not overview
	var previous_zoom := navigation_zoom
	var held := _take_world_settle()
	overview = true
	_apply_world_hold(held)
	_carry_camera_hold()
	world._apply_camera_fx()
	var reference := view_point(anchor + span).distance_to(view_point(anchor - span))
	if is_finite(shown) and is_finite(reference) and shown > 0 and reference > 0:
		navigation_zoom *= shown / reference
		world._apply_camera_fx()
		navigation_center += anchor - canvas_point_at(midpoint)
		world._apply_camera_fx()
	_departure_zoom = _main_nav.pan_departure(at_main, previous_zoom, _departure_zoom, navigation_zoom)


func _begin_magnetic_navigation() -> void:
	_fit_return = { }
	_cancel_inspect()
	_take_over_adaptive_navigation()
	# Accumulate finger movement behind the detent so small events can escape it.
	# A new gesture starts from the visible view, never an old hidden offset.
	var held: Dictionary = _main_nav.begin_detent(Time.get_ticks_msec())
	if bool(held.held):
		# The detent was showing Main; the excursion leaves from Main's zoom.
		# The held pose is in the landing area's frame (_magnetize_navigation).
		_leave_main(navigation_zoom)
		navigation_center = Vector2(held.center) + Vector2(_detent_landing().shift)
		navigation_zoom = float(held.zoom)
		_apply_navigation()
	else:
		_begin_navigation()


func _magnetize_navigation() -> void:
	# Compare with the Main View the snap shows, both in its area's frame.
	var landing := _detent_landing()
	var target: Dictionary = landing.main
	var shift: Vector2 = landing.shift
	if not _main_nav.evaluate_detent(navigation_center - shift, navigation_zoom, target.center, float(target.zoom), size):
		return
	show_main(false, true, true)


## Main View as a detent snap shows it (`main`, a camera), and `shift`, how
## far the panes' area corner on screen now is from the one it lands on.
## After a navigated Cmd+B the panes keep the area last applied while Main
## View lands on the docks' new one; the layout keeps each pane's place from
## the corner, as _main_zoom_goal does for a Zoom To Main.
func _detent_landing() -> Dictionary:
	var landing := _landing_content_rect()
	var main := _main_frame_for(landing)
	return {"main": main.get("slid", main), "shift": content_rect().position - landing.position}


## Explicit navigation animates; internal resets and the gesture detent settle immediately.
func fit_to_main_area() -> void:
	var target := main_frame()
	target.main = true
	_toggle_fit_frame("@main", content_rect(), target)


## `settle_world`: an instant way back (the wheel or pinch detent,
## tiling.view main). The camera lands at once; the 3D world eases from what
## it showed into Main View's page and lens (_world_settle).
func show_main(preserve_fit := false, keep_magnet := false, settle_world := false) -> void:
	var shown: Dictionary = _world_shown() if settle_world and overview and _world_reads_page() else {}
	if not preserve_fit:
		_fit_return = { }
	if keep_magnet:
		_cancel_inspect()
	else:
		_cancel_main_magnet()
	if physics_typing:
		_typing_timer.stop()
		_typing_finished()
	overview = false
	_show_main_frame(main_frame())
	save_navigation()
	if host.world != null:
		var state := String(host.world.fx_cfg.behavior["rest_state"])
		host.world.fx_cfg.set_option("state." + state, "camera.zoom", 1.0)
		host.world.fx_last_key = -1e6
		host.world._settle_camera_at_rest()
		host.world._apply_camera_fx()
	# From the camera at rest: the world's own camera has landed too.
	if not shown.is_empty(): _settle_world_from(shown)
	refresh()


## Enough surrounding space to drag a full window beyond any main-area edge.
## Include existing stashes so Overview remains a way to retrieve every window.
func overview_region() -> Rect2:
	var region := Rect2(-canvas_size() * 1.25, canvas_size() * 3.5)
	for rect in pane_rects.values():
		region = region.merge(rect.grow(80))
	return region


## Visible workspace bounds in layout coordinates, not the Main-area frame.
func visible_canvas_rect() -> Rect2:
	var visible := viewport_content_rect()
	var bounds := Rect2(canvas_point_at(visible.position), Vector2.ZERO)
	for corner in [visible.end, Vector2(visible.position.x, visible.end.y), Vector2(visible.end.x, visible.position.y)]:
		bounds = bounds.expand(canvas_point_at(corner))
	return bounds


## Screen pixels to pan this frame while a dragged window's pointer rests in
## the edge band of the visible content, excluding the tab bar. The shared
## `SceneEdgePan` owns the band, dwell and ramp; only the cursor matters,
## never how much of a pane extends offscreen.
func advance_edge_pan(motion: RefCounted, dt: float) -> Vector2:
	return motion.advance(ScreenSpace.into(self, pointer_screen), viewport_content_rect(), dt)


## Follow a dragged window without zooming. Overview is only a fit command,
## not a placement boundary: stop only when the pane reaches the layout limit.
func edge_pan(key: String, pixels: Vector2) -> bool:
	if not pane_rects.has(key): return false
	var local := ScreenSpace.into(self, pointer_screen)
	var shift := canvas_point_at(local + pixels) - canvas_point_at(local)
	var rect: Rect2 = pane_rects[key]
	shift = Layout.clamp_window_position(Rect2(rect.position + shift, rect.size)).position - rect.position
	if shift.length() < .01:
		return false
	begin_navigation_render()
	_fit_return = { }
	_cancel_main_magnet()
	_begin_navigation()
	navigation_center += shift
	_apply_navigation()
	return true


func finish_window_move(key: String, cancel := false) -> void:
	var drop_point: Vector2 = preview_plan.get("point", Vector2.INF)
	var group: Dictionary = host.workspace_layout.tab(host.workspace_layout.containing(key))
	if group.is_empty():
		moving = ""
		return
	if not cancel:
		# Held where shown: mid-slide, drop it without the remaining shift.
		var rect: Rect2 = laid_rect(Layout.find(group.tree, key).get("rect", pane_rects.get(key, Rect2())))
		if not preview_plan.is_empty() and key in preview_plan.incoming:
			group.tree.assign(preview_plan.tree)
		else:
			Layout.place(group.tree, key, rect, content_rect())
	clear_layout_preview()
	moving = ""
	refresh()
	if not cancel:
		host.session_backend.move_pane(host, key, drop_point)


func is_overview() -> bool:
	return (
		overview or (host.world != null and _main_nav.zoomed_out(host.world.fx_cam_zoom * host.world.gesture_zoom))
	)


func preview_window_move(
	key: String,
	rect: Rect2,
	point: Vector2,
	incoming: Dictionary = { },
	placements: Dictionary = {},
	drag_started_outside_main := false,
	live_incoming := false,
) -> Dictionary:
	var group: Dictionary = host.workspace_layout.tab(host.workspace_layout.active)
	var area := content_rect()
	# Mid-slide the pointer is over the tiles as shown: target the tile under
	# it, and drop (move_pane) at that point of the layout.
	var seen := [rect, point, placements]
	point = laid_point(point)
	# Free windows (the carried pane, a transfer's placements) are held where
	# shown; the layout keeps them without the area's remaining shift.
	rect = laid_rect(rect)
	if tile_slide != null and not placements.is_empty():
		var laid := {}
		for member in placements: laid[member] = laid_rect(placements[member])
		placements = laid
	var manual_return := drag_started_outside_main and area.has_point(point)
	if group.is_empty() or (not group.tree.get("tiling", false) and incoming.is_empty() and not manual_return):
		clear_layout_preview()
		return { }
	_preview_args = [key, seen[0], seen[1], incoming, seen[2], drag_started_outside_main, live_incoming]
	if incoming.is_empty():
		incoming = Layout.find(group.tree, key)
	preview_plan = Layout.preview_placement(group.tree, incoming, rect, area, point, placements, manual_return)
	# A local drag already carries its pane. A transfer needs a visible outline
	# even when the destination is floating or outside Main View.
	layout_preview.present(shown_plan(preview_plan), content_rect(), point, key.is_empty() and not live_incoming)
	return preview_plan


## A point among the tiles as shown (the pointer over a sliding Main View),
## in the layout they slide from: TileSlidePath.laid_point.
func laid_point(shown: Vector2) -> Vector2:
	return tile_slide.laid_point(shown) if tile_slide != null and shown.is_finite() else shown


## A free window's rect held where it shows mid-slide (a carried pane, a
## drop), in the layout: without the shift free windows show with.
func laid_rect(shown: Rect2) -> Rect2:
	if tile_slide == null: return shown
	return Rect2(shown.position - tile_slide.floating(Rect2()).position, shown.size)


## `plan` (a placement preview, in the layout) with its outlines where the
## sliding tiles would show it: its own tiles mapped onto the area as shown
## (a proposed split keeps its gap), free windows (the incoming one too,
## back under the pointer) moved with the area.
func shown_plan(plan: Dictionary) -> Dictionary:
	if tile_slide == null or not plan.has("rectangles"): return plan
	var tiles: Array = Layout.tile_keys(plan.tree.get("tiles", { }))
	var tiled := {}
	var floating := {}
	for key in plan.rectangles:
		if key in tiles: tiled[key] = plan.rectangles[key]
		else: floating[key] = plan.rectangles[key]
	var slide: RefCounted = Layout._core().tile_slide(content_rect(), _tile_slide_area, tiled)
	return plan.merged({"rectangles": slide.rects(tiled, floating)}, true)


func clear_layout_preview() -> void:
	preview_plan = { }
	_preview_args = []
	layout_preview.hide()


func begin_navigation_render() -> void:
	# Reuse GPU allocations while input is arriving on touchscreens and desktops.
	navigation_render_until = Time.get_ticks_msec() + 160
	navigation_render_frame = Engine.get_process_frames()
	_navigation_render_timer.start()


func _finish_navigation_render() -> void:
	# A slow phone frame can exceed the quiet-time deadline while the next
	# input sample is already being processed. Keep that frame's allocation.
	if Engine.get_process_frames() <= navigation_render_frame + 1:
		_navigation_render_timer.start()
		return
	navigation_render_until = 0
	update_raster_region()
	for pane in panes.values():
		if pane.visible:
			pane._resize_terminal_preview()


func holding_navigation_render_targets() -> bool:
	return navigation_render_until > 0 and (Time.get_ticks_msec() < navigation_render_until or Engine.get_process_frames() <= navigation_render_frame + 1) and canvas.size.x > 1 and canvas.size.y > 1
