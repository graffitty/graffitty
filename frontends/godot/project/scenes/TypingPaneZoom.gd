extends ScenePaneZoom
## Keep the control at its layout position. The shared pose moves its ink.
func apply(pane: Control, key: String, rect: Rect2, amount: float, bounds := Rect2()) -> void:
	var pose := control_pose(key, rect, amount, bounds)
	pane.pivot_offset = Vector2(pose.x, pose.y)
	pane.scale = Vector2.ONE * pose.z
