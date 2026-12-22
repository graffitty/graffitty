extends Node

const PaneAddress := preload("res://scenes/PaneAddress.gd")
## One recording, one pinned destination. Hold/release sends; tap latches the
## recorder, then the square stops and sends. Cancel never inserts anything.
const DesktopText := preload("res://scenes/DesktopText.gd")
const Provider := preload("res://scenes/input/DictationTranscriber.gd")
const Capture := preload("res://scenes/input/DictationCapture.gd")
const FloatingButtons := preload("res://scenes/input/FloatingButtons.gd")
const Icons := preload("res://scenes/PaneIcons.gd")
signal mic_changed
var desktop := false
var host: Node
var floating: Node
var button := Button.new()
## The floating microphone's swipe-up track: its swipe up sends with Enter.
const SlideTrack := preload("res://scenes/input/SlideTrack.gd")
var track := SlideTrack.new()
var overlay := CanvasLayer.new()
var bar := PanelContainer.new()
var preview_scroll := preload("res://scenes/input/DictationPreview.gd").new()
var preview: TextEdit = preview_scroll.view
var status := Label.new()
var discard_button := Button.new()
var slide_hint := Label.new()
var capture := Capture.new()
var active_client: Node
## The client-side key dialog, while a missing key has it open.
var key_settings: AcceptDialog
## The next failure is the missing key the dialog already explains.
var key_offered := false
## Shown on the dictation bar, which has nothing to configure.
const KEY_STATUS := "Dictation needs an API key."
## A new user who meant to move the button lands on this error first.
const MOVE_HINT := "To move the floating button, double-tap, hold, then drag."
const KEY_REASON := "Configure here (client-side) or in the server (server.toml)"
var server_connection: Node
var server_owner := -1
var server_epoch := ""
var target := ""
var chromium_tab := ""
var bottom_inset := 0.0
var processing := false
var applying_transcript := false
var failed := false
var dispatched := false
var submit_when_done := false
var generation := 0
var press_started := -1
## Bumped on every press, release and cancel: a pending hint check from an
## earlier press finds it changed and does nothing.
var press_serial := 0
var press_finger := -1
var press_stopping := false
var swipe_enter := false
var send_enter := false
var keyboard_stop := false
var deferred_enter: InputEventKey
var held_keys := {}
var press_position := Vector2.ZERO
var mic_position := Vector2.ZERO
## The pressed microphone as drawn: its slide track lines up with it.
var mic_drawn := Rect2()
## Whether the floating microphone button is shown (client.toml `[touch] buttons`).
var show_button := true

## The host owns the recorder even with the status line hidden or disabled.
static func for_desktop(terminal_host: Node) -> Node:
	if not is_instance_valid(terminal_host.desktop_dictation):
		var controller := new()
		controller.desktop = true
		controller.host = terminal_host
		terminal_host.desktop_dictation = controller
		terminal_host.add_child(controller)
		terminal_host.layout_root.visibility_changed.connect(controller._workspace_visibility_changed)
	return terminal_host.desktop_dictation

func _workspace_visibility_changed() -> void:
	if bar.visible and not host.layout_root.is_visible_in_tree(): discard()

func _ready() -> void:
	name = "Dictation"
	add_child(capture)
	capture.pcm.connect(func(pcm):
		if is_instance_valid(active_client): active_client.accept(pcm))
	capture.failed.connect(_error)
	capture.finished.connect(_capture_finished)
	button.name = "MicrophoneButton"
	button.icon = Icons.microphone()
	button.icon_alignment = HORIZONTAL_ALIGNMENT_CENTER
	button.custom_minimum_size = Vector2(48, 48)
	button.focus_mode = Control.FOCUS_NONE
	if desktop:
		# The mod paints the resting icon. Only draw a moving copy during a drag.
		button.mouse_filter = Control.MOUSE_FILTER_IGNORE
		button.custom_minimum_size = Vector2.ZERO
		button.expand_icon = true
		button.flat = true
		button.hide()
		overlay.add_child(track)
		overlay.add_child(button)
	elif floating != null and not show_button:
		# `[touch] buttons` omits the microphone: dictation stays available
		# without its floating button.
		button.hide()
		add_child(button)
		add_child(track)
	elif floating != null:
		floating.add("microphone", button, Vector2(0.8, 1.0), _press, _release, false, discard, _drag)
		# Beneath the floating buttons, so the microphone travels over it.
		floating.add_child(track)
		floating.move_child(track, 0)
		preload("res://scenes/input/TouchFace.gd").attach(button, {"part": "button", "button": "microphone"})
	else:
		button.gui_input.connect(_button_input)
		button.button_down.connect(_press)
		button.button_up.connect(_release)
		host.workspace_view.toolbar.add_child(button)
		# No floating layer, no swipe up: the track stays hidden.
		add_child(track)
	_build_bar()
	bar.hide()
	get_viewport().gui_focus_changed.connect(func(_control): _claim_keyboard())
	get_viewport().size_changed.connect(_layout_bar)
	_refresh()

