extends Node
## Infuser SDK 1.0 Web and native adapter. Keep this node alive for the launch.
## Results are {ok, value} or {ok:false, error, status}; never treat errors as empty saves.

class Pending:
	extends RefCounted
	signal finished(result: Dictionary)

var _bridge: JavaScriptObject
var _callback: JavaScriptObject
var _requests: JavaScriptObject
var _handlers := {}

func on_request(kind: String, handler: Callable) -> Callable:
	if kind not in ["pause", "resume", "save_now", "closing"] or not handler.is_valid():
		return Callable()
	_handlers[kind] = handler
	return func():
		if _handlers.get(kind) == handler:
			_handlers.erase(kind)

func _handle(kind: String, reason: String, remaining: int) -> String:
	var handler: Callable = _handlers.get(kind, Callable())
	if not handler.is_valid():
		return "unsupported"
	var status: Variant = await handler.call(reason, remaining)
	return status if status in ["completed", "declined", "unsupported", "failed"] else "failed"

func _host_request(args: Array) -> void:
	var status := await _handle(str(args[1]), str(args[2]), int(args[3]))
	_bridge.call("answer", args[0], status)

var _pending: Dictionary = {}
var _sequence := 0
const PlayPipe = preload("res://addons/infuser/play_pipe.gd")
var _pipe: PlayPipe
var _native: Dictionary = {}
var _native_error := "Open this game through Infuser."

func _ready() -> void:
	if OS.has_feature("web"):
		JavaScriptBridge.eval(FileAccess.get_file_as_string("res://addons/infuser/bridge.js"), true)
		_bridge = JavaScriptBridge.get_interface("InfuserGodot")
		_callback = JavaScriptBridge.create_callback(_completed)
		_requests = JavaScriptBridge.create_callback(_host_request)
		_bridge.call("listen", _requests)
	# A pipe launch never falls back to direct HTTPS.
	elif OS.has_environment("INFUSER_SDK_PIPE"):
		_pipe = PlayPipe.new()
		_pipe.handle = _handle
		add_child(_pipe)
	else:
		var path := OS.get_environment("INFUSER_LAUNCH_FILE")
		if not path.is_empty() and FileAccess.file_exists(path):
			var envelope: Variant = JSON.parse_string(FileAccess.get_file_as_string(path))
			if envelope is Dictionary and envelope.get("version") == 1 and str(envelope.get("game_origin", "")).begins_with("https://"):
				var expected := "/" + str(envelope.get("save_namespace", ""))
				if expected.length() > 1 and OS.get_user_data_dir().replace("\\", "/").ends_with(expected):
					_native = envelope
				else:
					_native_error = "Infuser couldn't isolate this game's saves. Ask its creator to enable Godot project setting overrides."

func call_api(operation: String, args: Dictionary = {}) -> Dictionary:
	if _pipe != null:
		return await _pipe.request(operation, args)
	if not OS.has_feature("web"):
		return await _native_api(operation, args)
	if _bridge == null:
		return {"ok": false, "error": "Open the web export through Infuser.", "status": 0}
	_sequence += 1
	var id := _sequence
	var pending := Pending.new()
	_pending[id] = pending
	_bridge.call("call", id, operation, JSON.stringify(args), _callback)
	return await pending.finished

# Optional target 1 calls never own progress or retry on the game's behalf.
func _optional(operation: String, args: Dictionary) -> Dictionary:
	if _pipe == null and _bridge == null:
		return {"status": "unavailable"}
	var reply := await call_api(operation, args)
	if reply.ok:
		return reply.value
	if reply.status in [400, 413, 422]:
		return {"status": "rejected", "code": "invalid_input"}
	if reply.status in [401, 403]:
		return {"status": "rejected", "code": "access_denied"}
	return {"status": "retryable", "code": "rate_limit" if reply.status == 429 else "unconfirmed"}

func mark(phase: String) -> Dictionary:
	return await _optional("mark", {"phase": phase})

func earned() -> Dictionary:
	return await _optional("earned", {})

func report_earned(ids: Array, source: String = "play") -> Dictionary:
	return await _optional("report_earned", {"ids": ids, "source": source})

