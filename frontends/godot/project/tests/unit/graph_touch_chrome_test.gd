extends "res://tests/unit/test_case.gd"
## The graph reads input before GUI; touch chrome and held gestures must win.
const View := preload("res://scenes/WorkspaceView.gd")

func test_touch_chrome_and_a_held_gesture_keep_the_graph_still() -> void:
	var button := Control.new()
	button.position = Vector2(400, 600)
	button.size = Vector2(64, 64)
	expect(View.covers([button], Vector2(430, 630)), "A floating button owns the touch on it")
	expect(not View.covers([button], Vector2(100, 100)), "The graph still reacts away from chrome")
	# A held gesture raises a full-screen shield in the same group.
	var capture := preload("res://scenes/input/PointerHoverCapture.gd").new()
	expect(capture.shield.is_in_group(&"touch_chrome"), "The gesture shield counts as touch chrome")
	capture.shield.size = Vector2(1968, 2184)
	expect(View.covers([button, capture.shield], Vector2(100, 100)), "While a floating button is held, no wire highlights anywhere")
	capture.free()
	button.free()