func _build_bar() -> void:
	overlay.layer = preload("res://scenes/WorkspaceLayers.gd").Order.WINDOW_CHROME
	add_child(overlay)
	bar.name = "DictationBar"
	bar.add_to_group(&"touch_chrome")
	var style := StyleBoxFlat.new()
	style.bg_color = Color(0.06, 0.08, 0.11, 0.9)
	style.border_color = Color(1, 1, 1, 0.12)
	style.set_border_width_all(1)
	style.set_corner_radius_all(18)
	style.set_content_margin_all(10)
	bar.add_theme_stylebox_override("panel", style)
	bar.visibility_changed.connect(_claim_keyboard)
	bar.minimum_size_changed.connect(_layout_bar.call_deferred)
	overlay.add_child(bar)
	var row := HBoxContainer.new()
	bar.add_child(row)
	var column := VBoxContainer.new()
	column.size_flags_horizontal = Control.SIZE_EXPAND_FILL
	row.add_child(column)
	preview.auto_translate_mode = Node.AUTO_TRANSLATE_MODE_DISABLED
	# Its Cut/Copy/Paste menu would otherwise inherit the disabled mode.
	preview.get_menu().auto_translate_mode = Node.AUTO_TRANSLATE_MODE_ALWAYS
	preview.wrap_mode = TextEdit.LINE_WRAPPING_BOUNDARY
	preview.size_flags_horizontal = Control.SIZE_EXPAND_FILL
	get_node("/root/Localization").text(preview, "Listening…", [], &"placeholder_text")
	preview.add_theme_stylebox_override("read_only", StyleBoxEmpty.new())
	preview.add_theme_stylebox_override("normal", StyleBoxEmpty.new())
	preview.add_theme_color_override("font_readonly_color", Color(1, 1, 1, .93))
	preview.text_changed.connect(func():
		if not applying_transcript and processing and not capture.is_busy(): _cancel_pending_result()
		_fit_preview())
	preview.resized.connect(_fit_preview)
	preview.gui_input.connect(_preview_input)
	column.add_child(preview_scroll)
	if floating != null: floating.allow_during_gesture(bar)
	status.autowrap_mode = TextServer.AUTOWRAP_WORD_SMART
	status.add_theme_color_override("font_color", Color("ff8b98"))
	column.add_child(status)
	discard_button.name = "CancelDictation"
	discard_button.text = "×"
	discard_button.add_theme_font_size_override("font_size", DesktopText.size(24))
	discard_button.tooltip_text = "Cancel"
	discard_button.focus_mode = Control.FOCUS_NONE
	discard_button.custom_minimum_size = Vector2(44, 44)
	discard_button.size_flags_vertical = Control.SIZE_SHRINK_BEGIN
	discard_button.flat = true
	discard_button.pressed.connect(discard)
	row.add_child(discard_button)
	slide_hint.auto_translate_mode = Node.AUTO_TRANSLATE_MODE_DISABLED
	get_node("/root/Localization").text(slide_hint, "< Slide to cancel")
	slide_hint.mouse_filter = Control.MOUSE_FILTER_IGNORE
	var hint_style := StyleBoxFlat.new()
	hint_style.bg_color = Color(0, 0, 0, 0.3)
	hint_style.set_corner_radius_all(10)
	hint_style.content_margin_left = 10
	hint_style.content_margin_right = 10
	hint_style.content_margin_top = 6
	hint_style.content_margin_bottom = 6
	slide_hint.add_theme_stylebox_override("normal", hint_style)
	slide_hint.add_theme_color_override("font_shadow_color", Color.BLACK)
	slide_hint.add_theme_constant_override("shadow_offset_x", 1)
	slide_hint.add_theme_constant_override("shadow_offset_y", 1)
	slide_hint.minimum_size_changed.connect(_layout_hint.call_deferred)
	overlay.add_child(slide_hint)
	slide_hint.hide()

