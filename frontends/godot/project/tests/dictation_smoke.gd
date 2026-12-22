extends "../../../../tests/llm-e2e/replay/replay.gd"

const Dictation := preload("res://scenes/input/Dictation.gd")
const Floating := preload("res://scenes/input/FloatingButtons.gd")

class FixtureCapture extends "res://scenes/input/DictationCapture.gd":
	func start() -> String:
		rate = 48000
		recording = true
		return ""
	func stop() -> void:
		_complete()
	func _process(_dt: float) -> void: pass

class FixtureLive extends RefCounted:
	var chunks := 0
	var stops := 0
	var canceled := false
	func begin_live(provider: String, model: String, key: String) -> String:
		assert(provider == "openai" and model == "gpt-live-transcribe" and key == "fixture")
		return ""
	func append_live(chunk: PackedByteArray) -> String:
		assert(chunk == PackedByteArray([1, 2]))
		chunks += 1
		return ""
	func finish_live() -> String:
		stops += 1
		return ""
	func poll_live() -> Dictionary:
		return {"text":"final words" if stops else "draft", "done":stops > 0}
	func cancel_live() -> void:
		canceled = true

func direct_openai() -> void:
	for abort in [false, true]:
		var client := preload("res://scenes/input/ClientDictation.gd").new()
		var fixture := FixtureLive.new()
		client.protocol = fixture
		host.add_child(client)
		var events := []
		client.changed.connect(func(text: String): events.append(text))
		client.finished.connect(func(): events.append("finished"))
		client.start({"provider":"openai", "model":"gpt-live-transcribe", "password":"fixture"})
		client.accept(PackedByteArray([1, 2]))
		await process_frame
		await process_frame
		check(fixture.chunks == 1 and events == ["draft"], "Direct recording streams and previews before Stop")
		client.stop()
		client.stop()
		if abort: client.cancel()
		await create_timer(.12).timeout
		check(fixture.stops == 1 and fixture.canceled and events == (["draft"] if abort else ["draft", "final words", "finished"]), "OpenAI completion honors Stop and Cancel")
		client.free()

func audio(dictation: Node, count := 4817) -> void:
	var frames := PackedVector2Array()
	frames.resize(count)
	frames.fill(Vector2(.001, .001))
	dictation.capture.consume(frames)

func settled(dictation: Node) -> void:
	var deadline := Time.get_ticks_msec() + 15000
	# Chromium sends text, key down and key up as separate asynchronous calls.
	while (dictation.processing or dictation.dispatched) and not dictation.failed and Time.get_ticks_msec() < deadline:
		await process_frame
	check(not dictation.processing and not dictation.dispatched, "Transcription and delivery finished: " + dictation.status.text)
	await hold(.15)

func finger(index: int, at: Vector2, pressed: bool) -> void:
	var event := InputEventScreenTouch.new()
	event.index = index
	event.position = at
	event.pressed = pressed
	root.push_input(event, true)

func finger_drag(index: int, from: Vector2, to: Vector2) -> void:
	var event := InputEventScreenDrag.new()
	event.index = index
	event.position = to
	event.relative = to - from
	root.push_input(event, true)

func live_preview(dictation: Node, text: String) -> void:
	# Change the mock provider's next response, then send real audio through
	# the live transport. Polling must keep returning the same long transcript.
	var request := HTTPRequest.new()
	root.add_child(request)
	var error := request.request(OS.get_environment("GRAFFITTY_DICTATION_TEST_PROVIDER_CONTROL"), PackedStringArray(), HTTPClient.METHOD_POST, text)
	check(error == OK, "Provider fixture accepts the preview update request")
	if error != OK:
		request.queue_free()
		return
	var response: Array = await request.request_completed
	check(response[1] == 204, "Provider fixture updates its live transcript")
	request.queue_free()
	audio(dictation)
	var deadline := Time.get_ticks_msec() + 5000
	var expected := text.strip_edges()
	while dictation.preview.text != expected and Time.get_ticks_msec() < deadline: await process_frame
	check(dictation.preview.text == expected, "Long transcript arrives through the provider/server/client transport")
	await hold(.2)

