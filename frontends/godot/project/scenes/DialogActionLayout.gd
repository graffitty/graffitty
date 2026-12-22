extends RefCounted
## Keep complete action buttons together at the right edge, wrapping by button.

static func add_kill_server(dialog: ConfirmationDialog) -> Button:
	dialog.set_meta(&"has_kill_server_button", true)
	return dialog.add_button("Kill Server", false, "close_server")


static func apply(dialog: AcceptDialog) -> HFlowContainer:
	var row := dialog.get_ok_button().get_parent()
	var flow := row as HFlowContainer
	if flow == null:
		flow = HFlowContainer.new()
		flow.name = "DialogActions"
		flow.alignment = FlowContainer.ALIGNMENT_END
		flow.last_wrap_alignment = FlowContainer.LAST_WRAP_ALIGNMENT_END
		flow.size_flags_horizontal = Control.SIZE_EXPAND_FILL
		flow.add_theme_constant_override("h_separation", 8)
		flow.add_theme_constant_override("v_separation", 8)
		row.add_child(flow)
		# The row can resize while its dialog is being freed; never capture
		# the dialog itself, or the deferred call receives a freed object.
		var owner: WeakRef = weakref(dialog)
		flow.minimum_size_changed.connect(func():
			var target := owner.get_ref() as AcceptDialog
			if target == null or not target.visible: return
			target.child_controls_changed()
			# A changed row count needs new content/button rectangles even if
			# the dialog's outer size already has enough room.
			target.notification(Window.NOTIFICATION_WM_SIZE_CHANGED), CONNECT_DEFERRED)
	else:
		row = flow.get_parent()
	var first := 0
	for child in row.get_children():
		if child == flow: continue
		if child is Button:
			var prepend := child.get_index() < flow.get_index()
			child.reparent(flow, false)
			if prepend:
				flow.move_child(child, first)
				first += 1
		elif child is Control:
			# AcceptDialog retains references to its spacers and may show them
			# when a button's visibility changes. Exclude them from layout.
			child.set_as_top_level(true)
			child.hide()
	for button in flow.get_children():
		button.autowrap_mode = TextServer.AUTOWRAP_OFF
		button.size_flags_horizontal = Control.SIZE_SHRINK_END
		button.custom_minimum_size = Vector2(
			dialog.get_theme_constant("buttons_min_width", "AcceptDialog"),
			dialog.get_theme_constant("buttons_min_height", "AcceptDialog"))
	if dialog is ConfirmationDialog:
		if flow.get_child(-1) != dialog.get_ok_button():
			flow.move_child(dialog.get_ok_button(), -1)
		var cancel_index := 0 if dialog.has_meta(&"has_kill_server_button") else flow.get_child_count() - 2
		if flow.get_child(cancel_index) != dialog.get_cancel_button():
			flow.move_child(dialog.get_cancel_button(), cancel_index)
	return flow


static func popup_centered(dialog: AcceptDialog, logical_size: Vector2i) -> void:
	# Let the label and flow measure at the requested width before enforcing
	# their minimum height; their initial narrow layout can be much taller.
	var wrap := dialog.wrap_controls
	dialog.wrap_controls = false
	var wanted := Vector2(logical_size) * dialog.content_scale_factor
	if dialog.is_embedded():
		wanted = wanted.min((dialog.get_parent().get_viewport().get_visible_rect().size - Vector2(24, 44)).max(Vector2.ONE))
	if not dialog.is_inside_tree():
		dialog.size = Vector2i(wanted.ceil())
		dialog.show()
		return
	dialog.popup_centered(Vector2i(wanted.ceil()))
	await dialog.get_tree().process_frame
	if not is_instance_valid(dialog): return
	# Wrapping resizes the window to its contents' minimum: the narrowest
	# button row, which then wraps the text into a tall column. Keep the width.
	dialog.min_size.x = maxi(dialog.min_size.x, ceili(wanted.x))
	dialog.wrap_controls = wrap
	if not dialog.visible: return
	_fit_height(dialog, logical_size)
	fit_to_screen(dialog)
	# The text re-wraps at the restored width only on the next frame.
	await dialog.get_tree().process_frame
	if is_instance_valid(dialog) and dialog.visible:
		_fit_height(dialog, logical_size)
		fit_to_screen(dialog)


