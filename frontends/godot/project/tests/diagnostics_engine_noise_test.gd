extends SceneTree
## Known engine warnings stay in the log file but out of the messages panel.

const Diagnostics := preload("res://graffitty/diagnostics.gd")


func _init() -> void:
	var noise := Diagnostics.AppLogger.engine_noise
	var failures := 0
	for case in [
		[noise.call("drivers/unix/net_socket_unix.cpp", "set_tcp_no_delay_enabled"), true, "TCP_NODELAY on a reset socket"],
		[noise.call("drivers/unix/net_socket_unix.cpp", "set_reuse_address_enabled"), false, "other socket options"],
		[noise.call("res://scenes/remote/SecureWebSocketPeer.gd", "poll"), false, "Graffitty scripts"],
	]:
		if case[0] != case[1]:
			failures += 1
			printerr("FAIL: %s: expected %s" % [case[2], case[1]])
	print("diagnostics engine noise: %s" % ("PASS" if failures == 0 else "FAIL"))
	quit(1 if failures else 0)
