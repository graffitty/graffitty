extends "res://tests/unit/test_case.gd"
## Cmd+B holds the frame on screen until the server's `layout_applied`, then
## slides over the reflowed workspace. A hold that gives up while the reply
## is still on its way slides the old grid and then pops in the reflow: the
## workspace changes twice. Latencies below were measured from the toggle to
## `layout_applied` on a private Windows server (dock-toggle camera trace).
const Transition := preload("res://scenes/DockVisibilityTransition.gd")
const FRAME_MS := 16
## Measured toggle-to-`layout_applied` latencies, in ms, debug and release
## servers (rounded up to the harness's 60-70 ms frames).
const MEASURED := [62, 83, 88, 93, 99, 105, 149, 151, 161, 166, 171, 181, 199, 215, 219, 227]
## Longest an unresponsive server may freeze the screen.
const FREEZE_LIMIT_MS := 400


## Frame-by-frame hold with the server answering at `answer_ms`: the step
## that ended it and when.
static func _run(answer_ms: int) -> Array:
	var elapsed := 0
	for frame in range(1, 200):
		elapsed = frame * FRAME_MS
		var step := Transition.hold_step(frame, elapsed, func(): return elapsed >= answer_ms)
		if step != "wait": return [step, elapsed]
	return ["wait", elapsed]


func test_measured_server_replies_end_the_hold_on_layout_applied() -> void:
	for answer in MEASURED:
		var result := _run(answer)
		expect(result[0] == "resume" and result[1] - answer < FRAME_MS,
			"A reply after %d ms ends the hold on layout_applied, so the slide shows the reflow once (%s)" % [answer, result])


func test_an_unresponsive_server_freezes_the_screen_only_briefly() -> void:
	var result := _run(1 << 30)
	expect(result[0] == "expired" and result[1] <= FREEZE_LIMIT_MS,
		"Without layout_applied the slide moves anyway within %d ms (%s)" % [FREEZE_LIMIT_MS, result])


func test_readiness_on_the_reservation_frame_is_not_the_new_layout() -> void:
	expect(Transition.hold_step(1, 0, func(): return true) == "wait",
		"Before the workspace claims its new area, settled readiness is stale")
	expect(Transition.hold_step(2, FRAME_MS, func(): return true) == "resume", "The next frame resumes on readiness")