func preview_scrolling(dictation: Node, floating: Node) -> void:
	var text := "음성 입력을 계속하면서 이전 문장도 읽을 수 있습니다. ".repeat(120)
	await live_preview(dictation, text)
	var scroll: Control = dictation.preview_scroll
	var bar: ScrollBar = dictation.preview.get_v_scroll_bar()
	check(bar.visible and scroll._at_end(), "Long unbroken dictation follows the last wrapped line: %d chars, %s/%s, %s" % [dictation.preview.text.length(), dictation.preview.scroll_vertical, scroll._end(), scroll.size])
	var mic: Vector2 = dictation.button.get_global_rect().get_center()
	finger(0, mic, true)
	check(not dictation.slide_hint.visible, "Pressing Stop does not flash the cancel hint")
	await hold(Floating.HOLD_MS / 1000.0 + 0.1)
	check(dictation.slide_hint.visible, "Holding Stop reveals the cancel hint after the hold delay")
	check(floating._gesture.get("pointer", -1) == 0 and dictation.capture.recording, "First finger holds the microphone")
	var at: Vector2 = scroll.get_global_rect().get_center()
	finger(1, at, true)
	finger_drag(1, at, at + Vector2(0, 55))
	var offset: float = dictation.preview.scroll_vertical
	check(not scroll.follow_end and offset < scroll._end(), "A second finger can scroll the preview through microphone capture: finger=%s, %s/%s" % [scroll._finger, offset, scroll._end()])
	check(floating._gesture.get("pointer", -1) == 0 and dictation.capture.recording, "Preview scrolling leaves the microphone's finger and recording intact")
	await live_preview(dictation, text + text)
	check(is_equal_approx(dictation.preview.scroll_vertical, offset), "Incoming words keep the second finger's reading position")
	await hold(.12)
	finger(1, at + Vector2(0, 55), false)
	await hold(.1)
	check(dictation.capture.recording and floating._gesture.get("pointer", -1) == 0, "Lifting the scrolling finger never stops or sends the recording")
	# Scroll back to the end with another touch while the mic stays held.
	finger(1, at, true)
	finger_drag(1, at, at - Vector2(0, 20000))
	await hold(.12)
	finger(1, at - Vector2(0, 20000), false)
	await hold(1.0)
	check(scroll.follow_end and scroll._at_end(), "Returning to the end resumes following during microphone hold")
	await live_preview(dictation, text.repeat(3))
	check(scroll._at_end(), "Later live words follow after the second finger returns to the end")
	check(not host.dictation_preview or dictation.owns_keyboard(), "Preview keyboard ownership stays consistent after touch scrolling")

func desktop_mic_hint() -> void:
	var mic := Dictation.new()
	mic.desktop = true
	mic.host = host
	mic.capture.free()
	mic.capture = FixtureCapture.new()
	host.add_child(mic)
	var bounds := Rect2(350, root.get_visible_rect().size.y - 32, 28, 28)
	mic._begin_press(bounds.get_center(), bounds)
	check(mic.capture.recording and not mic.slide_hint.visible, "Status mic records immediately without a cancel hint")
	mic._release()
	await hold(0.2)
	mic._begin_press(bounds.get_center(), bounds)
	await hold(0.2)
	check(not mic.slide_hint.visible, "The first tap's timer cannot reveal a hint on a second press")
	await hold(0.25)
	check(mic.slide_hint.is_visible_in_tree(), "A continuous status mic hold reveals the cancel hint")
	mic._drag(Vector2.LEFT * 100)
	check(not mic.slide_hint.visible and not mic.bar.visible, "Cancel hides the status mic hint and preview")
	mic.free()

