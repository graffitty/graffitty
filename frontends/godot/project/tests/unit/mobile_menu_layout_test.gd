extends "res://tests/unit/test_case.gd"
## MobileMenu's widths come from scene-core's `mobile_menu`, which GPUI draws too.

func test_reflow_fits_icons_and_screen() -> void:
	var wide: Dictionary = MobileMenuLayout.reflow(5, 800.0, 1.0)
	expect(is_equal_approx(wide.full, 284.0) and is_equal_approx(wide.width, 284.0), "Five icons, the collapse button and margins: %s" % wide)
	expect(is_equal_approx(wide.row, 268.0) and is_equal_approx(wide.height, 44.0), "The row fills the bar inside its margins: %s" % wide)
	expect(is_equal_approx(MobileMenuLayout.reflow(5, 200.0, 1.0).width, 176.0), "No wider than the screen less 24")
	expect(is_equal_approx(MobileMenuLayout.reflow(5, 40.0, 1.0).width, 60.0), "Never under the collapsed pill")

func test_reflow_follows_expansion_progress() -> void:
	expect(is_equal_approx(MobileMenuLayout.reflow(5, 800.0, 0.0).width, 60.0), "Collapsed pill")
	expect(is_equal_approx(MobileMenuLayout.reflow(5, 800.0, 0.5).width, 172.0), "Halfway between pill and bar")
	expect(is_equal_approx(MobileMenuLayout.expand_seconds(), 0.24), "The bar moves over 0.24 s")