func _layout_bar() -> void:
	if not bar.is_inside_tree(): return
	var view := bar.get_viewport_rect().size
	var width := minf(maxf(0, view.x - 24), 720)
	bar.custom_minimum_size.x = width
	bar.size.x = width
	bar.reset_size()
	# Reserve the bottom row for the floating mic and keyboard controls.
	var bottom := view.y - bottom_inset - 76
	bar.position = Vector2((view.x - width) / 2, maxf(8, bottom - bar.size.y))
	_layout_hint()

func _layout_hint() -> void:
	if not slide_hint.is_inside_tree(): return
	slide_hint.reset_size()
	var origin := mic_position if press_started >= 0 else button.global_position
	slide_hint.position = Vector2(maxf(8, origin.x - slide_hint.size.x - 14), origin.y + (button.size.y - slide_hint.size.y) / 2)

func set_bottom_inset(value: float) -> void:
	if is_equal_approx(value, bottom_inset): return
	bottom_inset = value
	_layout_bar()

func _fit_preview() -> void:
	var height := clampi(preview.get_total_visible_line_count(), 1, 4) * preview.get_line_height() + 16.0
	if not is_equal_approx(preview_scroll.custom_minimum_size.y, height):
		preview_scroll.custom_minimum_size.y = height
		_layout_bar.call_deferred()

func _preview_input(event: InputEvent) -> void:
	if event is InputEventKey and event.pressed and event.keycode in [KEY_ENTER, KEY_KP_ENTER] and not event.shift_pressed:
		preview.accept_event()
		_finish_and_send()

func owns_keyboard() -> bool:
	return bar.visible and _bar_focus() != null

func _bar_focus() -> Control:
	var focus: Control = bar.get_viewport().gui_get_focus_owner() if bar.is_inside_tree() else null
	return focus if focus != null and bar.is_ancestor_of(focus) else null

func _claim_keyboard() -> void:
	if is_instance_valid(host): host.dictation_preview = bar if owns_keyboard() else null

## Hold, tap-to-latch and slide decisions are shared with GPUI
## (`graffitty_scene_core::mic_gesture` through `MicGesture`).
func _press() -> void:
	_begin_press(button.get_global_mouse_position(), SlideTrack.drawn_rect(button))

func _begin_press(point: Vector2, bounds: Rect2) -> void:
	var begin: String = MicGesture.press(capture.draining, dispatched, bar.visible)
	if begin == "ignore": return
	press_started = Time.get_ticks_msec()
	press_position = point
	mic_position = bounds.position if desktop else button.global_position
	mic_drawn = bounds
	if desktop:
		button.size = bounds.size
		button.global_position = mic_position
	press_stopping = begin == "stop"
	slide_hint.hide()
	if begin == "record": _start_recording()
	# "< Slide to cancel" waits for a continuous hold (FloatingButtons.HOLD_MS),
	# Stop presses too: a quick tap never flashes it. Capture already started.
	press_serial += 1
	_show_slide_hint_after_hold(press_serial)
	_refresh()
	_layout_bar()

func _show_slide_hint_after_hold(serial: int) -> void:
	if not is_inside_tree(): return
	await get_tree().create_timer(FloatingButtons.HOLD_MS / 1000.0).timeout
	_show_held_slide_hint(serial)

## The one-shot hold check: only the same press, still held and recording.
func _show_held_slide_hint(serial: int) -> void:
	if serial != press_serial or press_started < 0 or not capture.recording: return
	slide_hint.visible = true
	_layout_hint()

## A shortcut has no hold duration. Capture startup can outlast a quick tap.
func toggle_hands_free() -> void:
	if press_started >= 0: return
	match MicGesture.press(capture.draining, dispatched, bar.visible):
		"record":
			_start_recording()
			_refresh()
			_layout_bar()
		"stop":
			send_enter = false
			_finish_and_send()

func _start_recording() -> void:
	target = host.pane_focus
	server_owner = PaneAddress.id(target)
	server_connection = host.session_backend.get("connection")
	if host.is_chromium_pane(target): server_owner = host.chromiums[server_owner].tab_id
	if is_instance_valid(server_connection) and "owners" in server_connection: server_connection = server_connection.owners.get(server_owner)
	server_epoch = server_connection.epoch if is_instance_valid(server_connection) else ""
	host.prefix_commands.cancel()
	chromium_tab = ""
	if host.is_chromium_pane(target): chromium_tab = host.chromiums[PaneAddress.id(target)].primary_target_id
	bar.show()
	start()

