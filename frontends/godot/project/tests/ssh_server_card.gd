extends SceneTree

const Authentication := preload("res://scenes/remote/ClientAuthentication.gd")

func _initialize() -> void:
	run.call_deferred()

func until(condition: Callable) -> bool:
	var deadline := Time.get_ticks_msec() + 45000
	while not condition.call() and Time.get_ticks_msec() < deadline: await create_timer(.02).timeout
	return condition.call()

func run() -> void:
	var local: Node = load("res://scenes/terminal.tscn").instantiate()
	root.add_child(local)
	if not await until(func(): return is_instance_valid(local.host) and local.connection.connected):
		printerr("Local workspace did not open"); quit(1); return
	var url := "ssh://fixture"
	var saved := Authentication.save_connection({"url": url})
	if not saved.is_empty():
		printerr(saved); quit(1); return
	var manager: Node = root.get_node("TerminalApplication").show_servers(local)
	var row: Control = manager.cards[0].card
	row.show_actions()
	row.action.pressed.emit()
	if not row.spinner.visible or row.status.text != tr("Checking SSH connection…"):
		printerr("Server card did not show SSH progress"); quit(1); return
	var log_view: FoldableContainer = manager._ssh_logs[url]
	if not log_view.folded:
		printerr("SSH log must start collapsed"); quit(1); return
	log_view.folded = false
	var prompts := 0
	var expected := int(OS.get_environment("GFT_TEST_MIN_SSH_PROMPTS"))
	var canceled := false
	var deadline := Time.get_ticks_msec() + 45000
	while Time.get_ticks_msec() < deadline:
		if manager._ssh_prompts.has(url):
			var form: Control = manager._ssh_prompts[url]
			if expected == 0:
				printerr("Unexpected SSH interaction"); quit(1); return
			if not canceled:
				canceled = true
				form.get_node("Controls/Cancel").pressed.emit()
				if row.spinner.visible or row.status.text != tr("SSH connection canceled."):
					printerr("Cancel did not restore the SSH card"); quit(1); return
				await process_frame
				row.activated.emit()
				continue
			var question: String = form.get_child(0).raw_prompt
			var field: LineEdit = form.get_node("Controls/Answer")
			if not field.secret or not form.is_visible_in_tree() or not manager.cards[0].card.is_ancestor_of(form) or form.get_index() >= log_view.get_index():
				printerr("SSH prompt not visible in the card or input not masked"); quit(1); return
			if "fingerprint" in question:
				field.text = "yes"
			elif "passphrase" in question:
				field.text = "fixture-passphrase"
			elif "password" in question:
				var language = root.get_node("Localization")
				var original: String = language.choice
				language.set_language("ko", false)
				await process_frame
				if form.get_child(0).text != "fixture 계정 비밀번호:" or field.accessibility_name != form.get_child(0).text:
					printerr("SSH account password prompt was not localized"); quit(1); return
				language.set_language(original, false)
				field.text = "fixture-password"
				manager._refresh_list()
				if field.text != "fixture-password" or not field.has_focus() or not manager.cards[0].card.is_ancestor_of(form):
					printerr("Card refresh lost the pending SSH password"); quit(1); return
			else:
				printerr("Unexpected SSH prompt"); quit(1); return
			await process_frame
			var cancel: Button = form.get_node("Controls/Cancel")
			var submit: Button = form.get_node("Controls/Submit")
			if cancel.icon == null or not cancel.text.is_empty() or cancel.accessibility_name != tr("Cancel") or cancel.get_theme_color("icon_normal_color") != manager.cards[0].card.DANGER:
				printerr("SSH cancel must show a named red close icon"); quit(1); return
			if submit.icon == null or not submit.text.is_empty() or submit.accessibility_name != tr("Continue"):
				printerr("SSH submit must show a named Enter icon"); quit(1); return
			if cancel.size != submit.size or cancel.size.x != 44:
				printerr("SSH actions must both be 44 units wide: ", cancel.size, ", ", submit.size); quit(1); return
			for button: Button in [cancel, submit]:
				var caption_width := button.get_theme_font("font").get_string_size(button.tr(button.text), HORIZONTAL_ALIGNMENT_LEFT, -1, button.get_theme_font_size("font_size")).x
				if button.size.x < caption_width + button.get_theme_stylebox("normal").get_minimum_size().x - 1 or button.global_position.y != field.global_position.y:
					printerr("SSH action caption clipped or on the wrong row"); quit(1); return
			if submit.global_position.x <= cancel.global_position.x or cancel.global_position.x < field.get_global_rect().end.x:
				printerr("SSH actions must follow the input, with Continue last"); quit(1); return
			if "fingerprint" in question:
				submit.pressed.emit()
			else:
				var enter := InputEventKey.new()
				enter.keycode = KEY_ENTER
				enter.pressed = true
				manager.push_input(enter, true)
				enter.pressed = false
				manager.push_input(enter, true)
			if not field.text.is_empty():
				printerr("SSH answer was not submitted"); quit(1); return
			prompts += 1
		if manager.client != local and manager.client.connection.connected and is_instance_valid(manager.client.host):
			if prompts != expected:
				printerr("Expected inline SSH prompts"); quit(1); return
			if manager._ssh_logs[url] != log_view or log_view.folded or not log_view.visible:
				printerr("Connection log lost across card refresh"); quit(1); return
			var output: String = log_view.output.text
			if not "Reusing Graffitty" in output or "fixture-password" in output or "fixture-passphrase" in output or "credential_id" in output:
				printerr("SSH diagnostics missing or private data visible"); quit(1); return
			var hold := OS.get_environment("GFT_TEST_SSH_HOLD_SECONDS").to_int()
			for second in hold:
				await create_timer(1).timeout
				if not manager.client.connection.connected:
					printerr("SSH connection dropped"); quit(1); return
			if "Reconnecting SSH tunnel" in log_view.output.text or "PowerShell 7" in log_view.output.text:
				printerr("Healthy connection repeatedly restarted its SSH process"); quit(1); return
			log_view.append_line("\u001b[31mSSH diagnostic\u001b[0m")
			if not log_view.output.text.ends_with("\nSSH diagnostic"):
				printerr("ANSI codes visible in log"); quit(1); return
			for index in 100: log_view.append_line("line %d" % index)
			await process_frame
			await process_frame
			var scroll: VScrollBar = log_view.output.view.get_v_scroll_bar()
			if log_view.output.size.y > log_view.MAX_HEIGHT or scroll.max_value <= scroll.page:
				printerr("Long log did not scroll at bounded height"); quit(1); return
			manager.show()
			manager.size = Vector2i(840, 400)
			manager._fit_page()
			await process_frame
			await process_frame
			var list: ScrollContainer = manager.chooser.row_scroll
			list.ensure_control_visible(log_view.output)
			await process_frame
			if list.get_v_scroll_bar().max_value <= list.get_v_scroll_bar().page:
				printerr("Fixture needs a scrollable outer server list"); quit(1); return
			var at: Vector2 = log_view.output.get_global_rect().intersection(list.get_global_rect()).get_center()
			var outer_before := list.scroll_vertical
			var pan := InputEventPanGesture.new()
			pan.position = at
			pan.delta = Vector2(0, -12)
			scroll.value = scroll.max_value / 2
			var before := scroll.value
			manager.push_input(pan, true)
			if scroll.value >= before or list.scroll_vertical != outer_before:
				printerr("Trackpad missed inner log: point ", at, ", rows ", list.get_global_rect(), ", filter ", log_view.output.mouse_filter, ", positions ", before, " -> ", scroll.value, ", outer ", outer_before, " -> ", list.scroll_vertical); quit(1); return
			if OS.get_name() == "macOS" and (before - scroll.value) * log_view.output.view.get_line_height() <= absf(pan.delta.y):
				printerr("Log used raw macOS pan units instead of terminal scroll speed"); quit(1); return
			for style in ["title_panel", "title_hover_panel"]:
				var header: StyleBoxFlat = log_view.get_theme_stylebox(style)
				if header.corner_radius_bottom_left or header.corner_radius_bottom_right:
					printerr("Expanded log header has rounded inner corners"); quit(1); return
			var body: StyleBoxFlat = log_view.get_theme_stylebox("panel")
			if body.corner_radius_top_left or body.corner_radius_top_right:
				printerr("Log body has rounded inner corners"); quit(1); return
			var wheel := InputEventMouseButton.new()
			wheel.position = at
			wheel.button_index = MOUSE_BUTTON_WHEEL_UP
			wheel.pressed = true
			before = scroll.value
			manager.push_input(wheel, true)
			if scroll.value >= before or list.scroll_vertical != outer_before:
				printerr("Wheel missed inner log"); quit(1); return
			scroll.value = 0
			pan.set_meta("scroll_phase", "began")
			manager.push_input(pan, true)
			if log_view.output.elastic.get_stretch() >= 0 or list.stretch != 0:
				printerr("Log did not rubber-band independently at the top"); quit(1); return
			pan.set_meta("scroll_phase", "ended")
			pan.delta = Vector2.ZERO
			manager.push_input(pan, true)
			if not await until(func(): return is_zero_approx(log_view.output.view.position.y)):
				printerr("Log did not settle after release"); quit(1); return
			var expanded_height := log_view.get_combined_minimum_size().y
			log_view.folded = true
			await process_frame
			if log_view.get_combined_minimum_size().y >= expanded_height:
				printerr("Folding did not shrink the server card"); quit(1); return
			log_view.append_line("x".repeat(log_view.MAX_CHARACTERS + 10))
			if log_view.output.text.length() > log_view.MAX_CHARACTERS:
				printerr("Log retention exceeded the limit"); quit(1); return
			manager.client.ssh_tunnel._finish(1)
			if manager.client.connection.enabled:
				printerr("Client continued retrying an expired tunnel"); quit(1); return
			print("PASS server card showed progress, handled ", prompts, " inline prompts and opened the remote workspace")
			quit(0); return
		if not manager._ssh_launches.has(url) and manager._ssh_status.has(url):
			printerr(manager._ssh_status[url]); quit(1); return
		await create_timer(.03).timeout
	printerr("SSH card did not finish connecting"); quit(1)