func read_best(metric: String) -> Dictionary:
	if _bridge == null:
		return {"status": "unavailable"}
	return await _optional("read_best", {"metric": metric})

func report_best(metric: String, value: int, source: String = "play") -> Dictionary:
	return await _optional("report_best", {"metric": metric, "value": value, "source": source})

func _completed(args: Array) -> void:
	var id := int(args[0])
	if _pending.has(id):
		var pending: Pending = _pending[id]
		_pending.erase(id)
		var result: Dictionary = JSON.parse_string(str(args[1]))
		# Godot's JSON parser returns numbers as floats; Array.has/in uses
		# strict types. Keep HTTP status checks such as `in [401, 410]` valid.
		result["status"] = int(result.get("status", 0))
		pending.finished.emit(result)

func options() -> Dictionary:
	return JSON.parse_string(str(_bridge.options())) if _bridge != null else {}

func uuid() -> String:
	return str(_bridge.uuid()) if _bridge != null else Crypto.new().generate_random_bytes(16).hex_encode()

func now_msec() -> int:
	return int(_bridge.now()) if _bridge != null else Time.get_ticks_msec()

func start_ticker(callback: JavaScriptObject) -> int:
	return int(_bridge.startTicker(callback)) if _bridge != null else 0

func stop_ticker(id: int) -> void:
	if _bridge != null:
		_bridge.stopTicker(id)

func network(status: String) -> void:
	if _bridge != null:
		_bridge.network(status)

func _native_api(operation: String, args: Dictionary) -> Dictionary:
	if _native.is_empty():
		return {"ok": false, "status": 0, "error": _native_error}
	var method := HTTPClient.METHOD_GET
	var path := ""
	var body: Variant = null
	match operation:
		"ready": path = "/context"
		"presence": path = "/presence/v1"
		"launch_intent":
			path = "/launch-intent/v1/consume"
			method = HTTPClient.METHOD_POST
		"load", "read", "commit", "resolve":
			path = "/cloud/v1/groups/" + str(args.group).uri_encode()
			if operation == "read":
				path += "/revisions/" + str(args.revision).uri_encode()
			elif operation in ["commit", "resolve"]:
				method = HTTPClient.METHOD_POST
				var checkpoint: Dictionary = args.checkpoint
				body = {"expected_revision": checkpoint.expectedRevision, "commit_id": checkpoint.commitId, "files": checkpoint.files, "summary": checkpoint.get("summary", ""), "resolve_candidate": checkpoint.get("candidateRevision", checkpoint.get("resolveCandidate"))}
		_:
			return {"ok": false, "status": 0, "error": "This Infuser native adapter does not support that operation yet."}
	var request := HTTPRequest.new()
	request.timeout = 10
	request.body_size_limit = 2 * 1024 * 1024
	add_child(request)
	var headers := PackedStringArray(["Authorization: Bearer " + str(_native.token), "Origin: " + str(_native.game_origin), "Content-Type: application/json"])
	var error := request.request(str(_native.game_origin) + "/_infuser/api/v1" + path, headers, method, "" if body == null else JSON.stringify(body))
	if error != OK:
		request.queue_free()
		return {"ok": false, "status": 0, "error": "Couldn't reach Infuser. Keep your pending save and try again."}
	var response: Array = await request.request_completed
	request.queue_free()
	if response[0] != HTTPRequest.RESULT_SUCCESS:
		return {"ok": false, "status": 0, "error": "Couldn't confirm the request. Try again with the same pending save."}
	var status := int(response[1])
	var value: Variant = JSON.parse_string(response[3].get_string_from_utf8())
	if not value is Dictionary:
		return {"ok": false, "status": status, "error": "Infuser returned an incomplete response. Try again."}
	if status >= 200 and status < 300 or status == 409 and value.get("status") == "conflict":
		return {"ok": true, "status": status, "value": value}
	var failure: Variant = value.get("error", "Infuser could not complete the request.")
	return {"ok": false, "status": status, "code": failure.get("code", "") if failure is Dictionary else "", "error": failure.get("message", "Request failed") if failure is Dictionary else str(failure)}

