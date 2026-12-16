extends Node
# Transport probe only. The parent creates the two pipes before spawning Godot.
const LIMIT := 2 * 1024 * 1024
var incoming: FileAccess
var outgoing: FileAccess
var rx := PackedByteArray()
var tx := PackedByteArray()
var sent := 0
var expected := {1: "context", 2: "checkpoint"}
var elapsed := 0.0

func _ready():
	var prefix := OS.read_string_from_stdin(128).strip_edges()
	if prefix.length() != 32 or not prefix.is_valid_hex_number():
		get_tree().quit(1)
		return
	incoming = FileAccess.open("pipe://" + prefix + "-in", FileAccess.READ_WRITE)
	outgoing = FileAccess.open("pipe://" + prefix + "-out", FileAccess.READ_WRITE)
	if not incoming or not outgoing:
		get_tree().quit(2)
		return
	print("Ordinary game output stays separate.")
	queue_packet({"version": 1, "id": 0, "op": "hello"})

func queue_packet(message: Dictionary):
	var body := JSON.stringify(message).to_utf8_buffer()
	var header := PackedByteArray()
	header.resize(4)
	header.encode_u32(0, body.size())
	tx.append_array(header)
	tx.append_array(body)

func consume(message: Dictionary):
	if message.is_empty() or not message.has("id"):
		get_tree().quit(3)
		return
	var id := int(message.id)
	if id == 0 and message.get("version") == 1:
		queue_packet({"id": 1, "op": "context"})
		queue_packet({"id": 2, "op": "checkpoint", "files": {"a": "x".repeat(1048568)}})
	elif id == 3 and message.get("op") == "closing":
		get_tree().quit(0 if expected.is_empty() else 4)
	elif expected.get(id) == message.get("result") and expected.has(id):
		expected.erase(id)
		if expected.is_empty():
			queue_packet({"id": 3, "op": "done"})
	else:
		get_tree().quit(5)

func _process(delta):
	elapsed += delta
	if elapsed > 10:
		get_tree().quit(6)
		return
	# On Linux a nonblocking write up to PIPE_BUF succeeds in full or fails.
	# Limit work per frame even when the parent is fast.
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
			get_tree().quit(7)
			return
		if rx.size() < n + 4:
			break
		var message = JSON.parse_string(rx.slice(4, n + 4).get_string_from_utf8())
		rx = rx.slice(n + 4)
		consume(message if message is Dictionary else {})