func _drag(delta: Vector2) -> bool:
	if press_started < 0: return false
	# The status-bar microphone's track is shorter, with a smaller ↵.
	var shape: Dictionary = MicGesture.track(desktop, mic_drawn.size.y, mic_drawn.position.y)
	var slid: Dictionary = MicGesture.slide(delta, desktop or floating != null, shape.travel)
	# A quick press's jitter leaves the button (and the desktop's held copy)
	# unshown; once it slid, it follows until it is back in place.
	var follows: bool = slid.moves_button or button.global_position != mic_position
	var offset: Vector2 = slid.offset if follows else Vector2.ZERO
	if desktop: button.visible = offset != Vector2.ZERO
	swipe_enter = slid.enter
	button.global_position = mic_position + offset
	if shape.badge: button.global_position.y = maxf(0.0, button.global_position.y)
	slide_hint.modulate.a = slid.hint_alpha
	# The track shows once the finger rises (never on a tap); sliding toward
	# cancel fades it.
	track.follow(mic_drawn, slid.track_rise, swipe_enter, slid.track_fade, shape.travel, shape.icon, shape.badge)
	if slid.cancel:
		# FloatingButtons owns cancellation and the animated return to its anchor.
		if floating == null: discard()
		return true
	return false

func _release() -> void:
	if press_started < 0: return
	var lifted: Dictionary = MicGesture.lift(press_stopping, swipe_enter, Time.get_ticks_msec() - press_started)
	send_enter = lifted.enter
	_reset_gesture()
	_refresh()
	if lifted.stop: _finish_and_send()

func _reset_gesture() -> void:
	if desktop: button.hide()
	if press_started >= 0 and floating == null: button.global_position = mic_position
	press_started = -1
	press_serial += 1
	swipe_enter = false
	press_finger = -1
	press_stopping = false
	slide_hint.hide()
	slide_hint.modulate.a = 1
	track.finish()

func _button_input(event: InputEvent) -> void:
	if event is InputEventMouse and event.device == InputEvent.DEVICE_ID_EMULATION:
		button.accept_event()
	elif event is InputEventScreenTouch:
		if event.pressed and press_started < 0:
			press_finger = event.index
			_press()
			press_position = button.get_global_transform_with_canvas() * event.position
		button.accept_event()

func _clear_keyboard_stop() -> void:
	keyboard_stop = false
	deferred_enter = null

func _recording_key(event: InputEventKey) -> bool:
	if not event.keycode in [KEY_ENTER, KEY_KP_ENTER, KEY_ESCAPE]: return false
	if not event.pressed or event.echo:
		var held := held_keys.has(event.keycode)
		if not event.pressed: held_keys.erase(event.keycode)
		return held
	held_keys.erase(event.keycode)
	if not bar.visible or event.get_modifiers_mask() != 0: return false
	var focus := get_viewport().gui_get_focus_owner() if is_inside_tree() else null
	if focus is LineEdit or (focus is TextEdit and focus != preview): return false
	var command := MicGesture.recording_key(capture.recording, keyboard_stop, dispatched, event.keycode == KEY_ESCAPE)
	if command == "pass": return false
	held_keys[event.keycode] = true
	match command:
		"insert":
			keyboard_stop = true
			send_enter = false
			_reset_gesture()
			_finish_and_send()
		"cancel": discard()
		"defer_enter": deferred_enter = event.duplicate()
		"consume": deferred_enter = null
	return true

func _input(event: InputEvent) -> void:
	if event is InputEventKey and _recording_key(event):
		get_viewport().set_input_as_handled()
		return
	if not desktop and floating == null and press_started >= 0:
		if event is InputEventScreenDrag and event.index == press_finger:
			_drag(event.position - press_position)
		elif event is InputEventMouseMotion and event.device != InputEvent.DEVICE_ID_EMULATION and press_finger == -1:
			_drag(event.position - press_position)
		elif event is InputEventMouseButton and event.device != InputEvent.DEVICE_ID_EMULATION and press_finger == -1 and event.button_index == MOUSE_BUTTON_LEFT and not event.pressed:
			_release()
		elif event is InputEventScreenTouch and event.index == press_finger and not event.pressed:
			if event.canceled: discard()
			else: _release()
	if not bar.visible: return
	if desktop and event is InputEventKey and owns_keyboard() and host.bindings.direct_action(event.get_keycode_with_modifiers()) == "ToggleDictation":
		if event.pressed and not event.echo: toggle_hands_free()
		get_viewport().set_input_as_handled()
	elif event is InputEventKey and event.pressed and event.keycode == KEY_ESCAPE and owns_keyboard():
		discard()
		get_viewport().set_input_as_handled()
	elif (event is InputEventMouseButton or event is InputEventScreenTouch) and event.pressed and _bar_focus() != null and not bar.get_global_rect().has_point(event.position):
		_bar_focus().release_focus()

