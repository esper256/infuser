extends Node
## Infuser Play Linux pipe v1. No credentials, HTTP or game traffic in this adapter.
const ADAPTER_REVISION := "godot-1.0.1"
const LIMIT := 2 * 1024 * 1024
const UNKNOWN := {"ok": false, "status": 0, "error": "Could not confirm the request. Keep the same pending save."}
signal negotiated

class Pending:
	extends RefCounted
	signal finished(result: Dictionary)
	var deadline := Time.get_ticks_msec() + 12000

var incoming: FileAccess
var outgoing: FileAccess
var rx := PackedByteArray()
var tx := PackedByteArray()
var sent := 0
var sequence := 0
var pending := {}
var ops := []
var rules := {}
var available := []
const FEATURES := {"earned":"achievements.v1", "report_earned":"achievements.v1", "report_best":"bests.v1", "mark":"lifecycle.v1"}
var started := Time.get_ticks_msec()
var closed := false

func _ready() -> void:
	process_mode = Node.PROCESS_MODE_ALWAYS
	if OS.get_environment("INFUSER_SDK_PIPE") != "1":
		_close()
		return
	var parts := OS.read_string_from_stdin(128).strip_edges().split(" ")
	if parts.size() != 2 or parts[0].length() != 40 or not parts[0].begins_with("infuser-") or not parts[0].substr(8).is_valid_hex_number() or parts[1].length() != 64:
		_close()
		return
	incoming = FileAccess.open("pipe://" + parts[0] + "-in", FileAccess.READ_WRITE)
	outgoing = FileAccess.open("pipe://" + parts[0] + "-out", FileAccess.READ_WRITE)
	if not incoming or not outgoing or not _queue({"version": 1, "id": 0, "op": "hello", "adapter": ADAPTER_REVISION, "secret": parts[1]}):
		_close()

func request(op: String, args: Dictionary) -> Dictionary:
	if ops.is_empty() and not closed:
		await negotiated
	if closed or pending.size() >= 4:
		return UNKNOWN
	if not ops.has(op):
		return {"ok": false, "status": 0, "error": "Unsupported Infuser Play operation."}
	if op == "report_earned" and args.ids.is_empty():
		return {"ok": true, "value": {"status": "skipped"}}
	if FEATURES.has(op) and not available.has(FEATURES[op]):
		return {"ok": true, "value": {"status": "unavailable"}}
	if op == "report_best":
		args = args.duplicate()
		args.rules = int(rules.get(args.metric, 0))
	sequence += 1
	var id := sequence
	if not _queue({"id": id, "op": op, "args": args}):
		return UNKNOWN
	var call := Pending.new()
	pending[id] = call
	var result: Dictionary = await call.finished
	if op == "ready" and result.ok:
		rules = result.value.capabilities.sdk.best_rules
		available = result.value.capabilities.sdk.capabilities
	return result

func _queue(message: Dictionary) -> bool:
	var body := JSON.stringify(message).to_utf8_buffer()
	if body.size() > LIMIT or tx.size() + body.size() > 4 * (LIMIT + 4):
		return false
	var header := PackedByteArray()
	header.resize(4)
	header.encode_u32(0, body.size())
	tx.append_array(header)
	tx.append_array(body)
	return true

func _finish(id: int, result: Dictionary) -> void:
	var call: Pending = pending[id]
	pending.erase(id)
	call.finished.emit(result)

func _close() -> void:
	closed = true
	set_process(false)
	incoming = null
	outgoing = null
	negotiated.emit()
	for id in pending.keys():
		_finish(id, UNKNOWN)

var handle: Callable
var last_request := 0

func _respond(msg: Dictionary, id: int) -> void:
	if id <= last_request or not msg.get("kind") is String or not msg.get("reason") is String:
		return
	var remaining := int(msg.get("deadline", 0)) - int(Time.get_unix_time_from_system() * 1000)
	if remaining <= 0 or remaining > 5000:
		return
	last_request = id
	var status := "unsupported"
	if msg.kind in ["pause", "resume", "save_now", "closing"] and handle.is_valid():
		status = await handle.call(msg.kind, msg.reason, remaining)
	if not closed and Time.get_unix_time_from_system() * 1000 < msg.deadline:
		_queue({"op":"result", "id":id, "status":status})

func _consume(msg: Dictionary) -> void:
	var id := int(msg.get("id", -1))
	if ops.is_empty():
		var expected := "/" + str(msg.get("namespace", ""))
		if id != 0 or msg.get("version") != 1 or not expected.begins_with("/Infuser/") or not OS.get_user_data_dir().replace("\\", "/").ends_with(expected) or not msg.get("ops") is Array or msg.ops.is_empty():
			_close()
			return
		ops = msg.ops
		negotiated.emit()
	elif msg.get("op") == "request":
		_respond(msg, id)
	elif pending.has(id):
		var result: Dictionary = msg.result
		result.status = int(result.status)
		_finish(id, result)

func _process(_delta: float) -> void:
	var now := Time.get_ticks_msec()
	if ops.is_empty() and now - started >= 10000:
		_close()
		return
	for id in pending.keys():
		if pending[id].deadline <= now:
			_queue({"op": "cancel", "id": id})
			_finish(id, UNKNOWN)
	# Linux guarantees atomic writes up to PIPE_BUF. Bound work per frame.
	for i in 16:
		if sent == tx.size():
			tx.clear()
			sent = 0
			break
		var chunk := tx.slice(sent, sent + 4096)
		if not outgoing.store_buffer(chunk):
			break
		sent += chunk.size()
	var available := mini(incoming.get_length(), 65536)
	if available > 0:
		rx.append_array(incoming.get_buffer(available))
	while rx.size() >= 4:
		var n := rx.decode_u32(0)
		if n == 0 or n > LIMIT:
			_close()
			return
		if rx.size() < n + 4:
			break
		var msg = JSON.parse_string(rx.slice(4, n + 4).get_string_from_utf8())
		rx = rx.slice(n + 4)
		if not msg is Dictionary:
			_close()
			return
		_consume(msg)
		if closed:
			return
