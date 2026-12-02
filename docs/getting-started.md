# p'lisp in Godot in five minutes

You need Godot 4.5 or newer (the standard build, not .NET). Nothing else: the plugin comes built for Windows,
macOS and Linux.

1. **Make a new project.** In the Project Manager choose **Create**, give it a name, and choose **Create & Edit**.

2. **Install the plugin.** Open the **AssetLib** tab at the top of the editor, search for **p'lisp**, choose it,
   then **Download**. In the dialog that follows, keep everything ticked and choose **Install**.
   You now have an `addons/plisp/` folder in the FileSystem dock.

3. **Restart the editor once** (**Project > Reload Current Project**). After the restart the Output panel says
   `p'lisp: .plisp files now show in the FileSystem dock and open in the script editor`.

4. **Run the example.** In the FileSystem dock open `addons/plisp/examples/hello.tscn`, then press **F6** (on a
   Mac **Cmd+R**), or click **Run Current Scene** at the top right. A window opens with a blue square.
   The arrow keys move it, and the Output panel says `p'lisp: hello from Player`.

5. **Look at the Inspector.** In the Scene dock, select **Brain** (under **Player**). The Inspector shows
   **Speed** as a slider, because the script marks `speed` with `^{:export [:double {:min 0 :max 1000}]}`.
   Drag it to 600 and run the scene again with **F6**: the square is twice as fast. Click the revert arrow next to
   **Speed** to go back to the script's 300.

6. **Change it while it runs.** Leave the window open. In the FileSystem dock double-click
   `addons/plisp/examples/hello.plisp`. On the `speed` line, change `300` to `900` and save
   (**Ctrl+S**, on a Mac **Cmd+S**). Within a quarter of a second the square moves three times as fast, and the
   Output panel says `p'lisp: reloaded res://addons/plisp/examples/hello.plisp`.

7. **Try a mistake.** Delete the last `)` in the file and save. The Output panel shows a p'lisp error and the
   square stops, but the game keeps running. Put the `)` back and save: it moves again.

8. **Make your own.** Add a **PlispNode** as a child of any node in your own scene, and set its **Script Path** to
   a new `.plisp` file that starts with `(ns my.thing (:require [plisp.godot :as g]))`. The script drives the
   node's parent. The [README](../README.md#writing-a-script) lists every call.

## When you export your game

Godot exports only the files it knows as resources, and `.plisp` files are plain text to it. In
**Project > Export**, select your preset, open the **Resources** tab, and add `*.plisp` to
**Filters to export non-resource files/folders**. Without this the exported game cannot find its scripts.
