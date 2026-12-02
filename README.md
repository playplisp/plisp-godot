# plisp-godot

Write Godot game logic in p'lisp, the small Clojure from [playplisp.com](https://playplisp.com), and change it
while the game runs.

p'lisp also runs on a pocket calculator we're building. To hear when it launches, [join the waitlist](https://playplisp.com/start#join). We send one email when the campaign opens.

This is an early build (stage 1). A `PlispNode` runs a `.plisp` script for its parent node, and when you save the
file the running game picks up the new code. The demo is Godot's own *Dodge the Creeps*, with the player's
movement rewritten in p'lisp.

## Install

In the Godot editor, open the **AssetLib** tab, search for **p'lisp**, and choose **Download**, then **Install**.
This adds `addons/plisp/` to your project, with the plugin built for Windows, macOS and Linux. Restart the editor
once so it loads.

You can also download `plisp-godot-<version>.zip` from the
[releases page](https://github.com/playplisp/plisp-godot/releases) and unzip it into your project folder. On a Mac, a zip from the browser is quarantined and Godot cannot load the
plugin from it until you clear that once: `xattr -dr com.apple.quarantine addons/plisp/bin` in your project
folder. The AssetLib download does not need this.

Then open `addons/plisp/examples/hello.tscn` and run it. [Getting started](docs/getting-started.md) walks through
the example and live editing in five minutes. To use p'lisp in your own scene, add a **PlispNode** and set its
**Script Path** to a `.plisp` file (see *Writing a script* below). When you export, add `*.plisp` to the export
preset's non-resource filter.

## Try the demo

The demo builds the plugin from source, so you can change it too.

You need [Rust](https://rustup.rs) and [Godot 4.7](https://godotengine.org/download) (the standard build, not .NET).

1. Get the code and build the plugin:

   ```sh
   git clone https://github.com/playplisp/plisp-godot
   cd plisp-godot
   cargo build --release
   ```

   This takes a few minutes the first time. It finishes with `Finished release profile`.

   > **Today only:** the plugin needs the runtime's host functions, which reach the public
   > [plisp](https://github.com/playplisp/plisp) repository with its next sync. Until then this step fails with
   > `error[E0432]: unresolved import ... host`. Check back after the sync; nothing else is needed.

2. Copy the built library into the demo project:

   - Windows: `mkdir demo\bin` then `copy target\release\plisp_godot.dll demo\bin\`
   - Linux: `mkdir -p demo/bin && cp target/release/libplisp_godot.so demo/bin/`
   - macOS: `mkdir -p demo/bin && cp target/release/libplisp_godot.dylib demo/bin/`

3. Open Godot, choose **Import**, and pick `demo/project.godot`.
   You should see the *Dodge the Creeps* project open with no errors in the Output panel, and `player.plisp`
   in the FileSystem dock. (The plugin adds `plisp` to the editor's text file extensions, so `.plisp` files show
   and open in Godot's script editor. If they don't show the first time, restart the editor once.)

4. Click **Run Project** (the ▶ button at the top right) or press **F5** (**Cmd+B** on a Mac), then **Start**.
   You should be able to move the player with the arrow keys, exactly like the original game. The movement
   code you are using is `demo/player.plisp`, not GDScript.

5. Leave the game running. Double-click `player.plisp` in the FileSystem dock (or open `demo/player.plisp` in any text editor) and on the
   `speed` line change `400` to `900`. Save.
   Within a quarter of a second the player moves more than twice as fast. The Output panel in Godot says
   `p'lisp: reloaded res://player.plisp`. The game did not restart.

6. Now break it on purpose: delete a closing parenthesis and save.
   The Output panel shows a p'lisp error and the player stops moving. The game keeps running. Put the
   parenthesis back, save, and the player moves again.

7. Try a rule of your own. Make the player wrap around the screen edges instead of stopping at them: in
   `process`, change the line `(g/set! self :position [(clamp x 0 w) (clamp y 0 h)])` to
   `(g/set! self :position [(mod x w) (mod y h)])` and save. Walk off the right edge and you come back on the left.

## Editing p'lisp in Godot

The plugin turns Godot's script editor into a Lisp editor for `.plisp` files:

- **Syntax colours** from your editor theme: comments, strings, numbers, keywords (`:hits`) and special forms
  (`defn`, `let`, `if` ...).
- **Rainbow brackets**: each nesting level has its own colour.
- **Parinfer** (indent mode): closing brackets follow indentation. Type `(defn f [x]`, press Enter, type
  `(inc x` and the `))` appear by themselves. Indent or dedent a line and the brackets move with it. Undo takes
  back the last bracket change. Turn it off with the editor setting `plisp/editor/parinfer`. For one project, the
  project setting `plisp/editor/parinfer` = `"off"` turns off parinfer, automatic closing brackets and automatic
  indent, so each key types exactly one character (the default is `"indent"`).
- Two-space indentation, and no automatic closing brackets (parinfer adds them).

If a `.plisp` file opens without colours, choose **Edit > Syntax Highlighter > p'lisp** once; Godot remembers it.

## Writing a script

A script is a namespace. Add a `PlispNode` as a child of any node and set its **Script Path**. The script
drives the parent node, which it receives as `self`.

```clojure
(ns game.player
  (:require [plisp.godot :as g]))

(def speed 400)

(defn ready [self state]                 ; once, when the node is ready
  (assoc state :hits 0))

(defn process [self state delta]         ; every frame; return the next state
  (let [dir (g/input-vector "ui_left" "ui_right" "ui_up" "ui_down")]
    (g/set! self :position (g/v+ (g/get self :position) (g/v* dir (* speed delta))))
    state))
```

`ready`, `process` and `physics-process` are all optional. Each one gets the node's state and returns the next
state, so a script needs no atoms for it.

### Fields in the Inspector

Mark a def with a schema and it shows on the PlispNode in the Inspector, like `@export` in GDScript:

```clojure
(def ^{:export [:double {:min 0 :max 2000 :export/suffix "px/s"}]} speed 400)   ; a slider from 0 to 2000
(def ^{:export [:enum :easy :hard]} level :easy)                                ; a drop-down
(def ^:export lives 3)                                                           ; an int, from the default
```

The script reads the node's value from its state, `(:speed state)`. A value you set in the Inspector is saved with
the scene and checked against the schema. A field you leave alone follows the def, so changing the def in the file
or at the REPL changes the game at once. While the game runs, the **Remote** tab of the Scene dock shows and edits
the live values.

Schemas are Malli-style data: `:boolean`, `:int`, `:double` (with `:min`, `:max`, `:export/step`,
`:export/suffix`), `:string` (`:export/multiline`), `:keyword`, `[:enum ...]`, `:engine/vector2`,
`:engine/vector2i`, `:engine/vector3`, `:engine/color` and `[:engine/file "*.png"]`. `:export/group "Movement"`
puts a field in an Inspector group. A schema the Inspector can't show gets one line in the Output panel.

| Call | What it does |
|---|---|
| `(g/call obj :method & args)` | Call any Godot method. `:move-and-slide` means `move_and_slide` |
| `(g/get obj :prop)`, `(g/get obj [:position :x])` | Read a property |
| `(g/set! obj :prop v)` | Write a property |
| `(g/node obj "Path/To/Child")` | Find a node, or nil |
| `(g/new "Timer")`, `(g/load "res://enemy.tscn")` | Make an object, load a resource |
| `(g/emit obj :signal & args)`, `(g/connect obj :signal f)` | Signals |
| `(g/singleton "Input")`, `(g/input-vector l r u d)`, `(g/pressed? action)` | Input |
| `g/v+`, `g/v-`, `g/v*`, `g/dot` | Vector maths on `[x y]` |
| `(g/print & xs)` | Print to Godot's Output panel |

How values cross: floats become exact decimals (`0.1` stays `0.1`), `Vector2` and `Vector3` become `[x y]` and
`[x y z]`, a `Rect2` becomes `{:position [x y] :size [w h]}`, and Godot objects become `{:godot/id n}` maps.

An endless loop does not freeze the game: each call stops after 5 million steps with an error in the Output panel.

## Coming next

- **nREPL**: the running game opens an nREPL server on localhost, so CIDER or Calva can connect, evaluate code in
  any script's namespace and look at live node state. This waits for the shared p'lisp nREPL core.
- **Attach Script**: p'lisp as a real Godot script language, so a `.plisp` file attaches to any node like a
  GDScript file, with exported variables in the Inspector.

## Tests

`cargo test` runs the unit tests. To release, raise `version` in `Cargo.toml` and merge to main. The release workflow sees that tag v<version>
does not exist yet, builds the plugin for Linux (x86_64 and arm64), Windows and macOS, checks that a fresh project
loads it, creates the release and its tag, and updates the `asset-library` branch for the Godot Asset Library. CI also builds the plugin, imports the demo in headless Godot and runs
`demo/tests/smoke.gd`, which checks that a p'lisp script moves a node, keeps its state, stops an endless loop, and
moves the demo's player.

## Credits and licence

MIT, see `LICENSE`. The demo is *Dodge the Creeps* from
[godotengine/godot-demo-projects](https://github.com/godotengine/godot-demo-projects), MIT, copyright the Godot
Engine contributors; its licence is in `demo/LICENSE-dodge-the-creeps`. Questions: hello@playplisp.com.
