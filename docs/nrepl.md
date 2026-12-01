# Live editing over nREPL (plan)

Today a `.plisp` file reloads when you save it. This plan adds live evaluation: connect Calva or CIDER to the
running game and evaluate one form at a time, for example `(def speed 900)` in `creeps.player`, and the player
changes on the next frame.

## How it works

1. **The server lives in the running game, not the editor.** When a scene with a `PlispNode` starts in a debug
   build, the plugin opens an nREPL server on `127.0.0.1`, port 7888 by default (project setting
   `plisp/nrepl/port`), and writes `.nrepl-port` in the project folder so Calva and CIDER find it.
2. **It is p'lisp's shared nREPL core** (`plisp-nrepl`, CADR-0231), not a second implementation. The plugin
   supplies three things:
   - a `Transport`: a non-blocking TCP listener and connections, polled once per frame (`recv(0)`), so the game
     never waits on the network;
   - an `Evaluator`: evals go into the same runtime the scripts use, in the session's namespace, under the same
     step budget, and `println` output goes to Godot's Output panel as well as the editor;
   - `now_ms` for `Server::tick`, called once per frame.
3. **Why a def is enough.** A function body reads a var such as `speed` each time it runs, so `(def speed 900)`
   takes effect on the next frame. `PlispNode` caches its lifecycle functions, so after each nREPL eval it looks
   them up again, and a new `(defn process ...)` also takes effect on the next frame. Each node keeps its state.
4. **Safety.** Loopback only, so the auth mode is `Loopback` (an editor on the same machine). The server is off in
   exported release builds unless the project turns `plisp/nrepl/enabled_in_release` on, and it never binds to
   another interface.

## Steps you will be able to follow

1. Run the demo with F5. The Output panel says `p'lisp: nREPL on 127.0.0.1:7888`.
2. In VS Code with Calva, run "Connect to a running REPL server in the project", pick "Generic", and accept the
   port from `.nrepl-port`.
3. Open `player.plisp`, put the cursor on `(def speed 400)`, change it to 900 and evaluate the form (Alt+Enter in
   Calva). The player speeds up at once, without saving the file.
4. Evaluate `(plisp.godot/get (plisp.godot/singleton "Engine") :get-frames-per-second)` to read the game's
   live state.

## Order of work

1. Wait for the core's sessions and ops (N2) and auth (N3) to reach `main`, and for the public plisp repository to
   carry them.
2. The Godot adapter: transport, evaluator, per-frame driver, project settings, `.nrepl-port`.
3. A headless test: start the demo, connect from the test over TCP, eval `(def speed 900)`, and check that the
   player moves faster.
4. README steps for Calva and CIDER.

## The demo recording (for Mastodon)

When live eval works, record a short GIF on the Mac:

- Layout: VS Code with Calva on the left two thirds, the running game docked on the right third, both visible
  at once. Editor font at 20 pt or more, a light or high-contrast theme, nothing else on screen.
- Script, about 15 seconds: the player moves normally; the cursor goes to `(def speed 400)`, changes it to
  `900`, and evaluates it (the Calva result `#'creeps.player/speed` flashes inline); the player visibly speeds
  up; then evaluate a new `process` rule (for example the wrap-around edges) and walk off one edge to come back
  on the other. No file is saved during the recording.
- Keep it under 10 MB and 800 px wide so Mastodon plays it inline.
