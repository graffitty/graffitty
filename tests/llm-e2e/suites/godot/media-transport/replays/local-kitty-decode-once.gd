extends "../../../../replay/replay.gd"

# Look for the fixture in the final viewport. Measuring whole colored regions
# keeps antialiasing at the image boundary out of the comparison.
func marked_pixels(image: Image, magenta: bool) -> int:
	var count := 0
	for y in range(0, image.get_height(), 3):
		for x in range(0, image.get_width(), 3):
			var color := image.get_pixel(x, y)
			if color.b > 0.65 and ((magenta and color.r > 0.65 and color.g < 0.25) or (not magenta and color.g > 0.65 and color.r < 0.25)):
				count += 1
	return count

func play() -> void:
	await camera_at_rest()
	var terminal: Control = host.active_terminal()
	var pid: int = terminal.get_shell_pid()
	var fixture := Image.create_empty(96, 96, false, Image.FORMAT_RGBA8)
	var id := randi_range(1, 0x7fffffff)
	var baseline := await screen_image()
	for magenta: bool in [true, false]:
		fixture.fill(Color.MAGENTA if magenta else Color.CYAN)
		fixture.set_pixel(0, 0, Color.from_rgba8(id & 255, (id >> 8) & 255, (id >> 16) & 255, 0))
		var png := Marshalls.raw_to_base64(fixture.save_png_to_buffer())
		terminal.send_text("printf '\\033[2J\\033[5;1H\\033_Ga=T,f=100,i=%d,q=2;%s\\033\\\\'\r" % [id, png])
		await hold(1.0)
		var rendered := await screen_image()
		rendered.save_png(evidence_path("kitty-%s.png" % ("initial" if magenta else "replacement")))
		check(marked_pixels(rendered, magenta) > marked_pixels(baseline, magenta) + 80, "PTY upload paints the fixture color in the viewport")
		if not magenta:
			check(marked_pixels(rendered, true) <= marked_pixels(baseline, true) + 20, "Replacing the same image ID removes the old pixels")
	terminal.send_text("printf '\\033_Ga=d,d=I,i=%d,q=2\\033\\\\'\r" % id)
	await hold(1.0)
	var deleted := await screen_image()
	check(marked_pixels(deleted, false) <= marked_pixels(baseline, false) + 20, "Kitty delete removes the rendered image")
	check(terminal.get_shell_pid() == pid and pid > 0, "Original PTY survives replacement and deletion")
