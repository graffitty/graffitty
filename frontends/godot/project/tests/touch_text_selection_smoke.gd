extends SceneTree
## Touch selection handles and floating pill for SelectableText, TextEdit,
## and LineEdit (including secret fields and embedded dialogs).
## godot --headless --path . --script tests/touch_text_selection_smoke.gd

const TouchTextSelection := preload("res://scenes/input/TouchTextSelection.gd")

var failures := 0


func _initialize() -> void:
	var isolated := OS.get_cache_dir().path_join("graffitty-touch-text-sel-%d" % OS.get_process_id())
	for kind in ["CONFIG", "STATE", "DATA", "CACHE"]:
		OS.set_environment("XDG_%s_HOME" % kind, isolated.path_join(kind.to_lower()))
	OS.set_environment("GRAFFITTY_TOUCH_CONTROLS", "1")
	run.call_deferred()


func check(ok: bool, message: String) -> void:
	print(("PASS " if ok else "FAIL ") + message)
	if not ok: failures += 1


func frames(count := 3) -> void:
	for _i in count: await process_frame


func send_touch(at: Vector2, pressed: bool, index := 0) -> void:
	var ev := InputEventScreenTouch.new()
	ev.index = index
	ev.pressed = pressed
	ev.position = at
	root.push_input(ev, true)


func send_drag(from: Vector2, to: Vector2, index := 0) -> void:
	var ev := InputEventScreenDrag.new()
	ev.index = index
	ev.position = to
	ev.relative = to - from
	root.push_input(ev, true)


func char_point(te: TextEdit, line: int, col: int) -> Vector2:
	var rect := te.get_rect_at_line_column(line, col)
	return TouchTextSelection._to_root(te, Vector2(rect.position) + Vector2(rect.size) * 0.5)


