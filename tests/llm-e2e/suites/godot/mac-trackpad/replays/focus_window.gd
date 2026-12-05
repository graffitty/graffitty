extends SceneTree

func _initialize() -> void:
	root.title = "Graffitty focus test"
	root.size = Vector2i(320, 160)
	root.grab_focus()
	# Also leave on time if the parent test exits early.
	create_timer(20.0).timeout.connect(quit)
