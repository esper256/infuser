extends "res://addons/infuser/infuser.gd"

func _ready() -> void:
	_native = {"game_origin": OS.get_environment("SANDBOX_ORIGIN"), "token": OS.get_environment("SANDBOX_TOKEN")}
