extends SceneTree
## Drive the actual adapter without a window, FIFOs or a running host.

func _initialize() -> void:
	var adapter = load("res://addons/infuser/infuser.gd").new()
	var pipe = load("res://addons/infuser/play_pipe.gd").new()
	pipe.handle = adapter._handle
	pipe.ops = ["ready"]
	var calls := []
	var kinds := ["pause", "resume", "save_now", "closing"]
	var id := 0
	for kind in kinds + ["future"]:
		id += 1
		adapter.on_request(kind, func(reason: String, remaining: int):
			calls.append([kind, reason])
			return "completed" if remaining > 0 else "failed")
		var request := {"op":"request", "id":id, "kind":kind, "reason":"host_update", "deadline":Time.get_unix_time_from_system() * 1000 + 4000}
		pipe._consume(request)
		var reply: Dictionary = JSON.parse_string(pipe.tx.slice(4).get_string_from_utf8())
		if reply.id != id or reply.op != "result" or reply.status != ("unsupported" if kind == "future" else "completed"):
			quit(1)
			return
		pipe.tx.clear()
		pipe._consume(request)
		request.id += 1
		request.deadline = 0
		pipe._consume(request)
		if not pipe.tx.is_empty():
			quit(1)
			return
	pipe.free()
	adapter.free()
	if calls != kinds.map(func(kind): return [kind, "host_update"]):
		quit(1)
		return
	print("Godot pipe delivered four request kinds, answered unsupported and ignored duplicates and expired requests.")
	quit()