## Declare this path as format=binary. These helpers do not read or overwrite files.
func encode_binary(bytes: PackedByteArray) -> Dictionary:
	return {"base64": "" if bytes.is_empty() else Marshalls.raw_to_base64(bytes)}

func decode_binary(file: Variant) -> Dictionary:
	if not file is Dictionary or file.size() != 1 or not file.get("base64") is String:
		return {"ok": false, "error": "Invalid binary save. Keep the existing local file."}
	var encoded: String = file.base64
	if encoded.is_empty():
		return {"ok": true, "value": PackedByteArray()}
	var pattern := RegEx.new()
	pattern.compile("^(?:[A-Za-z0-9+/]{4})*(?:[A-Za-z0-9+/]{2}==|[A-Za-z0-9+/]{3}=)?$")
	if pattern.search(encoded) == null:
		return {"ok": false, "error": "Invalid binary save. Keep the existing local file."}
	var bytes := Marshalls.base64_to_raw(encoded)
	if Marshalls.raw_to_base64(bytes) != encoded:
		return {"ok": false, "error": "Invalid binary save. Keep the existing local file."}
	return {"ok": true, "value": bytes}

## Read the current action map after every rebind. Prefer the engine's label
## when a device does not have a known face-button mapping.
func action_label(action: StringName, joypad: int = -1) -> String:
	for event in InputMap.action_get_events(action):
		if joypad < 0 and (event is InputEventKey or event is InputEventMouseButton):
			return event.as_text()
		if joypad >= 0 and event is InputEventJoypadButton and event.device in [-1, joypad]:
			var index: int = event.button_index
			if Input.is_joy_known(joypad) and index >= 0 and index < 4:
				if _bridge != null:
					var label := str(_bridge.faceButton(joypad, index))
					if not label.is_empty():
						return label
				var id := Input.get_joy_name(joypad).to_lower()
				if "dualshock" in id or "dualsense" in id or "playstation" in id or "ps5" in id or "ps4" in id:
					return ["×","○","□","△"][index]
				if "nintendo" in id or "switch" in id:
					return ["B","A","Y","X"][index]
				if "xbox" in id:
					return ["A","B","X","Y"][index]
				return ["South","East","West","North"][index]
			return event.as_text()
	return ""

## Call after ready and before starting audio. Native settings live only in
## the isolated user directory. The web player owns web device preferences.
var _prefs := {"muted":false, "gain":1.0, "textScale":1.0}
const SETTINGS := "user://infuser-preferences.json"

func prepare_environment() -> Dictionary:
	if _bridge != null:
		var result := await call_api("environment")
		if result.ok and result.value.has("gain"):
			return result.value
	elif _pipe != null and not _pipe.ops.is_empty() and FileAccess.file_exists(SETTINGS):
		var value: Variant = JSON.parse_string(FileAccess.get_file_as_string(SETTINGS))
		if value is Dictionary and value.get("muted") is bool and value.get("gain") is float and value.get("textScale") is float:
			_prefs = {"muted":value.muted, "gain":clampf(value.gain,0,1), "textScale":clampf(value.textScale,0.5,3)}
	var size := get_viewport().get_visible_rect().size
	var current := _prefs.duplicate()
	current.merge({"visible":get_window().visible, "focused":get_window().has_focus(), "locale":OS.get_locale().replace("_","-"), "rect":{"x":0,"y":0,"width":size.x,"height":size.y}, "reducedMotion":null, "highContrast":null, "suspended":get_tree().paused})
	return current

func configure_environment(muted: bool, gain: float, text_scale: float) -> bool:
	if not is_finite(gain) or not is_finite(text_scale):
		return false
	_prefs = {"muted":muted, "gain":clampf(gain,0,1), "textScale":clampf(text_scale,0.5,3)}
	if _bridge != null:
		var result := await call_api("configure", _prefs)
		return result.ok and result.value.get("persisted", false)
	if _pipe == null or _pipe.ops.is_empty() or _pipe.closed:
		return false
	var file := FileAccess.open(SETTINGS, FileAccess.WRITE)
	if file == null:
		return false
	file.store_string(JSON.stringify(_prefs))
	file.flush()
	return file.get_error() == OK
