extends SceneTree
## A plain dockable window with a list body stands in for any panel.
class Base extends "res://scenes/DockableWindow.gd":
	var _list := VBoxContainer.new()
	func _create_content() -> Control: return _list
class Glass extends "res://scenes/TranslucentPanelWindow.gd":
	var _list := VBoxContainer.new()
	func _create_content() -> Control: return _list
## Inject the display-server observations while exercising the real title handlers.
class MousePanel extends Base:
	var driver := "macOS"
	var pointer := Vector2.ZERO
	var down := true
	var windows_preview := ""
	func _screen_pointer() -> Vector2: return pointer
	func _left_mouse_down() -> bool: return down
	func _start_desktop_mouse_move(_driver := DisplayServer.get_name()) -> bool:
		return super(driver)
	func _system_window_move() -> void:
		notification(NOTIFICATION_WM_POSITION_CHANGED)
		windows_preview = _native_candidate.get("side", "")
		pointer = _desktop.space.local_to_screen(Vector2(1278, 200))
		down = false
## A band panel, such as the status line or Graffitty messages.
class Band extends Base:
	var default_side := ""
	var default_row := "inner"
	func dock_sides() -> Array[String]: return ["top", "bottom", "left", "right"]
	func default_dock_side() -> String: return default_side
	func default_dock_row() -> String: return default_row
class View extends Control:
	var overview := false
	var tab_bar := Control.new()
	var toolbar: Control
	var insets := Vector4.ZERO
	var camera_travel := Vector4.ZERO
	func set_dock_camera_travel(value: Vector4) -> void: camera_travel = value
	## WorkspaceView.hold_camera_docks: each toggle holds before its insets change.
	var camera_holds: Array[Vector4] = []
	func hold_camera_docks() -> void: camera_holds.append(insets)
	var inset_changes: Array[Vector4] = []
	func _ready() -> void:
		add_child(tab_bar)
		tab_bar.set_anchors_and_offsets_preset(Control.PRESET_TOP_WIDE)
		tab_bar.offset_bottom = 34
	func set_dock_insets(value: Vector4) -> void:
		if value != insets: inset_changes.append(value)
		insets = value
class Host extends Node:
	var session_backend: Node
	var tiling_config := {"gap": 8.0}
	var layout_root := Control.new()
	var workspace_view := View.new()
	func _ready() -> void:
		add_child(layout_root)
		layout_root.set_anchors_and_offsets_preset(Control.PRESET_FULL_RECT)
		layout_root.add_child(workspace_view)
		workspace_view.set_anchors_and_offsets_preset(Control.PRESET_FULL_RECT)
class Space extends "res://scenes/ListDockSpace.gd":
	var test_hosts: Array = []
	func _window_hosts() -> Array: return test_hosts

var failures: Array[String] = []

## Cmd+B holds the frame on screen until the workspace has reflowed (or
## HOLD_SECONDS). Once it holds, end the hold as a reflow would, so the
## tween starts at a known position. dock_slide_backdrop_smoke covers the hold.
func moving(slide: Control) -> void:
	for i in 60:
		if slide._path != null or slide._held_since >= 0: break
		await process_frame
	if slide._held_since >= 0: slide._resume()

## One fold sample: the sidebar narrows or widens in place.
func fold_sample(space: Control, slide: Control, panel: Control, band: Control, edge: int, wide: Rect2, label: String) -> float:
	var v: float = slide._visual[edge]
	var area: Rect2 = space.bounds()
	check(Rect2(panel.position, panel.size).is_equal_approx(wide) and not panel.dialog.compact, "%s: the panel keeps its full list, never the rail mid-way" % label)
	var anchored := true
	for item in slide._panels:
		if item[0] == panel: anchored = (item[1].position + slide.position).is_zero_approx()
	check(anchored, "%s: the panel's outer edge stays at the window edge (no panning)" % label)
	# The clip edge is the panel's visible inner edge.
	var inner: float = panel.position.x + panel.size.x - (slide._fold_edge - v) if edge == 0 else panel.position.x + (slide._fold_edge - v)
	var expected := area.position.x + v if edge == 0 else area.end.x - v
	check(is_equal_approx(inner, expected), "%s: the visible panel edge is the moving edge" % label)
	if slide._main:
		var workspace: Rect2 = slide._main.get_global_rect()
		check(is_equal_approx(workspace.position.x if edge == 0 else workspace.end.x, slide.global_position.x + (v if edge == 0 else slide.size.x - v)), "%s: the workspace edge meets the panel's inner edge" % label)
	if is_instance_valid(band):
		check(is_equal_approx(band.position.x if edge == 0 else band.position.x + band.size.x, expected + space.gap() if edge == 0 else expected - space.gap()), "%s: the band between the sidebars follows the edge" % label)
	return v

