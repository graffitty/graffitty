extends RefCounted
## Profiles use the oriented physical mobile display size, not the viewport or
## IME area. Cover/inner screens each have independent portrait and landscape
## layouts. The key, file name and seeding rule are scene-core's
## `floating_profile` (through `FloatingButtonLayout`), shared with GPUI.
##
## The unqualified file is the default layout used to initialize each new
## size.

static func key(size: Vector2i) -> String:
	return FloatingButtonLayout.profile_key(size)

static func path(base: String, size: Vector2i) -> String:
	return FloatingButtonLayout.profile_path(base, size)

static func load_profile(base: String, size: Vector2i) -> ConfigFile:
	var config := ConfigFile.new()
	var target := path(base, size)
	var default_path: String = FloatingButtonLayout.profile_seed(base, size)
	if config.load(target) != OK and not default_path.is_empty():
		config.load(default_path)
		DirAccess.make_dir_recursive_absolute(target.get_base_dir())
		config.save(target)
	return config
