extends "res://tests/unit/test_case.gd"
const Board := preload("res://scenes/MonitorArrangement.gd").Board

func test_edges_snap_only_to_nearby_screens() -> void:
	var screens := {0: Rect2(0, 0, 500, 300), 1: Rect2(-300, -50, 300, 200)}
	var display := Rect2(495, 3, 300, 200)
	expect(Board.snapped_origin(display, screens, 1, 8) == Vector2(500, 0), "Snap a shared edge and aligned tops")
	display.position = Vector2(-305, 90)
	expect(Board.snapped_origin(display, screens, 1, 8) == Vector2(-300, 90), "Snap an output on the left")
	display.position = Vector2(525, 30)
	expect(Board.snapped_origin(display, screens, 1, 8) == display.position, "Keep the requested gap")
	display.position = Vector2(496, 600)
	expect(Board.snapped_origin(display, screens, 1, 8) == display.position, "Distant screens cannot attract a parallel edge")