func _unhandled_key_input(_event: InputEvent) -> void:
	if owns_keyboard(): get_viewport().set_input_as_handled()

func start() -> void:
	if capture.is_busy() or processing or dispatched: return
	if not is_instance_valid(server_connection) or not server_connection.connected:
		_error("The dictation server is disconnected.")
		return
	failed = false
	status.text = ""
	var problem := capture.start()
	if not problem.is_empty():
		_error(problem)
		return
	processing = true
	var client := Provider.new()
	add_child(client)
	active_client = client
	client.connection = server_connection
	client.pane_id = server_owner
	var current := generation
	client.changed.connect(func(text):
		if current != generation: return
		applying_transcript = true
		preview_scroll.set_transcript(text)
		applying_transcript = false
		_fit_preview())
	client.failed.connect(func(message):
		if current != generation: return
		if key_offered:
			message = tr(KEY_STATUS) if desktop else "%s\n%s" % [tr(KEY_STATUS), tr(MOVE_HINT)]
		_error(message)
		key_offered = false)
	client.key_needed.connect(func():
		if current == generation: _offer_key_settings())
	client.finished.connect(func():
		if current != generation: return
		processing = false
		_refresh()
		_maybe_send())
	_run(client)
	if OS.has_feature("mobile"): Input.vibrate_handheld(25)
	_refresh()

func _run(client: Node) -> void:
	await client.start(capture.rate)
	if active_client == client: active_client = null
	client.queue_free()

## Lifecycle stops preserve the draft; user release/Stop explicitly requests send.
func stop() -> void:
	_reset_gesture()
	if capture.recording: capture.stop()
	_refresh()

func _cancel_pending_result() -> void:
	generation += 1
	if is_instance_valid(active_client): active_client.cancel()
	active_client = null
	processing = false
	submit_when_done = false
	_refresh()

func _finish_and_send() -> void:
	# A second stop/send after capture ends explicitly accepts the current draft.
	# Silent drafts dismiss immediately; late provider callbacks cannot insert text.
	if processing and not capture.is_busy(): _cancel_pending_result()
	if not capture.is_busy() and not processing:
		if preview.text.strip_edges().is_empty(): discard()
		else: send()
		return
	submit_when_done = true
	stop()
	_maybe_send()

func _capture_finished() -> void:
	if is_instance_valid(active_client): active_client.stop()
	_refresh()
	_maybe_send()

func _maybe_send() -> void:
	if not submit_when_done or failed or processing or capture.is_busy(): return
	submit_when_done = false
	if preview.text.strip_edges().is_empty(): discard()
	else: send()

## Offer the same client-side key and model settings on both frontends.
func _offer_key_settings() -> void:
	if not desktop and not OS.has_feature("mobile"): return
	key_offered = true
	# The first tap of a double-tap and hold (which moves the button) also
	# starts dictation. A dialog opened now would take the second tap, so wait
	# until the button has been left alone for longer than a double-tap.
	var current := generation
	var idle_since := Time.get_ticks_msec()
	if desktop:
		# Let the provider failure release capture before the dialog takes focus.
		await get_tree().process_frame
		if current != generation or not is_inside_tree(): return
	while not desktop and Time.get_ticks_msec() - idle_since <= FloatingButtons.DOUBLE_TAP_MS + 50:
		await get_tree().process_frame
		# Moving the button discards the failed recording: nothing to explain.
		if current != generation or not is_inside_tree(): return
		if press_started >= 0 or (is_instance_valid(floating) and floating.is_held("microphone")): idle_since = Time.get_ticks_msec()
	if is_instance_valid(key_settings): return
	key_settings = preload("res://scenes/input/ClientDictationSettings.gd").new()
	key_settings.reason = KEY_REASON
	add_child(key_settings)
	key_settings.popup_centered()
	key_settings.close_requested.connect(key_settings.hide)
	key_settings.visibility_changed.connect(func():
		if is_instance_valid(key_settings) and not key_settings.visible:
			key_settings.queue_free()
			if desktop and current == generation and failed and preview.text.is_empty(): discard())


