extends Control

const REEFS := [
	"#....*...#..........S**.............",
	".*........#...S.....#........#.*...*",
	"#........*.#...#...S.*.........*....",
	"....#....*..*.#S...*.........#...#..",
	"...*......#...*..##..#............S*",
	"#.*#.....*...#..*..#.S........#.....",
	"..#.....S...#...........*.#*.##.*...",
	".S...#.#......##.*...........#..*#.*",
]
const PAR := [2, 4, 5, 6, 7, 8, 9, 11]
const NAMES := ["Sunlit Bay", "Salt Flats", "Tidal Pool", "Soft Coral",
	"Kelp Forest", "Echo Cove", "Moon Ridge", "Blue Abyss"]
const DIRECTIONS := {
	KEY_LEFT: Vector2i.LEFT, KEY_RIGHT: Vector2i.RIGHT,
	KEY_UP: Vector2i.UP, KEY_DOWN: Vector2i.DOWN
}
enum Mode { WAIT, TITLE, PLAY, PAUSE, CLEAR, ERROR }

var progress := preload("res://progress.gd").new()
var mode := Mode.WAIT
var level := 0
var fish := Vector2i.ZERO
var rocks := []
var pearls := []
var undo := []
var face := 1
var glide: Tween
var swimmer := Vector2.ZERO:
	set(value):
		swimmer = value
		queue_redraw()

func _ready() -> void:
	_set_reef(0)
	# A slide is temporary. Completed reefs must already be confirmed.
	Infuser.on_request("save_now", func(_reason, _remaining):
		return "completed" if mode not in [Mode.WAIT, Mode.ERROR] else "declined")
	_sync()

func _sync() -> void:
	mode = Mode.WAIT
	queue_redraw()
	await progress.sync(self)
	if not progress.issue.is_empty():
		mode = Mode.ERROR
	elif pearls.is_empty() and progress.cleared == level + 1:
		mode = Mode.CLEAR
	else:
		_set_reef(mini(progress.cleared, REEFS.size() - 1))
		mode = Mode.TITLE
	queue_redraw()
	progress.interactive()

func _set_reef(index: int) -> void:
	if glide and glide.is_running():
		glide.kill()
	level = index
	rocks.clear()
	pearls.clear()
	undo.clear()
	face = 1
	for i in 36:
		var pos := Vector2i(i % 6, floori(i / 6.0))
		match REEFS[index][i]:
			"#": rocks.append(pos)
			"*": pearls.append(pos)
			"S": fish = pos
	swimmer = fish

func _move(direction: Vector2i) -> void:
	var start := fish
	while true:
		var next := fish + direction
		if not Rect2i(0, 0, 6, 6).has_point(next) or next in rocks:
			break
		if fish == start:
			undo.append([fish, pearls.duplicate(), face])
		fish = next
		pearls.erase(fish)
	if fish == start:
		return
	if direction.x:
		face = direction.x
	if progress.settings.get("reducedMotion", false):
		swimmer = fish
	else:
		glide = create_tween()
		glide.tween_property(self, "swimmer", Vector2(fish), 0.16).set_trans(Tween.TRANS_QUAD).set_ease(Tween.EASE_OUT)
	if pearls.is_empty():
		mode = Mode.CLEAR
		if level >= progress.cleared:
			progress.checkpoint(level + 1)
			_sync()

func _notification(what: int) -> void:
	if what == NOTIFICATION_APPLICATION_FOCUS_OUT and mode == Mode.PLAY:
		mode = Mode.PAUSE
		queue_redraw()

func _unhandled_key_input(event: InputEvent) -> void:
	if event.is_command_or_control_pressed() or event.alt_pressed or event.meta_pressed:
		return
	if not event.is_pressed() or event.is_echo() or mode == Mode.WAIT or progress.ended:
		return
	var key: int = event.keycode
	if key == KEY_ENTER:
		match mode:
			Mode.TITLE:
				if progress.cleared == REEFS.size():
					_set_reef(0)
				mode = Mode.PLAY
			Mode.ERROR: _sync()
			Mode.PAUSE: mode = Mode.PLAY
			Mode.CLEAR:
				if level + 1 == REEFS.size():
					_set_reef(level)
					mode = Mode.TITLE
				else:
					_set_reef(level + 1)
					mode = Mode.PLAY
	elif key == KEY_R and mode == Mode.CLEAR:
		_set_reef(level)
		mode = Mode.PLAY
	elif key == KEY_P and mode in [Mode.PLAY, Mode.PAUSE]:
		mode = Mode.PAUSE if mode == Mode.PLAY else Mode.PLAY
	elif mode == Mode.PLAY:
		if glide and glide.is_running():
			glide.kill()
			swimmer = fish
		if key in DIRECTIONS:
			_move(DIRECTIONS[key])
		elif key == KEY_R:
			_set_reef(level)
		elif key == KEY_Z and not undo.is_empty():
			var before: Array = undo.pop_back()
			fish = before[0]
			pearls = before[1]
			face = before[2]
			swimmer = fish
	queue_redraw()

# Draw at a fixed logical size. No external art or font dependencies.
const FOAM := Color("#e4fff6")
const MINT := Color("#5cf7c8")
const GOLD := Color("#ffda79")
const INK := Color("#081832")
const CORAL := Color("#ff7659")

func _box(x: float, y: float, w: float, h: float, color: Color, radius := 15) -> void:
	var style := StyleBoxFlat.new()
	style.bg_color = color
	style.set_corner_radius_all(radius)
	draw_style_box(style, Rect2(x, y, w, h))

