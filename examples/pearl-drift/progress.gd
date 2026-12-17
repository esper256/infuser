extends RefCounted

# Each checkpoint records the number of reefs cleared, in order.
const Chooser = preload("res://addons/infuser/save_conflict.gd")
const COUNT := 8
var cleared := 0
var guest := false
var settings := {}
var issue := ""
var revision: Variant
var pending := {}
var marked := false
var connected := false
var ended := false

# F5 uses temporary progress. A failed Web launch never enters this path.
var preview := OS.has_feature("editor") and not OS.has_feature("web") and not ProjectSettings.has_setting("infuser/sandbox")
var interrupt_once := "--fail-save" in OS.get_cmdline_user_args()

func _valid(files: Dictionary) -> bool:
	if files.size() != 1:
		return false
	var route: Variant = files.get("route.json")
	if not route is Dictionary or route.get("schema") != 1:
		return false
	var n: Variant = route.get("cleared")
	return (n is float or n is int) and n >= 0 and n <= COUNT and n == floor(n)

func interactive() -> void:
	if connected and not ended and not marked:
		marked = true
		Infuser.mark("interactive")

func _failure(reply: Dictionary, message: String) -> void:
	ended = reply.get("status", 0) in [401, 403, 410]
	issue = "Session ended. Reopen from the Library." if ended else message

func checkpoint(n: int) -> void:
	pending = {
		"expectedRevision": revision, "commitId": Infuser.uuid(),
		"files": {"route.json": {"schema": 1, "cleared": n}},
		"summary": "%d of %d reefs cleared" % [n, COUNT]
	}

# Called on launch, after each new clear, and by Retry. Keep the entire
# checkpoint until acknowledgement, including its original commit ID.
func sync(screen: Control) -> void:
	issue = ""
	if preview:
		if not pending.is_empty():
			if interrupt_once:
				interrupt_once = false
				issue = "Preview save interrupted. Retry the same checkpoint."
				return
			cleared = pending.files["route.json"].cleared
			pending = {}
		return

	if not connected:
		var context := await Infuser.call_api("ready")
		if not context.ok:
			_failure(context, "Launch interrupted. Try connecting again.")
			return
		connected = true
		guest = context.value.get("guest", false)
		settings = await Infuser.prepare_environment()
		AudioServer.set_bus_mute(0, settings.get("muted") != false)

	var source := "restore"
	if not pending.is_empty():
		var reply := await Infuser.call_api("commit", {"group": "reef", "checkpoint": pending})
		if not reply.ok or reply.value.get("status") not in ["saved", "conflict"]:
			_failure(reply, "Save unconfirmed. Keep this window open.")
			return
		if reply.value.status == "saved":
			source = "play"
		pending = {}

	var state := await Infuser.call_api("load", {"group": "reef"})
	while state.ok and not state.value.get("conflicts", []).is_empty():
		var chooser := Chooser.new()
		chooser.prepared.connect(interactive, CONNECT_ONE_SHOT)
		screen.add_child(chooser)
		state = await chooser.choose("reef", state.value.conflicts[0].candidate_revision, _valid)
		chooser.queue_free()
	if not state.ok:
		_failure(state, "Progress unavailable. Retry or return to the Library.")
		return
	# Only a new group can start empty. Never write over an unknown file.
	var fresh: bool = state.value.revision == null and state.value.files.is_empty()
	if not fresh and not _valid(state.value.files):
		issue = "Incompatible save. Open a compatible build."
		return
	revision = state.value.revision
	cleared = 0 if fresh else int(state.value.files["route.json"].cleared)
	if cleared == COUNT:
		Infuser.report_earned(["deep_diver"], source)