func _error(message: String) -> void:
	_clear_keyboard_stop()
	failed = true
	send_enter = false
	submit_when_done = false
	processing = false
	status.text = message
	_reset_gesture()
	if is_instance_valid(active_client): active_client.cancel()
	capture.discard()
	_refresh()

func _refresh() -> void:
	button.modulate = Color("ff6688") if capture.recording else Color.WHITE
	button.icon = Icons.microphone() if capture.recording and press_started >= 0 else (Icons.stop() if bar.visible else Icons.microphone())
	preload("res://scenes/input/TouchFace.gd").update(button, {"button": "stop" if button.icon == Icons.stop() else "microphone"})
	button.tooltip_text = "Stop and send" if bar.visible else "Dictation: hold to talk, or tap to start and stop"
	button.disabled = capture.draining or dispatched
	preview.editable = not capture.is_busy() and not dispatched
	status.visible = not status.text.is_empty()
	if desktop: mic_changed.emit()
	_fit_preview()
	_layout_bar.call_deferred()

func send() -> void:
	if dispatched or capture.is_busy() or processing or preview.text.strip_edges().is_empty(): return
	if not is_instance_valid(host): _error("The destination pane is closed."); return
	if not server_epoch.is_empty() and (not is_instance_valid(server_connection) or server_connection.epoch != server_epoch):
		_error("The destination pane is closed. Your draft is still here.")
		return
	var id := PaneAddress.id(target)
	var text := preview.text
	var current := generation
	var destination := target
	var connection: Node = host.session_backend.connection
	var response: Dictionary
	if host.is_chromium_pane(target):
		if not host.chromiums.has(id):
			_error("The destination pane is closed. Your draft is still here.")
			return
		var chromium: Node = host.chromiums[id]
		var events := [{"method":"Input.insertText", "params":{"text":text}}]
		if send_enter:
			var enter := {"key":"Enter", "code":"Enter", "windowsVirtualKeyCode":13}
			events.append({"method":"Input.dispatchKeyEvent", "params":enter.merged({"type":"keyDown", "text":"\r"})})
			events.append({"method":"Input.dispatchKeyEvent", "params":enter.merged({"type":"keyUp"})})
		dispatched = true
		_refresh()
		for event in events:
			if not is_instance_valid(chromium) or chromium.primary_target_id != chromium_tab:
				_error("The chromium tab changed. Select the original tab before sending.")
				return
			response = await connection.remote_call(chromium.tab_id, "chromium.input", {"chromium":target, "event":event})
			if current != generation: return
			if response.has("error"): break
	elif host.sessions.has(id):
		dispatched = true
		_refresh()
		response = await connection.remote_call(id, "pane.send", {"target":target, "text":text, "enter":send_enter})
	else:
		_error("The destination pane is closed. Your draft is still here.")
		return
	if current != generation: return
	if response.has("error"):
		_error("Delivery was not confirmed. Check the pane before sending again; your draft is preserved.")
		return
	var follow := deferred_enter
	discard()
	if not is_instance_valid(host): return
	if follow != null and host.pane_focus == destination and host.is_terminal_pane(destination) and host.sessions.has(id) and host.session_backend.connection == connection:
		var vp: SubViewport = host.sessions[id].vp
		vp.push_input(follow, true)
		var up := follow.duplicate() as InputEventKey
		up.pressed = false
		vp.push_input(up, true)
	host.focus_pane(destination)


func discard() -> void:
	_clear_keyboard_stop()
	generation += 1
	send_enter = false
	_reset_gesture()
	if is_instance_valid(active_client): active_client.cancel()
	active_client = null
	capture.discard()
	processing = false
	failed = false
	dispatched = false
	submit_when_done = false
	preview_scroll.reset()
	preview.text = ""
	status.text = ""
	if _bar_focus() != null: _bar_focus().release_focus()
	bar.hide()
	_refresh()

func _notification(what: int) -> void:
	if what == NOTIFICATION_APPLICATION_PAUSED or (desktop and what == NOTIFICATION_WM_WINDOW_FOCUS_OUT and bar.visible):
		held_keys.clear()
		_clear_keyboard_stop()
		submit_when_done = false
		stop()

func _exit_tree() -> void:
	if is_instance_valid(active_client): active_client.cancel()
	if not desktop and is_instance_valid(button): button.queue_free()