func play() -> void:
	var output := OS.get_environment("GRAFFITTY_DICTATION_TEST_OUTPUT")
	if output.is_empty():
		output = OS.get_cache_dir().path_join("graffitty-dictation-%d" % OS.get_process_id())
	await direct_openai()
	# The remaining scenarios use the private server and its mock provider.
	for key in ["GRAFFITTY_GEMINI_API_KEY", "GRAFFITTY_OPENAI_API_KEY"]: OS.unset_environment(key)
	await desktop_mic_hint()
	var dictation := Dictation.new()
	var floating := Floating.new()
	host.add_child(floating)
	dictation.floating = floating
	dictation.capture.free()
	dictation.capture = FixtureCapture.new()
	dictation.host = host
	host.add_child(dictation)
	var source: String = host.pane_focus
	var source_id := PaneAddress.id(source)
	dictation._press()
	dictation._release()
	audio(dictation)
	var deadline := Time.get_ticks_msec() + 10000
	while dictation.preview.text.is_empty() and Time.get_ticks_msec() < deadline: await process_frame
	check(dictation.capture.recording and dictation.preview.text == "Interim words", "Live words appear before stopping, with no client key: " + dictation.status.text)
	check(is_instance_valid(dictation.active_client) and dictation.active_client.offset > 0 and dictation.active_client.offset < 960, "Live transport uses compressed Opus, not the 9600-byte PCM chunk")
	check(dictation.bar.position.y > root.get_visible_rect().size.y / 2, "Preview sits at the bottom")
	check(dictation.bar.get_global_rect().end.y <= root.get_visible_rect().size.y - 70, "Preview clears the microphone row")
	check(dictation.discard_button.is_visible_in_tree(), "Preview has a cancel cross")
	var localization: Node = root.get_node("Localization")
	var original_language: String = localization.choice
	localization.set_language("fr", false)
	await process_frame
	check(dictation.slide_hint.text == "< Faire glisser pour annuler", "French gesture hint is concise")
	check(dictation.preview.text == "Interim words", "Dictated content is never translated")
	localization.set_language(original_language, false)
	await preview_scrolling(dictation, floating)
	if DisplayServer.get_name() != "headless":
		await hold(.2)
		root.get_texture().get_image().save_png(output + ".png")
	var origin: Vector2 = dictation.button.position
	floating._move(origin + Vector2(26, 26) - Vector2(100, 0))
	deadline = Time.get_ticks_msec() + 1000
	while dictation.button.position != origin and Time.get_ticks_msec() < deadline: await process_frame
	check(not dictation.bar.visible and dictation.preview.text.is_empty() and dictation.button.position == origin, "Slide left cancels and restores the microphone")
	check(floating._gesture.is_empty(), "Canceled finger cannot release into Send")
	# Tap then cross cancellation must also discard already-visible words.
	dictation._press()
	check(not dictation.slide_hint.visible, "A tap starts recording without showing the slide hint")
	dictation._release()
	audio(dictation)
	await hold(.5)
	check(not dictation.slide_hint.visible, "The hold timer cannot show the hint after release")
	dictation.discard_button.pressed.emit()
	await hold(.2)
	check(not dictation.bar.visible and dictation.preview.text.is_empty(), "Cross cancels and late responses cannot reopen the preview")
	# Real terminal paste: hold/release submits a word captured before setup,
	# waits for final correction, inserts once, and never presses Enter.
	await host.session_backend.connection.remote_call(source_id, "pane.send", {"enter":true, "text":"read -r line; printf '%s' \"$line\" > '" + output + "'"})
	await hold(.3)
	dictation._press()
	audio(dictation, 480)
	dictation._drag(Vector2.UP * 100)
	dictation._drag(Vector2.ZERO)
	dictation.press_started -= 500
	dictation._release()
	check(dictation.bar.visible and dictation.processing, "Release waits for final transcription")
	await settled(dictation)
	check(not dictation.failed and not dictation.bar.visible, "Final short word auto-sends on hold release: " + dictation.status.text)
	await dictation.send()
	check(not FileAccess.file_exists(output), "Sending does not press Enter")
	await host.session_backend.connection.remote_call(source_id, "terminal.press", {"key":"Enter"})
	await hold(.3)
	check(FileAccess.get_file_as_string(output) == "안녕 final words", "Only the final corrected transcript is inserted once")
	var submitted := output + ".submitted"
	await host.session_backend.connection.remote_call(source_id, "pane.send", {"enter":true, "text":"read -r line; printf '%s' \"$line\" > '" + submitted + "'"})
	await hold(.3)
	dictation._press()
	audio(dictation, 480)
	dictation._drag(Vector2.UP * 100)
	dictation._release()
	await settled(dictation)
	await hold(.3)
	check(FileAccess.file_exists(submitted) and FileAccess.get_file_as_string(submitted) == "안녕 final words", "Sliding up submits the final transcript to the terminal")
	# Latched recording's square sends into the originally focused chromium field.
	var created: Dictionary = await host.session_backend.connection.remote_call(source_id, "chromium.create", {"url":"about:blank"})
	var chromium_key: String = created.get("result", {}).get("chromium", "")
	var id := PaneAddress.id(chromium_key)
	deadline = Time.get_ticks_msec() + 15000
	while not host.chromiums.has(id) and Time.get_ticks_msec() < deadline: await process_frame
	check(host.chromiums.has(id), "Chromium is available for dictation")
	if not host.chromiums.has(id): return
	var chromium: Node = host.chromiums[id]
	# The pane can appear before its first browser target is published.
	deadline = Time.get_ticks_msec() + 15000
	while (not chromium.chromium_ready or chromium.primary_target_id.is_empty()) and Time.get_ticks_msec() < deadline:
		await process_frame
	if not check(chromium.chromium_ready and not chromium.primary_target_id.is_empty(), "Chromium has a destination tab before recording"): return
	await chromium.request("cdp", {"method":"Runtime.evaluate", "params":{"expression":"document.body.innerHTML='<textarea></textarea>'; document.querySelector('textarea').focus()"}})
	host.focus_pane(chromium_key)
	dictation._press()
	check(not dictation.slide_hint.visible, "A tap starts recording without showing the slide hint")
	dictation._release()
	audio(dictation)
	await hold(.5)
	check(not dictation.slide_hint.visible, "The hold timer cannot show the hint after release")
	dictation._press()
	check(dictation.capture.recording, "Stop tap keeps the microphone alive until release")
	dictation._drag(Vector2.UP * 100)
	dictation._release()
	await settled(dictation)
	var result: Dictionary = await chromium.request("cdp", {"method":"Runtime.evaluate", "params":{"expression":"document.querySelector('textarea').value", "returnByValue":true}})
	check(result.get("result", {}).get("result", {}).get("value", "") == "안녕 final words\n", "Sliding the square up inserts the final text and one Enter into Chromium")
	# Lifecycle stop preserves a draft, and server incarnation changes block send.
	host.focus_pane(source)
	dictation._press()
	dictation._release()
	audio(dictation)
	dictation.stop()
	await settled(dictation)
	check(dictation.bar.visible and dictation.preview.text == "안녕 final words", "Lifecycle stop never submits on the user's behalf")
	dictation.server_epoch = "different-server-incarnation"
	await dictation.send()
	check(not dictation.dispatched and not dictation.preview.text.is_empty(), "Server restart cannot redirect a preserved draft")
	dictation.discard()
	dictation.queue_free()
	floating.queue_free()
	print("DICTATION_SMOKE_REPLAY_PASS")
