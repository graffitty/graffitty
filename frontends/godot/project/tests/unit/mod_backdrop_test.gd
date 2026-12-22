extends "res://tests/unit/test_case.gd"
const Config := preload("res://graffitty/config.gd")
const PanelScript := preload("res://scenes/mods/PanelWindow.gd")

class BlurProbe extends "res://scenes/DesktopBlur.gd":
	var calls: Array = []
	var supported := true
	func _apply_native(_window: Window, enabled: bool, material: int) -> bool:
		calls.append({"enabled": enabled, "material": material})
		return supported

func test_mod_blur_respects_both_preferences_and_removes_disabled_backdrop() -> void:
	var blur := BlurProbe.new()
	var window := Window.new()
	blur.settings = Config.WindowSettings.new()
	blur.settings.background_blur = true
	blur.apply_to(window, true)
	expect(not blur.calls.back().enabled, "An opaque native window clears the backdrop even with blur enabled")
	window.transparent = true
	blur.apply_to(window, true)
	expect(blur.calls.back().enabled, "A translucent opted-in mod follows enabled user blur")
	blur.apply_to(window, false)
	expect(not blur.calls.back().enabled, "Opting out explicitly removes previous native blur")
	blur.settings.background_blur = false
	blur.apply_to(window, true)
	expect(not blur.calls.back().enabled, "A mod cannot override the user's disabled preference")
	blur.settings.background_blur = true
	blur.supported = false
	expect(not blur.apply_to(window, true), "Unsupported compositor reports no blur, without requiring a fallback")
	window.free()
	blur.free()

func test_all_builtin_panels_request_visible_blur() -> void:
	var registry := preload("res://scenes/mods/ModService.gd").registry()
	for name in registry:
		var manifest: Dictionary = registry[name]
		if manifest.get("host", "panel") not in ["panel", "bar"]: continue
		expect(manifest.get("background_blur") == true, name + " explicitly enables blur")
		var opacity: float = manifest.get("background_opacity", 1.0)
		expect(opacity > 0.0 and opacity < 1.0, name + " has a translucent background")
	var status_source := FileAccess.get_file_as_string("res://mods/status-line/main.js")
	expect(not status_source.contains(".bg(t.chrome)"), "Status line leaves its panel backdrop visible")

func test_docked_status_line_uses_panel_glass_without_a_second_tint() -> void:
	var status: Dictionary = preload("res://scenes/mods/ModService.gd").registry()["status-line"]
	var panel := PanelScript.new()
	panel.background_opacity = status.background_opacity
	panel.docked_background_opacity = status.docked_background_opacity
	panel.background_blur = status.background_blur
	panel._desktop = PanelContainer.new()
	panel._desktop.add_theme_stylebox_override("panel", StyleBoxFlat.new())
	panel._body = PanelContainer.new()
	panel._body.add_theme_stylebox_override("panel", StyleBoxFlat.new())
	panel._desktop.add_child(panel._body)
	panel.apply_background()
	var material := panel._desktop.material as ShaderMaterial
	expect(material != null, "Docked status line uses the panel blur shader")
	if material:
		expect(is_equal_approx(material.get_shader_parameter("surface_opacity"), 0.45), "Docked status line uses 45% tint")
	expect(panel._body.get_theme_stylebox("panel").bg_color.a == 0.0, "Status body leaves the glass visible")
	panel._desktop.free()
	panel.free()

## The surface a drag preview shows over a dock: the same stylebox the dock
## duplicates from the panel, holding the moved body as ListDockSpace does.
func _dock_preview(panel) -> PanelContainer:
	var preview := PanelContainer.new()
	preview.add_theme_stylebox_override("panel", panel._desktop.get_theme_stylebox("panel").duplicate())
	var layout := VBoxContainer.new()
	preview.add_child(layout)
	panel._body.get_parent().remove_child(panel._body)
	layout.add_child(panel._body)
	return preview

func _floating_panel(opacity: float, docked: float):
	var panel := PanelScript.new()
	panel.background_opacity = opacity
	panel.docked_background_opacity = docked
	panel.force_native = true
	panel.transparent = true
	panel._desktop = PanelContainer.new()
	panel._desktop.add_theme_stylebox_override("panel", StyleBoxFlat.new())
	panel._body = PanelContainer.new()
	panel._body.add_theme_stylebox_override("panel", StyleBoxFlat.new())
	panel.add_child(panel._body)
	panel.apply_background()
	return panel

