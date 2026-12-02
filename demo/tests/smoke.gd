# Headless smoke test: godot --headless --path demo -s res://tests/smoke.gd
# Exits 0 when every check passes.
extends SceneTree

var frames := 0
var mover: Node2D
var player: Node
var fails := []

func check(ok: bool, what: String) -> void:
	print(("PASS " if ok else "FAIL ") + what)
	if not ok:
		fails.append(what)

func _initialize() -> void:
	check(ClassDB.class_exists("PlispNode"), "the PlispNode class is registered")
	mover = Node2D.new()
	var brain = ClassDB.instantiate("PlispNode")
	brain.script_path = "res://tests/mover.plisp"
	mover.add_child(brain)
	root.add_child(mover)
	player = load("res://player.tscn").instantiate()
	root.add_child(player)
	player.start(Vector2(100, 100))
	Input.action_press("move_right")

func _process(_delta: float) -> bool:
	frames += 1
	if frames < 30:
		return false
	if frames == 30:
		first_checks()
		return false
	if frames < 33:
		return false
	check(mover.get_child(0).get("step") == 20, "a new def value reaches a node without its own value (%s)" % mover.get_child(0).get("step"))
	print("%d checks failed" % fails.size())
	quit(1 if fails.size() > 0 else 0)
	return true

func first_checks() -> void:
	var brain = mover.get_child(0)
	check(mover.position.x >= 200.0, "a p'lisp script moves its node (x = %s)" % mover.position.x)
	check(brain.state_edn().contains(":frames"), "the node keeps its state (%s)" % brain.state_edn())
	check(brain.eval_string("(+ 1 2)") == "3", "eval_string evaluates p'lisp")
	check(brain.eval_string("(loop [] (recur))").contains("step budget"), "an endless loop stops")
	check(player.position.x > 100.0, "the player moves right under p'lisp control (x = %s)" % player.position.x)
	var pb = player.get_node("Brain")
	var names = pb.get_property_list().map(func(p): return p.name)
	check(names.has("speed"), "an exported def shows as a property (%s)" % [names.slice(-3)])
	check(pb.get("speed") == 400.0, "the property starts at the def's value (%s)" % pb.get("speed"))
	pb.set("speed", 50.0)
	check(pb.get("speed") == 50.0 and pb.state_edn().contains(":speed 50"), "setting it changes the state (%s)" % pb.state_edn())
	pb.set("speed", -5.0)
	check(pb.get("speed") == 50.0, "a value outside the schema is refused (%s)" % pb.get("speed"))
	var step = brain.get_property_list().filter(func(p): return p.name == "step")
	check(step.size() == 1 and step[0].usage & PROPERTY_USAGE_STORAGE == 0, "a field still at its def is not saved in the scene")
	brain.eval_string("(in-ns 'test.mover)")
	brain.eval_string("(def step 20)")