## Double-click on a sidebar's gap: the sidebar shrinks to its rail and
## grows back in place at Cmd+B's pace, reversible mid-way.
func fold_case(space: Control, host: Node, band: Control) -> void:
	var side := "left" if not space.column("left").is_empty() else "right"
	var edge := 0 if side == "left" else 1
	var panel: Control = space.column(side)[0]
	var wide := Rect2(panel.position, panel.size)
	var wide_insets: Vector4 = host.workspace_view.insets
	space.toggle_fold(side, true)
	var slide: Control = space._slide
	check(is_instance_valid(slide) and slide._path == null, "Fold holds the frame on screen until the workspace reflows")
	if not is_instance_valid(slide): return
	await moving(slide)
	var rail: float = host.workspace_view.insets[edge]
	check(rail < wide_insets[edge] and slide._target[edge] == rail, "Fold reserves the rail once, before the slide")
	slide.set_process(false)
	var last := fold_sample(space, slide, panel, band, edge, wide, "Folding")
	var narrowing := true
	for i in 8:
		slide._sample_slide((i + 1) * 0.010)
		var v := fold_sample(space, slide, panel, band, edge, wide, "Folding")
		narrowing = narrowing and v <= last and v >= rail
		last = v
	check(narrowing and last < wide_insets[edge] and last > rail, "Folding narrows steadily between the full width and the rail")
	if DisplayServer.get_name() != "headless":
		# Live content beyond the moving edge is cut off; near the window edge it shows.
		var inks := []
		# Near the window edge, and 4 px inside the full-width inner edge.
		for x in [10.0, panel.size.x - 4.0] if edge == 0 else [panel.size.x - 10.0, 4.0]:
			# A Node2D keeps its place inside the panel's container.
			var ink := Node2D.new()
			panel.add_child(ink)
			ink.position = Vector2(x, panel.size.y * 0.5)
			ink.draw.connect(func(): ink.draw_rect(Rect2(-3, -3, 6, 6), Color.LIME))
			inks.append(ink)
		await RenderingServer.frame_post_draw
		var image := root.get_texture().get_image()
		var scale := Vector2(image.get_size()) / root.get_visible_rect().size
		var seen: Array = inks.map(func(ink): return image.get_pixelv(Vector2i(ink.global_position * scale)).g > 0.8)
		check(seen[0] and not seen[1], "Folding Metal frame clips the panel at its moving edge, anchored at the window edge")
		for ink in inks: ink.queue_free()
	slide._sample_slide(2.0)
	check(space._slide == null and panel.dialog.compact and panel.size.x < space.COMPACT_WIDTH, "The rail's own layout comes when the fold ends")
	# The animated fold ends exactly where a plain fold does: the rail, as
	# narrow as a drag allows, with the terminal right after it.
	var rail_width: float = space.COLLAPSED_WIDTH * space.side_scale(side)
	var animated: Vector4 = host.workspace_view.insets
	check(is_equal_approx(rail_width, space.MIN_PANEL * space.side_scale(side)) and is_equal_approx(panel.size.x, rail_width) and is_equal_approx(animated[edge], rail_width + space.gap()), "An animated fold ends at the rail (%s px) and the terminal starts right after it: %s" % [panel.size.x, animated])
	space.toggle_fold(side)
	space.toggle_fold(side)
	check(host.workspace_view.insets.is_equal_approx(animated) and is_equal_approx(panel.size.x, rail_width), "A plain fold ends at the same rail as the animated one")
	# Unfold, then double-click again mid-way: it turns back from that width.
	space.toggle_fold(side, true)
	slide = space._slide
	await moving(slide)
	slide.set_process(false)
	check(not panel.dialog.compact and Rect2(panel.position, panel.size).is_equal_approx(wide), "Unfolding shows the full list at once, clipped at the rail")
	last = fold_sample(space, slide, panel, band, edge, wide, "Unfolding")
	var widening := true
	for i in 4:
		slide._sample_slide((i + 1) * 0.010)
		var v := fold_sample(space, slide, panel, band, edge, wide, "Unfolding")
		widening = widening and v >= last
		last = v
	check(widening and last > rail and last < wide_insets[edge], "Unfolding widens steadily from the rail")
	space.toggle_fold(side, true)
	check(space._slide == slide and is_equal_approx(slide._visual[edge], last), "Folding again mid-way keeps the current width")
	await moving(slide)
	slide.set_process(false)
	check(is_equal_approx(slide._visual[edge], last), "The reversal resumes from where it held")
	slide._sample_slide(0.04)
	check(slide._visual[edge] < last, "The reversal narrows from the current width")
	slide._sample_slide(2.0)
	space.toggle_fold(side, true)
	await moving(space._slide)
	space._slide._sample_slide(2.0)
	check(space._slide == null and Rect2(panel.position, panel.size).is_equal_approx(wide) and host.workspace_view.insets.is_equal_approx(wide_insets), "Unfolding ends at the expanded width")

## crates/workspace-core/src/motion.rs DockSlide: 120 ms plus 0.4 ms per px
## of the longest edge travel, at most 200 ms, on a cubic smoothstep.
func slide_seconds(travel: Vector4) -> float:
	var longest := maxf(maxf(absf(travel.x), absf(travel.y)), maxf(absf(travel.z), absf(travel.w)))
	return minf(0.120 + longest * 0.0004, 0.200)

## The share of the travel a dock slide has covered after `seconds`.
func slide_share(travel: Vector4, seconds: float) -> float:
	var t := clampf(seconds / slide_seconds(travel), 0.0, 1.0)
	return t * t * (3.0 - 2.0 * t)

## Every edge of a slide from `start` to none has moved `share` of its travel.
func moved_by(start: Vector4, now: Vector4, share: float) -> bool:
	for i in 4:
		if absf((start[i] - now[i]) - start[i] * share) > 0.01: return false
	return true

func check(ok: bool, message: String) -> void:
	print("%s %s" % ["PASS" if ok else "FAIL", message])
	if not ok: failures.append(message)
func check_boundary_resize(panel: Control) -> void:
	await process_frame
	var point := panel.get_global_rect().get_center()
	point.x = panel.get_global_rect().end.x + panel.space.gap() + 2 if panel.side == "left" else panel.position.x - panel.space.gap() - 2
	check(panel._edge.get_global_rect().has_point(point), "Resize target spans the configured gap into the adjacent terminal on " + panel.side)
	var hover := InputEventMouseMotion.new()
	hover.position = point
	hover.global_position = point
	root.push_input(hover, true)
	var press := InputEventMouseButton.new()
	press.button_index = MOUSE_BUTTON_LEFT
	press.position = point
	press.global_position = point
	press.pressed = true
	root.push_input(press, true)
	check(panel._sizing == "width", "Pressing the terminal-side edge starts sidebar resizing on " + panel.side)
	var before: float = panel.size.x
	hover.relative = Vector2(12 if panel.side == "left" else -12, 0)
	hover.position += hover.relative
	hover.global_position = hover.position
	hover.button_mask = MOUSE_BUTTON_MASK_LEFT
	root.push_input(hover, true)
	check(panel.size.x > before, "Dragging the shared boundary resizes the sidebar on " + panel.side)
	panel.finish(true)
	press.pressed = false
	root.push_input(press, true)

