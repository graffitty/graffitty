extends "res://tests/unit/test_case.gd"
## The Main View outline and selection glow come from scene-core
## `workspace_outline` through SceneWorkspaceOutline. GPUI reads the same
## constants. The falloff and rounding are tested in Rust; this checks the
## binding and the StyleBoxFlat built from it.


func test_outline_spec_is_the_reference_style() -> void:
	var spec: Dictionary = ClassDB.instantiate("SceneWorkspaceOutline").spec()
	expect(spec.tint == Color("8ecaff"), "Outline and glow tint is #8ecaff")
	expect(is_equal_approx(spec.main_view_width, 4.0), "Main View border is 4 sheet units")
	expect(is_equal_approx(spec.glow_width, 9.0), "Selection glow reaches 9 sheet units")
	expect(is_equal_approx(spec.glow_alpha, 0.85), "Selection glow starts at 0.85 opacity")


func test_selection_glow_style_box_uses_the_shared_spec() -> void:
	var tools := preload("res://scenes/GraphWorkspaceTools.gd").new()
	tools._ready()
	var glow: StyleBoxFlat = tools.selection_glow
	expect(glow.shadow_color.is_equal_approx(Color("8ecaff", 0.85)), "Glow shadow is #8ecaff at 0.85")
	expect(glow.shadow_size == 9, "Glow shadow is 9 units at pane scale 1")
	expect(not glow.draw_center, "Glow leaves the pane centre clear")
	expect(is_equal_approx(tools.glow_width, 9.0), "Pane hit tests read the same glow width")
	tools.free()
