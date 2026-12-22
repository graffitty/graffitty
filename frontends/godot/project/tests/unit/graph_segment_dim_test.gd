extends "res://tests/unit/test_case.gd"
const Geometry := preload("res://scenes/GraphLinkGeometry.gd")


func test_segment_dim_matches_core_visible_and_inactive_thresholds() -> void:
	var viewport := Vector2(1000.0, 800.0)
	# Both endpoints offscreen by 0%, 5% and 20% of width -> 1.0, 0.5, 0.05.
	expect(is_equal_approx(Geometry.segment_dim(Vector2(0.0, 200.0), Vector2(-120.0, 200.0), viewport), 1.0), "0% offscreen stays 1.0")
	expect(is_equal_approx(Geometry.segment_dim(Vector2(-50.0, 200.0), Vector2(-120.0, 200.0), viewport), 0.5), "5% offscreen dims to 0.5")
	expect(is_equal_approx(Geometry.segment_dim(Vector2(-200.0, 200.0), Vector2(-300.0, 200.0), viewport), 0.05), "20% offscreen clamps to 0.05")
	# Any visible endpoint remains fully active (1.0).
	expect(is_equal_approx(Geometry.segment_dim(Vector2(-500.0, 0.0), Vector2(40.0, 0.0), viewport), 1.0), "Visible endpoint keeps dim at 1.0")
	# Vertical overshoot normalizes by viewport width.
	expect(is_equal_approx(Geometry.segment_dim(Vector2(200.0, -50.0), Vector2(200.0, -150.0), viewport), 0.5), "Vertical overshoot uses viewport width")