func check_desktop_mouse_drag(space: Space) -> void:
	var panel := MousePanel.new()
	root.add_child(panel)
	panel.present()
	var origin := panel.position
	var grab := Vector2(40, 12)
	var title_point := Vector2(origin) + grab
	var press := InputEventMouseButton.new()
	press.button_index = MOUSE_BUTTON_LEFT
	press.pressed = true
	var release := InputEventMouseButton.new()
	release.button_index = MOUSE_BUTTON_LEFT
	var motion := InputEventMouseMotion.new()
	motion.button_mask = MOUSE_BUTTON_MASK_LEFT
	panel._title_event(press, title_point)
	panel._title_event(motion, title_point + Vector2(7, 0))
	check(panel.transient and not panel._native_drag, "Seven pixels of title motion keeps the dialog attached")
	panel._title_event(release, title_point + Vector2(7, 0))
	check(panel.folded, "A sub-threshold title release folds the panel")
	panel.toggle_fold()
	panel._title_event(press, title_point)
	panel._title_event(motion, title_point + Vector2(8, 0))
	panel._title_event(motion, title_point + Vector2(80, 0))
	check(not panel.transient and panel.position == origin, "Threshold detaches the Mac dialog and motion events never place it")
	panel.pointer = space.local_to_screen(Vector2(1, 200))
	await process_frame
	await process_frame
	check(panel.position == Vector2i(panel.pointer - grab) and panel.visible and panel._native_candidate.get("side") == "left", "Mac frame follows the global pointer and previews the left dock")
	var esc := InputEventKey.new()
	esc.pressed = true
	esc.keycode = KEY_ESCAPE
	panel._title_event(esc, Vector2.ZERO)
	check(panel.transient and panel.position == origin and not space.preview.visible, "Escape reattaches the Mac dialog at its original position")
	panel._title_event(press, title_point)
	panel._title_event(motion, title_point + Vector2(8, 0))
	panel.pointer = space.local_to_screen(Vector2(1278, 200))
	panel.down = false
	panel._title_event(release, Vector2.ZERO)
	panel.pointer = space.local_to_screen(Vector2(640, 300))
	await process_frame
	await process_frame
	check(panel.transient and panel._desktop.side == "right" and not space.preview.visible, "Release between frames commits the sampled right dock and reattaches")
	panel.float_native()
	panel.down = true
	title_point = Vector2(panel.position) + grab
	panel._title_event(press, title_point)
	panel._title_event(motion, title_point + Vector2(8, 0))
	panel.down = false
	await process_frame
	await process_frame
	check(panel.transient and not panel._title_pressed and panel.position == Vector2i(panel.pointer - grab), "Physical release without mouse-up finishes a floating Mac drop")
	panel.driver = "Windows"
	panel.down = true
	panel.pointer = space.local_to_screen(Vector2(1, 200))
	title_point = Vector2(panel.position) + grab
	panel._title_event(press, title_point)
	panel._title_event(motion, title_point + Vector2(8, 0))
	check(panel.windows_preview == "left" and panel._desktop.side == "right", "Windows move notification previews and move-loop exit commits the final pointer")
	panel.queue_free()
	await process_frame
	await process_frame

