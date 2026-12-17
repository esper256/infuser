extends SceneTree
## Exercise Pearl Drift with the editor binary and no Infuser host.

const ROUTES := ["RU", "ULDR", "RDLUR", "ULDRUL", "RULULUR", "LULDRULD", "DLDURULDL", "LDRURULURDR"]
const ARROWS := {"R": KEY_RIGHT, "L": KEY_LEFT, "U": KEY_UP, "D": KEY_DOWN}
var game

func _initialize() -> void:
	_run.call_deferred()

func _press(key: Key, echo := false) -> void:
	var event := InputEventKey.new()
	event.keycode = key
	event.pressed = true
	event.echo = echo
	game._unhandled_key_input(event)

func _run() -> void:
	game = load("res://main.tscn").instantiate()
	root.add_child(game)
	if not _play():
		push_error("Pearl Drift failed on reef %d in mode %d" % [game.level + 1, game.mode])
		quit(1)
		return
	print("Pearl Drift passed. Pause, undo, retry, eight reefs at par and replay.")
	quit()

func _play() -> bool:
	if not game.progress.preview or game.mode != game.Mode.TITLE:
		return false
	for value in [{"schema": 2, "cleared": 1}, {"schema": 1, "cleared": 1.5}, {"schema": 1, "cleared": 9}]:
		if game.progress._valid({"route.json": value}):
			return false
	game.progress.interrupt_once = true
	_press(KEY_ENTER)
	_press(KEY_RIGHT)
	game._notification(Node.NOTIFICATION_APPLICATION_FOCUS_OUT)
	if game.mode != game.Mode.PAUSE:
		return false
	_press(KEY_P)
	_press(KEY_UP, true)
	_press(KEY_Z)
	if game.pearls.size() != 3 or not game.undo.is_empty():
		return false
	for i in ROUTES.size():
		if game.level != i or game.mode != game.Mode.PLAY:
			return false
		for move in ROUTES[i]:
			_press(ARROWS[move])
		if i == 0:
			if game.mode != game.Mode.ERROR or game.progress.pending.is_empty() or game.progress.cleared != 0:
				return false
			_press(KEY_ENTER)
		if game.mode != game.Mode.CLEAR or game.progress.cleared != i + 1 or game.undo.size() != game.PAR[i]:
			return false
		_press(KEY_ENTER)
	_press(KEY_ENTER)
	return game.mode == game.Mode.PLAY and game.level == 0 and game.progress.cleared == 8