func test_dock_preview_shows_the_docked_glass_before_release() -> void:
	var panel = _floating_panel(0.8, 0.45)
	var preview := _dock_preview(panel)
	expect(is_equal_approx(preview.get_theme_stylebox("panel").bg_color.a, 0.8), "The duplicated stylebox still carries the floating tint")
	panel.dress_dock_preview(preview)
	var glass := preview.material as ShaderMaterial
	expect(glass != null and glass.shader == preload("res://scenes/mods/panel_backdrop.gdshader"), "Hovering a dock shows the panel glass while dragging")
	expect(is_equal_approx(preview.get_theme_stylebox("panel").bg_color.a, 0.45), "The preview takes the docked tint while dragging")
	# Release: ListDockSpace.commit -> attach_to_dock moves the body to the dock.
	preview.get_child(0).remove_child(panel._body)
	panel._desktop.add_child(panel._body)
	panel.apply_background()
	var docked := panel._desktop.material as ShaderMaterial
	expect(docked != null, "The dock keeps the glass after release")
	if glass != null and docked != null:
		for name in ["radius", "surface_opacity", "tint_surface"]:
			expect(glass.get_shader_parameter(name) == docked.get_shader_parameter(name), "Release keeps the preview's glass " + name)
	expect(preview.get_theme_stylebox("panel").bg_color == panel._desktop.get_theme_stylebox("panel").bg_color, "Release keeps the preview's surface colour")
	preview.free()
	panel._desktop.free()
	panel.free()

func test_dock_preview_without_glass_stays_plain() -> void:
	for item in [{"blur": false, "radius": 12.0, "why": "a panel that opts out of blur"},
			{"blur": true, "radius": 0.0, "why": "a zero blur radius"}]:
		var panel = _floating_panel(0.8, -1.0)
		panel.background_blur = item.blur
		panel.background_blur_radius = item.radius
		var preview := _dock_preview(panel)
		preview.material = ShaderMaterial.new()
		panel.dress_dock_preview(preview)
		expect(preview.material == null, "The preview has no glass for " + item.why)
		expect(is_equal_approx(preview.get_theme_stylebox("panel").bg_color.a, 0.8), "Without a docked opacity the floating tint stays for " + item.why)
		preview.free()
		panel._desktop.free()
		panel.free()

func test_renderer_blur_radius_validation() -> void:
	for value in [0, 0.5, 12, 64.0]:
		expect(PanelScript.valid_blur_radius(value), "Accept finite radius " + str(value))
	for value in [-1, 65, INF, NAN, "12", true, null]:
		expect(not PanelScript.valid_blur_radius(value), "Reject invalid radius " + str(value))

func test_docked_blur_material_and_disable() -> void:
	var panel := PanelScript.new()
	panel.background_opacity = 0.8
	panel.force_native = false
	panel._desktop = PanelContainer.new()
	panel.apply_background()
	expect(panel._desktop.material is ShaderMaterial, "Dock surface uses renderer blur")
	expect(panel._desktop.material.get_shader_parameter("radius") == 12.0, "Default blur radius is 12 logical pixels")
	panel.background_blur_radius = 24.0
	panel.apply_background()
	expect(panel._desktop.material.get_shader_parameter("radius") == 24.0, "Radius is configurable")
	panel.background_blur_radius = 0.0
	panel.apply_background()
	expect(panel._desktop.material == null, "Zero radius removes shader")
	panel.background_blur_radius = 12.0
	panel.background_blur = false
	panel.apply_background()
	expect(panel._desktop.material == null, "Mod opt-out removes shader")
	panel.background_blur = true
	panel.background_opacity = 1.0
	panel.apply_background()
	expect(panel._desktop.material == null, "Opaque panels skip unnecessary blur")
	panel._desktop.free()
	panel.free()

func test_mod_blur_defaults_to_following_user_preference() -> void:
	var panel := PanelScript.new()
	expect(panel.background_blur, "Existing translucent mod manifests follow native blur by default")
	panel.background_blur = false
	expect(not panel.background_blur, "A panel may explicitly opt out")
	panel.free()