func _label(line: String, y: float, size: int, color := FOAM, center := false) -> void:
	var font := ThemeDB.fallback_font
	var px := roundi(size * minf(progress.settings.get("textScale", 1.0), 1.4))
	while font.get_string_size(line, HORIZONTAL_ALIGNMENT_LEFT, -1, px).x > 370:
		px -= 1
	var x := 49.0
	if center:
		x += (370 - font.get_string_size(line, HORIZONTAL_ALIGNMENT_LEFT, -1, px).x) / 2
	draw_string(font, Vector2(x, y), line, HORIZONTAL_ALIGNMENT_LEFT, -1, px, color)

func _draw() -> void:
	var contrast: bool = progress.settings.get("highContrast") == true
	draw_rect(Rect2(0, 0, 1080, 648), Color.BLACK if contrast else INK)
	if not contrast:
		for i in 90:
			draw_circle(Vector2((i*173)%1080, (i*i*37)%648), 1+i%3, Color("17314a"))
		for i in 22:
			var p := Vector2(24 + i*47, 664)
			for j in 8 + i%5:
				draw_circle(p, 6, Color("113851") if i%2 else Color("16536a"))
				p += Vector2(4*sin(j*0.6+i), -7)
	_draw_board(contrast)
	_label("P E A R L    D R I F T", 74, 28, MINT)
	_label("REEF   %02d   /   08" % (level + 1), 145, 19, GOLD)
	_label(NAMES[level], 211, 46)
	for i in 8:
		_box(49 + 47*i, 240, 39, 8, MINT if i < progress.cleared else Color("396079"), 4)
	var action := ""
	match mode:
		Mode.WAIT:
			_label("Checking progress…" if progress.pending.is_empty() else "Saving reef…", 347, 25)
		Mode.ERROR:
			var parts := progress.issue.split(". ", true, 1)
			_label(parts[0], 316, 25, GOLD)
			if parts.size() > 1:
				_label(parts[1], 365, 20)
			action = "" if progress.ended else "ENTER    Retry"
		Mode.TITLE:
			_label("Slide until you hit a rock or edge.", 316, 21)
			_label("Collect all three pearls.", 360, 21)
			action = "ENTER    Dive in" if level == 0 else "ENTER    Continue"
			if progress.cleared == REEFS.size():
				action = "All clear!    ENTER    Replay"
		Mode.PAUSE:
			_label("Paused", 337, 36)
			action = "P    Resume"
		Mode.CLEAR:
			_label("Perfect drift!" if undo.size() == PAR[level] else "Reef clear!", 312, 31, GOLD)
			_label("%d moves   ·   Par %d   ·   R  Retry" % [undo.size(), PAR[level]], 365, 21)
			action = "ENTER    Finish" if level == REEFS.size() - 1 else "ENTER    Next reef"
		Mode.PLAY:
			_label("Pearls   %d / 3     ·     Moves   %d" % [3 - pearls.size(), undo.size()], 319, 23, GOLD)
			_label("Arrow keys    Slide", 390, 23)
			_label("Z    Undo       R    Restart", 436, 23)
			_label("P    Pause", 482, 23)
	if action:
		_box(44, 408, 380, 78, Color("123b50"))
		_label(action, 456, 24, MINT, true)
	if progress.preview:
		_label("Editor preview  ·  Temporary", 558, 18)
	elif mode not in [Mode.WAIT, Mode.ERROR]:
		_label("Guest  ·  Temporary progress" if progress.guest else "Progress saves after each reef", 558, 18)

func _draw_board(contrast: bool) -> void:
	_box(456, 32, 584, 584, Color("0e4257"), 28)
	for y in 6:
		for x in 6:
			var p := Vector2(513+94*x, 89+94*y)
			var tile := Color("14536b") if (x+y)%2 else Color("175d72")
			_box(p.x-45, p.y-45, 90, 90, Color.BLACK if contrast else tile)
			if Vector2i(x,y) in rocks:
				_box(p.x-39, p.y-35, 78, 74, Color("372e59"), 22)
				_box(p.x-39, p.y-39, 78, 68, Color("8772b1") if not contrast else Color.WHITE, 22)
				_box(p.x-23, p.y-30, 32, 7, Color("c0acd9"), 3)
				draw_circle(p+Vector2(17,8), 8, Color("675593"))
				draw_circle(p+Vector2(1,15), 4, Color("675593"))
			elif Vector2i(x,y) in pearls:
				draw_circle(p, 31, Color("ffe69222"))
				draw_circle(p, 22, Color("d48850"))
				draw_circle(p-Vector2(0,3), 20, GOLD)
				draw_circle(p-Vector2(7,10), 7, Color.WHITE)
				draw_line(p+Vector2(19,-28), p+Vector2(19,-12), FOAM, 3)
				draw_line(p+Vector2(12,-20), p+Vector2(26,-20), FOAM, 3)
			else:
				draw_circle(p, 3, Color("397b89"))
	draw_set_transform(Vector2(513,89)+swimmer*94, 0, Vector2(face,1))
	draw_colored_polygon(PackedVector2Array([Vector2(-39,-21),Vector2(-10,0),Vector2(-39,21)]), CORAL)
	draw_circle(Vector2(-2,-18), 12, Color("eb4f54"))
	draw_circle(Vector2(6,2), 30, Color("dd4b56"))
	draw_circle(Vector2(6,-2), 30, CORAL)
	draw_circle(Vector2(16,-9), 12, FOAM)
	draw_circle(Vector2(20,-8), 7, INK)
	draw_circle(Vector2(22,-11), 2, FOAM)
	draw_circle(Vector2(-9,9), 10, Color("ffb268"))
	draw_arc(Vector2(23,6), 6, 0, PI, 12, INK, 3)
	draw_set_transform(Vector2.ZERO)
