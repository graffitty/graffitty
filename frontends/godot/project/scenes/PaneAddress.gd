extends RefCounted

const CHROMIUM_BASE := 1 << 32

static func key(surface: int) -> String:
	return "c%d" % (surface - CHROMIUM_BASE) if surface > CHROMIUM_BASE else "t%d" % surface

static func id(address: String) -> int:
	# A pane ordinal fits in ten decimal digits. Graph IDs can contain much
	# longer digit strings, which String.to_int() would report as overflow.
	var digits := address.substr(1)
	if digits.length() > 10 or not digits.is_valid_int():
		return -1
	var ordinal := digits.to_int()
	if ordinal < 1 or ordinal >= CHROMIUM_BASE or str(ordinal) != digits:
		return -1
	match address.left(1):
		"t": return ordinal
		"c": return CHROMIUM_BASE + ordinal
	return -1
