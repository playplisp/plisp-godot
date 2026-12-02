extends SceneTree

# Loads the addon in a fresh project and runs its example scene for 30 frames with the right arrow held.

var frames := 0
var player: Node2D
var start_x := 0.0

func _initialize() -> void:
	if not ClassDB.class_exists("PlispNode"):
		print("FAIL the PlispNode class is not registered")
		quit(1)
		return
	var scene = load("res://addons/plisp/examples/hello.tscn").instantiate()
	root.add_child(scene)
	player = scene.get_node("Player")
	start_x = player.position.x
	Input.action_press("ui_right")

func _process(_delta: float) -> bool:
	frames += 1
	if frames < 30:
		return false
	var state: String = player.get_node("Brain").state_edn()
	var ok := player.position.x > start_x + 20.0 and state.contains(":frames")
	print(("PASS" if ok else "FAIL") + " example scene: x %s -> %s, state %s" % [start_x, player.position.x, state])
	quit(0 if ok else 1)
	return true