func run() -> void:
	root.size = Vector2i(800, 600)
	root.gui_embed_subwindows = true
	await frames()

	var overlay: CanvasLayer = TouchTextSelection.ensure(root)
	check(overlay != null, "TouchTextSelection attaches to root")
	await frames()

	# --- 1. SelectableText (Messages panel): hold, handles, Select All, Copy ---
	var panel := preload("res://scenes/SelectableText.gd").new()
	panel.position = Vector2(40, 80)
	panel.size = Vector2(560, 180)
	root.add_child(panel)
	panel.text = "Error: Invalid access to url\nres://scenes/session/SessionPanelDrag.gd:31\nSecond entry"
	await frames(4)

	var word_pt := char_point(panel.view, 0, 16) # "access"
	send_touch(word_pt, true)
	await create_timer(0.6).timeout
	check(panel.get_selected_text() == "access", "Holding on SelectableText selects the word: '%s'" % panel.get_selected_text())
	send_touch(word_pt, false)
	await frames()
	check(overlay.is_active() and overlay.is_pill_shown(), "Lifting after hold shows the floating pill")
	check(overlay.handles[0].visible and overlay.handles[1].visible, "Both teardrop handles appear on SelectableText")
	check(overlay.copy_button.visible and overlay.select_all_button.visible and not overlay.cut_button.visible and not overlay.paste_button.visible,
		"Read-only SelectableText pill offers Copy and Select All only")
	check(overlay.copy_button.focus_mode == Control.FOCUS_NONE and overlay.select_all_button.focus_mode == Control.FOCUS_NONE,
		"Pill actions take no focus")

	# Drag the end handle right to extend the selection.
	var before_sel := panel.get_selected_text()
	var end_handle: Control = overlay.handles[1]
	var grab_at := end_handle.get_global_rect().get_center()
	send_touch(grab_at, true)
	await frames()
	check(not overlay.is_pill_shown(), "Pill hides while dragging a handle")
	var target_pt := char_point(panel.view, 0, 27)
	send_drag(grab_at, Vector2(target_pt.x, grab_at.y))
	await frames()
	send_touch(Vector2(target_pt.x, grab_at.y), false)
	await frames()
	check(panel.get_selected_text().length() > before_sel.length(),
		"Dragging the end handle extends the selection: '%s'" % panel.get_selected_text())
	check(overlay.is_pill_shown(), "Releasing the handle restores the floating pill")

	# Drag the start handle PAST the end handle (crossing).
	var start_handle: Control = overlay.handles[0]
	var s_grab := start_handle.get_global_rect().get_center()
	var line1_pt := char_point(panel.view, 1, 20)
	var drop_at := Vector2(line1_pt.x, s_grab.y + panel.view.get_line_height())
	send_touch(s_grab, true)
	send_drag(s_grab, drop_at)
	send_touch(drop_at, false)
	await frames()
	check("\n" in panel.get_selected_text(), "Start handle can cross past end handle onto the next line: '%s'" % panel.get_selected_text())

	# Tap Select All in the pill: selects all AND keeps Copy reachable!
	var sel_all_pt: Vector2 = overlay.select_all_button.get_global_rect().get_center()
	send_touch(sel_all_pt, true)
	send_touch(sel_all_pt, false)
	await frames()
	check(panel.get_selected_text() == panel.text, "Tapping Select All selects the entire SelectableText")
	check(overlay.is_active() and overlay.is_pill_shown() and overlay.copy_button.visible and not overlay.select_all_button.visible,
		"After Select All, the pill remains open with Copy visible and Select All hidden")

	# Tap Copy in the pill: copies all text, clears selection, hides overlay.
	if DisplayServer.has_feature(DisplayServer.FEATURE_CLIPBOARD):
		DisplayServer.clipboard_set("CLEARED")
	var copy_pt: Vector2 = overlay.copy_button.get_global_rect().get_center()
	send_touch(copy_pt, true)
	send_touch(copy_pt, false)
	await frames()
	if DisplayServer.has_feature(DisplayServer.FEATURE_CLIPBOARD):
		check(DisplayServer.clipboard_get() == panel.text, "Tapping Copy copies the full Select All text")
	check(not panel.has_selection() and not overlay.is_active(), "Tapping Copy clears the selection and closes handles/pill")

	# Double-tap on SelectableText selects word and opens handles + pill.
	var dt_pt := char_point(panel.view, 0, 16)
	send_touch(dt_pt, true)
	send_touch(dt_pt, false)
	await frames(2)
	send_touch(dt_pt, true)
	send_touch(dt_pt, false)
	await frames(2)
	check(panel.get_selected_text() == "access" and overlay.is_active() and overlay.is_pill_shown(),
		"Double-tap on SelectableText selects word and opens handles + pill")

	# Tapping outside closes the overlay and clears read-only SelectableText selection.
	send_touch(Vector2(10, 10), true)
	send_touch(Vector2(10, 10), false)
	await frames()
	check(not overlay.is_active() and not panel.has_selection(), "Tapping outside clears SelectableText selection and hides overlay")
	panel.queue_free()
	await frames()

	# --- 2. Editable LineEdit (normal & secret) ---
	var le := LineEdit.new()
	le.position = Vector2(40, 120)
	le.size = Vector2(360, 40)
	le.text = "hello world graffitty"
	root.add_child(le)
	await frames(4)

	var le_pt := Vector2(120, 140) # around "world"
	send_touch(le_pt, true)
	await create_timer(0.55).timeout
	send_touch(le_pt, false)
	await frames()
	check(le.has_selection() and overlay.is_active() and overlay.is_pill_shown(),
		"Long-pressing an editable LineEdit selects the word and shows handles + pill")
	check(overlay.handles[0].visible and overlay.handles[1].visible, "Both handles show on LineEdit")
	check(overlay.cut_button.visible and overlay.copy_button.visible and overlay.paste_button.visible and overlay.select_all_button.visible,
		"Editable LineEdit pill shows Cut, Copy, Paste, and Select All")

	# Drag end handle right on LineEdit.
	var le_before := le.get_selected_text()
	var le_end: Vector2 = overlay.handles[1].get_global_rect().get_center()
	send_touch(le_end, true)
	send_drag(le_end, le_end + Vector2(90, 0))
	send_touch(le_end + Vector2(90, 0), false)
	await frames()
	check(le.get_selected_text().length() > le_before.length(),
		"Dragging end handle on LineEdit extends selection: '%s'" % le.get_selected_text())

	# Select All on LineEdit keeps Cut / Copy / Paste open.
	var le_sel_all: Vector2 = overlay.select_all_button.get_global_rect().get_center()
	send_touch(le_sel_all, true)
	send_touch(le_sel_all, false)
	await frames()
	check(le.get_selected_text() == le.text and overlay.copy_button.visible and overlay.cut_button.visible and not overlay.select_all_button.visible,
		"Select All on LineEdit keeps Cut / Copy / Paste visible")
	overlay.close()
	le.deselect()

	# Secret LineEdit hides Copy and Cut, keeps Paste and Select All.
	le.secret = true
	await frames()
	send_touch(le_pt, true)
	await create_timer(0.55).timeout
	send_touch(le_pt, false)
	await frames()
	check(overlay.is_active() and not overlay.copy_button.visible and not overlay.cut_button.visible and overlay.paste_button.visible,
		"Secret LineEdit never offers Copy or Cut")
	overlay.close()
	le.secret = false

	# Empty editable LineEdit long-press offers Paste.
	le.text = ""
	await frames()
	send_touch(le_pt, true)
	await create_timer(0.55).timeout
	send_touch(le_pt, false)
	await frames()
	check(overlay.is_active() and overlay.is_pill_shown() and overlay.paste_button.visible and not overlay.copy_button.visible and not overlay.select_all_button.visible,
		"Long-pressing an empty editable LineEdit offers Paste")
	overlay.close()
	le.queue_free()
	await frames()

	# --- 3. Editable TextEdit ---
	var te := TextEdit.new()
	te.position = Vector2(40, 120)
	te.size = Vector2(400, 140)
	te.text = "first line here\nsecond line here"
	root.add_child(te)
	await frames(4)
	var te_pt := char_point(te, 0, 7) # "line"
	send_touch(te_pt, true)
	await create_timer(0.55).timeout
	send_touch(te_pt, false)
	await frames()
	check(te.get_selected_text() == "line" and overlay.is_active() and overlay.is_pill_shown(),
		"Long-pressing an editable TextEdit selects the word and shows pill + handles: '%s'" % te.get_selected_text())
	check(overlay.cut_button.visible and overlay.copy_button.visible and overlay.paste_button.visible and overlay.select_all_button.visible,
		"Editable TextEdit offers Cut, Copy, Paste, and Select All")
	overlay.close()
	te.queue_free()
	await frames()

	# --- 4. Embedded AcceptDialog with SelectableText (e.g., Log viewer) ---
	var dialog := AcceptDialog.new()
	dialog.title = "Log"
	var dlg_text := preload("res://scenes/SelectableText.gd").new()
	dlg_text.custom_minimum_size = Vector2(360, 140)
	dlg_text.text = "dialog alpha beta\ngamma delta"
	dialog.add_child(dlg_text)
	root.add_child(dialog)
	dialog.popup_centered(Vector2i(400, 220))
	await frames(4)

	var dlg_pt := char_point(dlg_text.view, 0, 8) # "alpha"
	overlay.present(dlg_text.view, dlg_pt, dlg_text)
	dlg_text.view.select(0, 7, 0, 12)
	overlay.present(dlg_text.view, dlg_pt, dlg_text)
	await frames()
	check(overlay.is_active() and overlay.is_pill_shown() and overlay.handles[0].visible and overlay.handles[1].visible,
		"SelectableText inside an embedded AcceptDialog shows handles and pill")
	var dlg_sel_all: Vector2 = overlay.select_all_button.get_global_rect().get_center()
	send_touch(dlg_sel_all, true)
	send_touch(dlg_sel_all, false)
	await frames()
	check(dlg_text.get_selected_text() == dlg_text.text and overlay.is_active() and overlay.copy_button.visible,
		"Tapping Select All over an embedded dialog selects all and keeps Copy open")
	var dlg_copy: Vector2 = overlay.copy_button.get_global_rect().get_center()
	send_touch(dlg_copy, true)
	send_touch(dlg_copy, false)
	await frames()
	if DisplayServer.has_feature(DisplayServer.FEATURE_CLIPBOARD):
		check(DisplayServer.clipboard_get() == dlg_text.text, "Tapping Copy over an embedded dialog copies the full text")
	check(not overlay.is_active(), "Copy closes the overlay over an embedded dialog")
	dialog.queue_free()
	await frames()

	print("touch_text_selection_smoke: %d failure(s)" % failures)
	quit(0 if failures == 0 else 1)
