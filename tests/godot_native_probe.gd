extends Node
## Copied only into the disposable native acceptance project, never a game SDK.
var warned := false

func _ready() -> void:
	Infuser.on_request("save_now", func(reason: String, remaining: int):
		warned = reason == "visit" and remaining > 0 and remaining <= 3000
		if OS.has_feature("web"):
			JavaScriptBridge.eval("window.observeDecision('save_now')", true)
		return "declined")
	Infuser.on_request("closing", func(_reason: String, _remaining: int):
		if OS.has_feature("web"):
			JavaScriptBridge.eval("window.observeDecision('closing')", true)
		return "completed")
	var destination := OS.get_environment("INFUSER_ACCEPTANCE_REPORT")
	if destination.is_empty() and not OS.has_feature("web"):
		return
	var deadline := Time.get_ticks_msec() + 30000
	while not InfuserProgress.loaded:
		if Time.get_ticks_msec() > deadline:
			get_tree().quit(1)
			return
		await get_tree().create_timer(0.1).timeout
	var before: int = InfuserProgress.best
	if OS.has_feature("web"):
		var earned := await Infuser.earned()
		var best := await Infuser.report_best("lanterns", 1)
		InfuserProgress.save_score(before + 4)
		while not InfuserProgress.loaded:
			await get_tree().process_frame
		JavaScriptBridge.eval("window.roundTrip = " + JSON.stringify({"before":before, "after":InfuserProgress.best, "earned":earned, "best":best}), true)
		return
	var checks := {}
	if OS.has_environment("INFUSER_SDK_PIPE"):
		var ready := await Infuser.call_api("ready")
		checks.private_context = ready.ok and not ready.value.has("player_ticket") and not ready.value.has("chat_launch") and not OS.has_environment("INFUSER_LAUNCH_FILE") and not FileAccess.file_exists(OS.get_executable_path().get_base_dir().path_join("infuser-launch.json"))
		checks.mark = await Infuser.mark("interactive")
		# In this fixture any positive saved score proves the medal was earned.
		checks.award = await Infuser.report_earned(["first_lantern"], "restore" if before > 0 else "play")
		checks.best = await Infuser.report_best("lanterns", before + 3)
	var previous: Variant = null
	if FileAccess.file_exists("user://acceptance.json"):
		previous = JSON.parse_string(FileAccess.get_file_as_string("user://acceptance.json"))
	var file := FileAccess.open("user://acceptance.json", FileAccess.WRITE)
	file.store_string(JSON.stringify({"best": before + 3}))
	file.close()
	InfuserProgress.save_score(before + 3)
	while not InfuserProgress.loaded:
		if Time.get_ticks_msec() > deadline:
			get_tree().quit(2)
			return
		await get_tree().create_timer(0.1).timeout
	if OS.has_environment("INFUSER_SDK_PIPE"):
		while not warned and Time.get_ticks_msec() < deadline:
			await get_tree().process_frame
		checks.save_request = warned
	var report := FileAccess.open(destination, FileAccess.WRITE)
	report.store_string(JSON.stringify({"checks":checks,"before":before,"after":InfuserProgress.best,"previous_local":previous,"guest":InfuserProgress.guest,"user_dir":OS.get_user_data_dir(),"revision":InfuserProgress.revision}))
	report.close()
	get_tree().quit()
