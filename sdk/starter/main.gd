extends CenterContainer
const Chooser = preload("res://addons/infuser/save_conflict.gd")
var button := Button.new()
var revision: Variant
var pending := {}
var lights := 0
var loaded := false
var marked := false

func _ready() -> void:
	button.disabled = true
	button.text = "Loading your race…"
	add_child(button)
	button.pressed.connect(_advance)
	Infuser.on_request("save_now", func(_reason, _remaining): return "completed" if loaded and pending.is_empty() else "declined")
	_advance()

func _valid(files: Dictionary) -> bool:
	if files.is_empty():
		return true
	var value: Variant = files.get("race.json")
	return value is Dictionary and value.get("schema") == 1 and value.get("lights") is float and value.lights >= 0 and value.lights == floor(value.lights)

func _advance() -> void:
	button.disabled = true
	var source := "restore"
	if loaded:
		pending = {"expectedRevision":revision, "commitId":Infuser.uuid(), "files":{"race.json":{"schema":1,"lights":lights+1}}}
	loaded = false
	var context := await Infuser.call_api("ready")
	if not context.ok:
		_failed(false)
		return
	if not marked:
		var settings := await Infuser.prepare_environment()
		AudioServer.set_bus_mute(0, settings.muted != false)
		button.add_theme_font_size_override("font_size", int(22 * settings.textScale))
	if not pending.is_empty():
		var saved := await Infuser.call_api("commit", {"group":"race","checkpoint":pending})
		if not saved.ok or saved.value.get("status") not in ["saved","conflict"]:
			_failed()
			return
		if saved.value.status == "saved":
			source = "play"
		pending = {}
	var state := await Infuser.call_api("load", {"group":"race"})
	while state.ok and not state.value.get("conflicts", []).is_empty():
		var chooser := Chooser.new()
		chooser.prepared.connect(_interactive, CONNECT_ONE_SHOT)
		add_child(chooser)
		state = await chooser.choose("race", state.value.conflicts[0].candidate_revision, _valid)
		chooser.queue_free()
	if not state.ok or not _valid(state.value.files):
		_failed()
		return
	revision = state.value.revision
	lights = int(state.value.files.get("race.json", {}).get("lights",0))
	loaded = true
	button.text = "Light a lantern · Laps %d · Lights %d" % [floor(lights/10.0), lights]
	button.disabled = false
	button.grab_focus()
	_interactive()
	if lights >= 10:
		Infuser.report_earned(["lap"],source)
	if lights > 0:
		Infuser.report_best("lights", lights, source)

func _failed(connected := true) -> void:
	button.text = "Progress not confirmed · Retry"
	button.disabled = false
	button.grab_focus()
	if connected:
		_interactive()

func _interactive() -> void:
	if not marked:
		marked = true
		Infuser.mark("interactive")
