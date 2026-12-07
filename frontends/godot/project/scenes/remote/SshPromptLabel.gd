extends Label
## OpenSSH supplies hostnames, fingerprints, and provider-specific challenges verbatim.
var raw_prompt := ""
var answer_field: LineEdit

func configure(prompt: String, field: LineEdit) -> void:
	raw_prompt = prompt
	answer_field = field
	auto_translate_mode = Node.AUTO_TRANSLATE_MODE_DISABLED
	_refresh()

func _notification(what: int) -> void:
	if what == NOTIFICATION_TRANSLATION_CHANGED and is_instance_valid(answer_field): _refresh()

func _refresh() -> void:
	var lines := raw_prompt.split("\n")
	for i in lines.size():
		lines[i] = _line(lines[i])
	text = "\n".join(lines)
	answer_field.accessibility_name = text

func _line(raw: String) -> String:
	var line := raw.strip_edges()
	if line.to_lower() in ["password:", "account password:"]:
		return TranslationServer.translate("Account password:")
	for suffix in ["'s password:", " account password:"]:
		if line.ends_with(suffix):
			return TranslationServer.translate("Account password for %s:") % line.trim_suffix(suffix)
	if line.begins_with("Enter passphrase for key ") and line.ends_with(":"):
		return TranslationServer.translate("Passphrase for SSH key %s:") % line.trim_prefix("Enter passphrase for key ").trim_suffix(":")
	if line.begins_with("The authenticity of host ") and line.ends_with(" can't be established."):
		return TranslationServer.translate("The authenticity of host %s can't be established.") % line.trim_prefix("The authenticity of host ").trim_suffix(" can't be established.")
	if " key fingerprint is " in line:
		var parts := line.trim_suffix(".").split(" key fingerprint is ", true, 1)
		return TranslationServer.translate("%s key fingerprint: %s") % [parts[0], parts[1]]
	if line == "This key is not known by any other names.":
		return TranslationServer.translate("This key is not known by any other names.")
	if line == "Are you sure you want to continue connecting (yes/no/[fingerprint])?":
		return TranslationServer.translate("Continue connecting? Enter yes, no, or the fingerprint.")
	return raw