static func _fit_height(dialog: AcceptDialog, logical_size: Vector2i) -> void:
	var previous := dialog.size
	dialog.size.y = ceili(maxf(logical_size.y, dialog.get_contents_minimum_size().y) * dialog.content_scale_factor)
	dialog.position.y += (previous.y - dialog.size.y) / 2


## Pick a valid currently connected screen index for a native window/dialog.
static func valid_screen_for(window: Window, preferred_owner: Window = null) -> int:
	var count := DisplayServer.get_screen_count()
	if count <= 0: return 0
	var owner := preferred_owner
	if not is_instance_valid(owner) and window is AcceptDialog:
		owner = preload("res://scenes/WindowScale.gd").native_owner(window)
	if is_instance_valid(owner) and owner != window and owner.current_screen >= 0 and owner.current_screen < count:
		return owner.current_screen
	if is_instance_valid(window) and window.current_screen >= 0 and window.current_screen < count:
		return window.current_screen
	var primary := DisplayServer.get_primary_screen()
	return clampi(primary, 0, count - 1)


## Clamp a native window/dialog inside a currently connected display's usable
## rectangle so neither post-layout resizing nor monitor disconnects strand it
## off-screen.
static func fit_to_screen(window: Window, preferred_owner: Window = null, center := false) -> void:
	if not is_instance_valid(window) or not window.is_inside_tree() or window.is_embedded() or window.mode != Window.MODE_WINDOWED:
		return
	if DisplayServer.get_screen_count() <= 0:
		return
	preload("res://scenes/MacDialogTitle.gd").cancel_drag(window)
	var screen := valid_screen_for(window, preferred_owner)
	var usable := DisplayServer.screen_get_usable_rect(screen)
	if usable.size.x <= 0 or usable.size.y <= 0:
		return
	var deco := Vector2i.ZERO
	if window.get_window_id() >= 0:
		var outer := window.get_size_with_decorations()
		if outer.x >= window.size.x and outer.y >= window.size.y:
			deco = outer - window.size
	var max_content := (usable.size - deco).max(Vector2i(240, 120))
	if window.min_size.x > max_content.x or window.min_size.y > max_content.y:
		window.min_size = Vector2i(mini(window.min_size.x, max_content.x), mini(window.min_size.y, max_content.y))
	var fitted_size := Vector2i(mini(window.size.x, max_content.x), mini(window.size.y, max_content.y))
	if fitted_size != window.size and fitted_size.x > 0 and fitted_size.y > 0:
		window.size = fitted_size
	var outer_size := fitted_size + deco
	var max_pos := (usable.end - outer_size).max(usable.position)
	var pos := usable.position + (usable.size - outer_size) / 2 if center else window.position.clamp(usable.position, max_pos)
	if window.current_screen != screen:
		window.current_screen = screen
	if window.position != pos:
		window.position = pos


## Bring an already-open close/quit confirmation back onto a connected screen,
## unminimize its owner if needed, raise it, and restore its selected action.
static func recover_dialog(dialog: AcceptDialog) -> bool:
	if not is_instance_valid(dialog) or dialog.is_queued_for_deletion():
		return false
	var selected := dialog.gui_get_focus_owner()
	var owner := preload("res://scenes/WindowScale.gd").native_owner(dialog)
	if is_instance_valid(owner) and owner != dialog and not owner.is_embedded():
		if owner.mode == Window.MODE_MINIMIZED:
			owner.mode = Window.MODE_WINDOWED
		fit_to_screen(owner)
	if not dialog.visible:
		dialog.show()
	fit_to_screen(dialog, owner, true)
	dialog.grab_focus()
	if dialog.is_inside_tree():
		if is_instance_valid(selected):
			selected.grab_focus()
		else:
			dialog.get_ok_button().grab_focus()
	return true