func _initialize() -> void: run.call_deferred()
func run() -> void:
	root.content_scale_mode = Window.CONTENT_SCALE_MODE_DISABLED
	root.content_scale_size = Vector2i.ZERO
	root.content_scale_factor = 1
	root.transparent = true
	root.transparent_bg = true
	root.size = Vector2i(1280, 800)
	root.gui_embed_subwindows = false
	var host := Host.new()
	root.add_child(host)
	host.layout_root.offset_top = 30
	var space := Space.new()
	space.state_path = OS.get_cache_dir().path_join("gft-dock-test-%d.json" % OS.get_process_id())
	DirAccess.remove_absolute(space.state_path)
	var dock_layer := CanvasLayer.new()
	dock_layer.layer = preload("res://scenes/WorkspaceLayers.gd").Order.DOCK
	root.add_child(dock_layer)
	dock_layer.add_child(space)
	space.test_hosts = [host]
	root.set_meta(&"list_dock_space", space)
	await check_desktop_mouse_drag(space)
	var a := Base.new()
	a.title = "Agents"
	a.persistence_key = "agents"
	root.add_child(a)
	a.present()
	var b := Glass.new()
	b.background_opacity = 0.8
	b.docked_background_opacity = 0.45
	b.title = "Sessions"
	b.persistence_key = "sessions"
	root.add_child(b)
	b.present()
	await process_frame
	check(a.visible and not a.is_embedded() and not a.unresizable, "Floating list is a native, resizable Window")
	check(a.is_ancestor_of(a._list), "Native window owns live content")
	var other_window := Window.new()
	other_window.gui_embed_subwindows = true
	root.add_child(other_window)
	other_window.show()
	var other_panel := Base.new()
	other_window.add_child(other_panel)
	other_panel.present()
	var floating_rects := [Rect2i(a.position, a.size), Rect2i(b.position, b.size)]
	space.toggle_panels()
	check(not a.visible and not b.visible, "Toggle Side Panels hides floating tool windows")
	check(other_panel.visible, "Another window keeps its panels visible")
	var hidden_new := Base.new()
	root.add_child(hidden_new)
	hidden_new.present()
	check(not hidden_new.visible, "A panel opened while hidden stays hidden")
	a.raise_panel()
	check(not a.visible, "Raising a panel does not bypass the shared visibility toggle")
	space.toggle_panels()
	check(a.visible and b.visible and hidden_new.visible, "Toggle restores existing and newly opened panels")
	check([Rect2i(a.position, a.size), Rect2i(b.position, b.size)] == floating_rects, "Floating geometry survives hiding")
	other_window.queue_free()
	hidden_new._close_panel()
	await process_frame
	await process_frame
	check(a._resize_grip.text.is_empty() and not a._resize_grip.visible, "Native window has no triangle grip")
	var normal := Rect2i(a.position, a.size)
	if DisplayServer.get_name() != "headless":
		a.toggle_fit()
		await create_timer(.15).timeout
		check(a.mode == Window.MODE_MAXIMIZED, "Native zoom fits the screen without fullscreen")
		a.toggle_fit()
		await create_timer(.15).timeout
		check(a.mode == Window.MODE_WINDOWED and Rect2i(a.position, a.size) == normal, "Native zoom restores original size and position")
	var first: Control = a._desktop
	var second: Control = b._desktop
	for control in [first._edge, first._divider, first._header.get_child(0), first._header.get_child(1), a._resize_grip]:
		check(control.tooltip_text.is_empty() and not control.accessibility_name.is_empty(), "Obvious chrome has no tooltip but retains its accessible name")
	for panel in [first, second]:
		var close: Button = panel._header.get_child(1)
		check(close.get_theme_stylebox("hover").bg_color == Color("c42b1c"), "Shared dock close button has red hover background")
		check(close.get_theme_color("font_hover_color") == Color.WHITE, "Close glyph stays legible on red hover")
		check(close.get_theme_stylebox("normal").bg_color == Color.TRANSPARENT, "Close button returns to transparent outside hover")
	for window in [a, b]:
		for edge in ["left", "right"]:
			var original_width: float = space.widths[edge]
			for width in [40.0, 240.0, 120.0, 40.0]:
				space.widths[edge] = width
				var preview_plan: Dictionary = space.plan(window._desktop, Vector2(1, 200), edge)
				space.show_preview(preview_plan)
				window._native_drag = true
				window.geometry_changed()
				await process_frame
				await process_frame
				check(window.compact == (width < space.COMPACT_WIDTH) and not window.compact_row and window._desktop._header.visible == (width >= space.COMPACT_WIDTH), window.title + " preview retains destination rail layout through drag updates")
				check(space.preview.get_rect().is_equal_approx(preview_plan.rect), window.title + " preview matches narrow/wide target bounds")
				if window == b:
					var glass := space.preview.material as ShaderMaterial
					check(glass != null and glass.get_shader_parameter("panel_size") == space.preview.size and is_equal_approx(glass.get_shader_parameter("surface_opacity"), 0.45), "Glass follows the dock preview through width changes")
			window._native_drag = false
			space.show_preview({})
			check(space.preview.material == null, "Cancel clears the preview glass")
			check(window.visible and not window.compact and window.is_ancestor_of(window._body), window.title + " cancellation restores floating content and layout")
			space.widths[edge] = original_width
			space.reflow()
	var tab_width := host.workspace_view.tab_bar.size.x
	var plan: Dictionary = space.plan(first, Vector2(1, 200))
	var live_label := Label.new()
	live_label.text = "Working"
	live_label.clip_text = true
	a._list.add_child(live_label)
	var live_body: Control = a._body
	space.show_preview(plan)
	check(space.preview.visible, "Exact destination preview is shown")
	check(space.preview.get_theme_stylebox("panel").bg_color == a.surface_color() and space.preview.material == null, "The preview shows the docked surface of an opaque panel, without glass")
	check(not a.visible and not first.visible, "Preview hides the source window and original dock")
	check(space._preview_content == live_body and space.preview.is_ancestor_of(a._list), "Preview owns the actual live controls, not a copy")
	await process_frame
	check(space.preview.is_ancestor_of(first._header) and first._header.visible, "Live preview includes the actual panel title header")
	check(first._header.size.y == 20 and first._header.get_child(0).get_child(0).get_theme_font_size("font_size") == 11, "Panel title uses compact 20-pixel chrome and 11-pixel text")
	live_label.text = "Done"
	check(space.preview.is_ancestor_of(live_label) and live_label.text == "Done", "Status updates remain live inside the preview")
	space.show_preview({})
	check(a.visible and a.is_ancestor_of(live_body), "Leaving the target restores the same native content")
	check(first._header.get_parent() == first.slot.get_parent(), "Cancel restores header ownership without duplication")
	space.show_preview(plan)
	a._native_drag = true
	a._drag_origin = normal
	a.cancel_native_drag()
	check(a.visible and not space.preview.visible and a.is_ancestor_of(live_body), "Canceling a hidden native drag restores its content")
	space.show_preview(plan)
	a.set_workspace_active(false)
	check(not a.visible and not space.preview.visible, "Leaving the workspace clears the hidden-window preview")
	a.set_workspace_active(true)
	check(a.visible and a.is_ancestor_of(live_body), "Returning restores a window hidden by preview")
	space.show_preview(plan)
	space.commit(first, plan)
	check(first.position == plan.rect.position and first.size.is_equal_approx(plan.rect.size), "Dock commit matches preview rectangle")
	check(not a.visible and first.is_ancestor_of(a._list), "Dock transfers existing content and hides native window")
	check(first.get_theme_stylebox("panel").bg_color == a.surface_color(), "Release keeps the surface the preview showed")
	var pointer := preload("res://scenes/input/MobilePointer.gd").new()
	root.add_child(pointer)
	pointer.set_process(false)
	pointer.set_process_input(false)
	pointer.gestures = preload("res://scenes/input/TouchNavigation.gd").new()
	var panel_point: Vector2 = first.get_global_transform_with_canvas() * (first.size * .5)
	check(pointer._over_touch_chrome(panel_point), "Entire dock body blocks workspace touch acquisition")
	check(first._edge.is_in_group(&"touch_chrome") and first._divider.is_in_group(&"touch_chrome"), "Resize targets also block workspace gestures")
	# The committed rectangle reaches the panel's children on the next layout pass.
	await process_frame
	await process_frame
	var body_point: Vector2 = first.slot.get_global_rect().get_center()
	var edge_point: Vector2 = first._edge.get_global_rect().get_center()
	var title_point: Vector2 = first._header.get_global_rect().get_center()
	check(pointer._yields_at(body_point) and not pointer._yields_at(edge_point) and not pointer._yields_at(title_point), "Only the dock content yields a resting finger to a pinch; its title and resize targets keep theirs")
	var contact := InputEventScreenTouch.new()
	contact.pressed = true
	contact.position = Vector2(500, 300)
	pointer.gestures.handle(contact, 0)
	var motion := InputEventScreenDrag.new()
	motion.position = Vector2(560, 300)
	pointer.gestures.handle(motion, 10)
	contact.index = 1
	contact.position = body_point
	pointer._input(contact)
	check(pointer.gestures.fingers.size() == 1, "Dock touch cannot join a workspace drag under way")
	motion.index = 1
	motion.position = Vector2(500, 300)
	pointer._input(motion)
	contact.pressed = false
	contact.position = motion.position
	pointer._input(contact)
	check(pointer.gestures.fingers.size() == 1, "Dock contact stays isolated through dragging outside and release")
	pointer.gestures.cancel()
	contact.index = 0
	contact.pressed = true
	contact.position = Vector2(500, 300)
	pointer.gestures.handle(contact, 0)
	contact.index = 1
	contact.position = edge_point
	pointer._input(contact)
	check(pointer.gestures.fingers.size() == 1, "A resize target never joins, even beside a resting workspace finger")
	contact.pressed = false
	pointer._input(contact)
	contact.pressed = true
	contact.position = body_point
	pointer._input(contact)
	check(pointer.gestures.fingers.size() == 2, "A finger on the dock content joins a resting workspace finger as a pinch")
	pointer.gestures.cancel()
	pointer.free()
	check(first.is_ancestor_of(first._header), "Drop keeps the same header with the docked content")
	check(first.position.y >= host.workspace_view.tab_bar.get_global_rect().end.y, "Dock starts below the tab bar")
	check(first._edge.color.a == 0 and first._edge.get_child_count() == 0 and first._edge.size.x > 1, "Sidebar resize target is invisible with no vertical line")
	check(host.layout_root.offset_left == 0 and host.workspace_view.tab_bar.size.x == tab_width and host.workspace_view.insets.x > 0, "Dock narrows content, never the tab area")
	plan = space.plan(second, Vector2(1, 100))
	check(plan.rect.size.y < space.bounds().size.y, "Second-panel preview shows its actual divided destination")
	var unsplit := first.size.y
	space.show_preview(plan)
	check(first.size.y < unsplit and not Rect2(first.position, first.size).intersects(plan.rect), "Preview immediately lays out neighbors, not a blue overlay")
	space.show_preview({})
	check(is_equal_approx(first.size.y, unsplit), "Canceled preview restores the original layout")
	check(b.visible and b.is_ancestor_of(b._list), "Cancel restores the floating window without duplicate content")
	space.show_preview(plan)
	var preview_glass := space.preview.material as ShaderMaterial
	space.commit(second, plan)
	var docked_glass := second.material as ShaderMaterial
	check(preview_glass != null and docked_glass != null and preview_glass.get_shader_parameter("surface_opacity") == docked_glass.get_shader_parameter("surface_opacity"), "Release preserves the preview glass opacity")
	check(second.size.is_equal_approx(plan.rect.size), "Stacked drop occupies the exact preview")
	check(second._divider.color.a == 0 and second._divider.get_child_count() == 0, "Stack divider has no painted bar")
	check(second._divider.size.y == space.gap() + 5, "Stack divider spans the gap and desktop edge target")
	for configured_gap in [0.0, 8.0, 24.0]:
		host.tiling_config.gap = configured_gap
		space.reflow()
		var stacked: Array = space.column("left")
		check(is_equal_approx(stacked[0].position.x, configured_gap) and is_equal_approx(stacked[0].position.y, space.bounds().position.y + configured_gap), "Sidebar outer margins follow tiling gap")
		check(is_equal_approx(stacked[1].position.y - stacked[0].get_rect().end.y, configured_gap), "Stacked panels share the configured tiling gap, including zero")
		var divider: Rect2 = stacked[0]._divider.get_global_rect()
		check(is_equal_approx(divider.position.y, stacked[0].get_global_rect().end.y - 5) and is_equal_approx(divider.end.y, stacked[1].global_position.y), "Invisible divider covers the entire gap without stealing the next title")
		check(is_equal_approx(stacked[1].get_rect().end.y, space.bounds().end.y - configured_gap), "Bottom margin uses the same gap")
		check(is_equal_approx(host.workspace_view.insets.x, stacked[0].size.x + configured_gap), "Main content reservation includes the outside gap exactly once")
		await check_boundary_resize(stacked[0])
	host.tiling_config.gap = 8.0
	space.reflow()
	check(space.column("left")[0] == second, "Dropping above another panel changes stack order")
	if DisplayServer.get_name() != "headless":
		root.grab_focus()
		await create_timer(.1).timeout
		var hover := InputEventMouseMotion.new()
		hover.position = second._divider.get_global_rect().get_center()
		hover.global_position = hover.position
		root.notify_mouse_entered()
		root.push_input(hover, true)
		await process_frame
		check(DisplayServer.cursor_get_shape() == DisplayServer.CURSOR_VSIZE, "Hovering the actual divider shows the vertical resize cursor")
	var height := second.size.y
	second.begin_resize(second.position + Vector2(20, height), "height")
	second.resize_to(second.position + Vector2(20, height + 70))
	second.finish()
	check(second.size.y > height and not Rect2(first.position, first.size).intersects(Rect2(second.position, second.size)), "Stack divider changes proportions without overlap")
	var ratio: float = second.weight / first.weight
	var original_size := root.size
	var preferred_width: float = space.widths.left
	root.size = Vector2i(220, 180)
	await process_frame
	space.reflow()
	check(first.side == "left" and second.side == "left" and not a.visible and not b.visible, "Shrinking the app never detaches existing sidebar panels")
	check(space.widths.left == preferred_width and is_equal_approx(second.weight / first.weight, ratio), "Temporary size constraints preserve preferred width and stack proportions")
	root.size = original_size
	await process_frame
	space.reflow()
	check(first.side == "left" and first.size.x >= 40, "Expanding restores the same dock ownership")
	root.size.y += 100
	await process_frame
	space.reflow()
	check(is_equal_approx(second.weight / first.weight, ratio), "Stack proportions survive window resizing")
	first.begin_resize(first.position + Vector2(first.size.x, 20), "width")
	first.resize_to(first.position + Vector2(first.size.x + 55, 20))
	first.finish()
	check(first.size.x > 300 and is_equal_approx(first.size.x + space.gap(), host.workspace_view.insets.x), "Sidebar width plus configured outside margin reserves content")
	var expanded: float = space.widths.left
	space.toggle_fold("left")
	check(first.size.x == space.COLLAPSED_WIDTH and a.compact and b.compact and not first._header.visible, "Folded sidebar is a narrow strip without an expand button")
	first.begin_resize(first._edge.get_global_rect().get_center(), "width")
	first.resize_to(first._edge.get_global_rect().get_center() - Vector2(100, 0))
	first.finish()
	await process_frame
	check(first.size.x == 40 and a._body.size.x <= 40, "Sidebar and its content shrink to herdr's 40-pixel minimum")
	space.widths.left = 44
	space.reflow()
	space.save_layout()
	check(second._divider.z_index > 0 and second._divider.mouse_default_cursor_shape == Control.CURSOR_VSIZE, "Divider retains hit priority and resize cursor")
	var saved := Space.new()
	saved.state_path = space.state_path
	root.add_child(saved)
	saved.load_layout()
	check(saved.widths.left == 44 and saved._saved.sessions.side == "left" and saved._saved.sessions.open, "Fold, placement and open state persist")
	check(is_equal_approx(saved._saved.sessions.weight / saved._saved.agents.weight, ratio), "Saved layout retains stack proportions")
	saved.free()
	# A bar row is as tall as its bar, which may be under a resizable row's minimum.
	var bar_layout := {"version": 1, "widths": {"left": 395.5, "right": 300.0}, "expanded": {"left": 395.5, "right": 300.0},
		"band_rows": {"top": [], "bottom": [28.0]},
		"panels": {"sessions": {"side": "left", "row": 0, "weight": 1.0, "order": 0, "open": true, "folded": false, "own_row": false, "height": 560.0, "scale": 1.0}}}
	var bar_path := space.state_path + ".bar"
	var bar_file := FileAccess.open(bar_path, FileAccess.WRITE)
	bar_file.store_string(JSON.stringify(bar_layout))
	bar_file.close()
	var bar_saved := Space.new()
	bar_saved.state_path = bar_path
	root.add_child(bar_saved)
	bar_saved.load_layout()
	check(is_equal_approx(bar_saved.widths.left, 395.5) and bar_saved._saved.has("sessions"), "A layout with a bar row shorter than a resizable row still restores the sidebar width")
	bar_saved.free()
	DirAccess.remove_absolute(bar_path)
	space.toggle_fold("left")
	check(is_equal_approx(first.size.x, expanded) and not a.compact, "Rail restores the previous expanded width")
	plan = space.plan(first, Vector2(1278, 200))
	space.show_preview(plan)
	check(not first.visible and space.preview.is_ancestor_of(a._list), "Moving a dock hides its old location during live preview")
	space.commit(first, plan)
	check(first.side == "right" and host.workspace_view.insets.y > 0, "Dock can move to the other side")
	for configured_gap in [0.0, 8.0, 24.0]:
		host.tiling_config.gap = configured_gap
		space.reflow()
		await check_boundary_resize(first)
	host.tiling_config.gap = 8.0
	space.reflow()
	first.begin_drag(first.position + Vector2(30, 15))
	first.drag_to(Vector2(650, 350))
	first.finish()
	check(first.side.is_empty() and a.visible and a.is_ancestor_of(a._list), "Drag away returns the same content to its native window")
	var screen_pointer: Vector2 = space.local_to_screen(Vector2(650, 350))
	check(screen_pointer.y >= a.position.y and screen_pointer.y < a.position.y + a.floating_title_height(), "Undocking anchors the pointer inside title chrome, not content")
	check(screen_pointer.x >= a.position.x and screen_pointer.x < a.position.x + a.size.x, "Undocking preserves a horizontal title-bar grab")
	check(host.workspace_view.insets.y == 0, "Undocking releases its content inset")
	b._close_panel()
	await process_frame
	check(not space._saved.sessions.open and space._saved.sessions.side == "left", "Closing remembers its position but not open state")
	b = Glass.new()
	b.persistence_key = "sessions"
	root.add_child(b)
	b.present()
	check(b._desktop.side == "left" and not b.visible, "Reopening restores the last dock without dragging")
	var status := Band.new()
	status.persistence_key = "status_line"
	status.set_meta(&"preferred_size", Vector2i(420, 32))
	root.add_child(status)
	status.present()
	check(status.visible and status._desktop.side.is_empty(), "A band panel without a default side floats")
	check(space.dock_default(status._desktop, "bottom") and status._desktop.side == "bottom" and status._desktop.row == 0 and not status.visible, "Programmatic docking adds a bottom row")
	await process_frame
	var status_inset: float = host.workspace_view.insets.w
	var status_height: float = status._desktop.size.y
	var messages := Band.new()
	messages.persistence_key = "messages"
	messages.default_side = "bottom"
	messages.default_row = "outer"
	messages.set_meta(&"preferred_size", Vector2i(420, 180))
	root.add_child(messages)
	messages.present()
	await process_frame
	check(not messages.visible and messages._desktop.side == "bottom", "A default bottom side docks on first open instead of floating")
	check(messages._desktop.row == 1 and status._desktop.row == 0, "An outer-row default goes to the window edge; the status line keeps the terminal-facing row")
	check(status._desktop.position.y + status._desktop.size.y <= messages._desktop.position.y, "Messages sit below the status line without overlap")
	var inner := Band.new()
	inner.persistence_key = "inner_band"
	inner.default_side = "bottom"
	inner.set_meta(&"preferred_size", Vector2i(420, 32))
	root.add_child(inner)
	inner.present()
	await process_frame
	check(inner._desktop.row == 0 and status._desktop.row == 1 and messages._desktop.row == 2, "An inner-row default still takes the terminal-facing row and pushes the others outward")
	inner._close_panel()
	await process_frame
	await process_frame
	check(status._desktop.row == 0 and messages._desktop.row == 1, "Closing the inner row renumbers the remaining rows")
	check(is_equal_approx(messages._desktop.size.y, 180) and is_equal_approx(status._desktop.size.y, status_height), "Each row keeps its own height")
	check(messages._desktop.position.x >= b._desktop.position.x + b._desktop.size.x, "Band rows stay clear of the left dock")
	check(host.workspace_view.insets.w > status_inset + 100, "The messages row shrinks the terminal area")
	messages._close_panel()
	await process_frame
	await process_frame
	check(status._desktop.row == 0 and is_equal_approx(status._desktop.size.y, status_height), "Closing the outer row leaves the status line in place with its height")
	check(is_equal_approx(host.workspace_view.insets.w, status_inset), "Closing the row returns the terminal area")
	# A layout saved before messages moved outward still restores them below the status line.
	space._saved.messages = {"side": "bottom", "row": 0, "own_row": true, "height": 180.0, "weight": 1.0, "order": 0, "open": true, "folded": false, "scale": 1.0}
	var reopened := Band.new()
	reopened.persistence_key = "messages"
	reopened.default_side = "bottom"
	reopened.default_row = "outer"
	reopened.set_meta(&"preferred_size", Vector2i(420, 180))
	root.add_child(reopened)
	reopened.present()
	await process_frame
	await process_frame
	check(reopened._desktop.row == 1 and status._desktop.row == 0 and status._desktop.position.y + status._desktop.size.y <= reopened._desktop.position.y, "An old inner-row save still restores messages below the status line")
	reopened._close_panel()
	await process_frame
	await process_frame
	var dock_insets := host.workspace_view.insets
	var saved_layout := FileAccess.get_file_as_string(space.state_path)
	var status_rect := Rect2(status._desktop.position, status._desktop.size)
	host.workspace_view.inset_changes.clear()
	host.workspace_view.camera_holds.clear()
	space.toggle_panels()
	check(is_instance_valid(space._slide), "Cmd+B starts a transition with docked panels")
	if is_instance_valid(space._slide):
		var slide := space._slide
		check(slide._path == null, "Cmd+B holds the frame on screen until the workspace reflows")
		await moving(slide)
		slide.set_process(false)
		slide._sample_slide(0.06)
		if DisplayServer.get_name() != "headless":
			# A narrow marker makes a wrong sample coordinate visible in the framebuffer.
			var marker := ColorRect.new()
			host.workspace_view.add_child(marker)
			var sample := Vector2(0.23, 0.71)
			var source_point: Vector2 = slide.global_position + slide.size * sample
			marker.color = Color(1, 0, 1, 0.5)
			marker.size = Vector2(14, 14)
			marker.global_position = source_point - marker.size / 2
			# Draw *new* content inside the real bottom dock after the toggle.
			var ink := Node2D.new()
			status._desktop.add_child(ink)
			ink.position = Vector2(status._desktop.size.x / 2, 3)
			ink.draw.connect(func(): ink.draw_rect(Rect2(-4, -2, 8, 4), Color.LIME))
			await RenderingServer.frame_post_draw
			slide.set_process(false)
			var image := root.get_texture().get_image()
			var dest: Vector2 = slide._main.global_position + slide._main.size * sample
			var pixel := Vector2i(dest * Vector2(image.get_size()) / root.get_visible_rect().size)
			var color := image.get_pixelv(pixel)
			check(color.r > 0.4 and color.b > 0.4 and color.g < 0.2, "Mid-animation Metal frame samples the live workspace at the scaled position")
			check(absf(color.a - 0.5) < 0.03, "Sliding workspace preserves partial alpha (sample %s)" % color)
			check(image.get_pixelv(pixel + Vector2i(20, 0)).a < 0.03, "Sliding workspace keeps empty pixels transparent")
			var ink_at: Vector2 = ink.global_position + Vector2.DOWN * (dock_insets.w - slide._visual.w)
			var ink_pixel := Vector2i(ink_at * Vector2(image.get_size()) / root.get_visible_rect().size)
			var ink_color := image.get_pixelv(ink_pixel)
			check(ink_color.g > 0.8 and ink_color.b < 0.2 and ink_color.r < 0.2, "Live dock content drawn after the toggle appears on the moving edge")
			ink.queue_free()
			marker.queue_free()
		var middle: Vector4 = slide._visual
		check(host.workspace_view.camera_travel == Vector4.ZERO, "The world camera stays fixed during panel travel")
		var closing := slide_share(dock_insets, 0.06)
		check(closing > 0.0 and closing < 0.06 / slide_seconds(dock_insets) and moved_by(dock_insets, middle, closing), "Closing eases in: after 60 ms every edge has moved the same smoothstep share (%s)" % closing)
		check(slide._main.size.y > slide.size.y - dock_insets.z - dock_insets.w and slide._main.size.y < slide.size.y, "Workspace scales through an intermediate height")
		var bottom_moved := false
		for item in slide._panels:
			if item[2] == "bottom":
				bottom_moved = item[1].position.y + slide.position.y > 0
		check(bottom_moved, "Bottom dock moves down to hide")
		space.toggle_panels()
		check(space._slide == slide and slide._visual.is_equal_approx(middle), "Reversing a toggle keeps the current position")
		await moving(slide)
		check(slide._visual.is_equal_approx(middle), "A reversal resumes from where it held")
		slide._sample_slide(2.0)
		check(host.workspace_view.camera_travel == Vector4.ZERO, "The resting scene returns to its authored camera")
		check(space._slide == null and space.modulate.a == 1.0, "Showing finishes with live interactive panels")
	check(host.workspace_view.inset_changes == [Vector4.ZERO, dock_insets], "Each toggle commits one final workspace inset")
	var holds: Array[Vector4] = host.workspace_view.camera_holds
	check(holds.size() == 2 and holds[0] == dock_insets and holds[1] == host.workspace_view.inset_changes[0],
		"Each toggle asks the workspace to hold its camera before its insets change (%s)" % [holds])
	space.toggle_panels()
	await moving(space._slide)
	space._slide._sample_slide(2.0)
	check(not b._desktop.is_visible_in_tree() and not a.visible, "Finished hide conceals dock and floating windows")
	space.toggle_panels()
	var opening := space._slide
	await moving(opening)
	opening.set_process(false)
	opening._sample_slide(0.04)
	check(is_equal_approx(opening._visual.x, dock_insets.x * slide_share(dock_insets, 0.04)) and a.visible, "Dock opens on the shared smoothstep while the floating window appears immediately")
	# Mid-slide: half the sidebar shows, so live content is on screen.
	opening._sample_slide(slide_seconds(dock_insets) * 0.5)
	check(is_equal_approx(opening._visual.x, dock_insets.x * 0.5), "Halfway through its time the opening dock is halfway out")
	if DisplayServer.get_name() != "headless":
		var ink := Node2D.new()
		b._list.add_child(ink)
		ink.global_position = b._desktop.global_position + b._desktop.size * Vector2(0.8, 0.5)
		ink.draw.connect(func(): ink.draw_rect(Rect2(-4, -4, 8, 8), Color.LIME))
		await RenderingServer.frame_post_draw
		var image := root.get_texture().get_image()
		var center_pixel := Vector2i(opening._main.get_global_rect().get_center() * Vector2(image.get_size()) / root.get_visible_rect().size)
		check(image.get_pixelv(center_pixel).a < 0.03, "Opening preserves the transparent workspace background")
		var at: Vector2 = ink.global_position - Vector2.RIGHT * (dock_insets.x - opening._visual.x)
		var at_pixel := Vector2i(at * Vector2(image.get_size()) / root.get_visible_rect().size)
		var inside := Rect2i(Vector2i.ZERO, image.get_size()).has_point(at_pixel)
		check(inside and image.get_pixelv(at_pixel).g > 0.8 and image.get_pixelv(at_pixel).r < 0.2 and image.get_pixelv(at_pixel).b < 0.2, "Opening sidebar displays live list content before it settles (at %s)" % at_pixel)
		ink.queue_free()
	opening._sample_slide(2.0)
	host.workspace_view.overview = true
	var fixed_marker := ColorRect.new()
	host.workspace_view.add_child(fixed_marker)
	fixed_marker.color = Color.CYAN
	fixed_marker.size = Vector2(8, 8)
	fixed_marker.position = Vector2(640, 360)
	for hidden in [true, false]:
		space.toggle_panels()
		var dock_slide := space._slide
		dock_slide.set_process(false)
		dock_slide._sample_slide(0.1)
		check(dock_slide._main == null and not dock_slide._panels.is_empty(), "Overview animates only the docks (hidden=%s)" % hidden)
		if DisplayServer.get_name() != "headless":
			await RenderingServer.frame_post_draw
			var image := root.get_texture().get_image()
			var pixel := Vector2i(fixed_marker.get_global_rect().get_center() * Vector2(image.get_size()) / root.get_visible_rect().size)
			var color := image.get_pixelv(pixel)
			check(color.g > .8 and color.b > .8 and color.r < .2, "Overview marker stays at its screen pixel during dock motion")
		dock_slide._sample_slide(2.0)
	fixed_marker.queue_free()
	host.workspace_view.overview = false
	space.set_panels_hidden(true)
	await process_frame
	check(not status._desktop.is_visible_in_tree() and not space.visible, "Side panels and status bar hide together")
	check(host.workspace_view.insets == Vector4.ZERO, "Hidden panels release all workspace space")
	check(FileAccess.get_file_as_string(space.state_path) == saved_layout, "Hiding does not overwrite the saved layout")
	space.set_workspace_active(false)
	space.set_workspace_active(true)
	for panel in [a, b, status]: panel.set_workspace_active(true)
	check(not status._desktop.is_visible_in_tree() and host.workspace_view.insets == Vector4.ZERO, "Returning from the server chooser does not reveal hidden panels")
	space.set_panels_hidden(false)
	await process_frame
	check(status._desktop.is_visible_in_tree(), "Status bar returns after showing panels")
	check(host.workspace_view.insets.is_equal_approx(dock_insets), "Showing panels restores workspace insets")
	check(Rect2(status._desktop.position, status._desktop.size).is_equal_approx(status_rect), "Status bar placement survives hiding")
	await fold_case(space, host, status._desktop)
	status.queue_free()
	await process_frame
	space.show_preview(space.plan(first, Vector2(1278, 200)))
	a.queue_free(); b.queue_free()
	await process_frame
	await process_frame
	check(space.panels.is_empty() and host.workspace_view.insets == Vector4.ZERO, "Closing releases all docks and insets")
	root.remove_meta(&"list_dock_space")
	DirAccess.remove_absolute(space.state_path)
	space.queue_free(); host.queue_free()
	root.gui_embed_subwindows = true
	var mobile := Base.new()
	root.add_child(mobile)
	mobile.present()
	check(mobile.visible and not is_instance_valid(mobile._desktop), "Mobile keeps its embedded non-modal dialog")
	mobile.queue_free()
	await process_frame
	print("LIST_DOCKING_PASS" if failures.is_empty() else "LIST_DOCKING_FAIL")
	quit(0 if failures.is_empty() else 1)
