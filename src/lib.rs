//! p'lisp as a scripting language for Godot 4. Stage 1: a `PlispNode` that runs a `.plisp` script for its
//! parent node, with live reload. Design: `docs/design/godot-scripting.md` in the p'lisp repository.

mod api;
mod convert;
mod editor;
mod lisp_text;
mod nrepl;
mod live;
mod pins;
mod rt;

use calc_core::Value;
use godot::classes::{FileAccess, INode, Node, file_access::ModeFlags};
use godot::prelude::*;

struct PlispExtension;

#[gdextension]
unsafe impl ExtensionLibrary for PlispExtension {}

/// Runs a p'lisp script for its parent node. The script is a namespace with any of these functions:
/// `(ready self state)`, `(process self state delta)`, `(physics-process self state delta)`, each returning
/// the node's next state. `self` is the parent node.
#[derive(GodotClass)]
#[class(base = Node)]
pub struct PlispNode {
    /// The `.plisp` file to run (`res://player.plisp`).
    #[export(file = "*.plisp")]
    script_path: GString,
    /// Reload the script when its file changes.
    #[export]
    live_reload: bool,
    ns: String,
    ready_fn: Option<Value>,
    process_fn: Option<Value>,
    physics_fn: Option<Value>,
    state: Value,
    modified: u64,
    since_check: f64,
    failed: bool,
    seen_generation: u64,
    base: Base<Node>,
}

#[godot_api]
impl INode for PlispNode {
    fn init(base: Base<Node>) -> Self {
        PlispNode {
            script_path: GString::new(),
            live_reload: true,
            ns: String::new(),
            ready_fn: None,
            process_fn: None,
            physics_fn: None,
            state: Value::Nil,
            modified: 0,
            since_check: 0.0,
            failed: false,
            seen_generation: 0,
            base,
        }
    }

    fn ready(&mut self) {
        if !self.load_script() {
            return;
        }
        self.state = Value::map(vec![]).unwrap_or(Value::Nil);
        if let Some(f) = self.ready_fn.clone() {
            let args = vec![self.self_ref(), self.state.clone()];
            self.run(&f, args, "ready");
        }
    }

    fn process(&mut self, delta: f64) {
        live::frame();
        // A REPL eval may have redefined this script's functions: look them up again.
        let generation = rt::GENERATION.with(|g| g.get());
        if generation != self.seen_generation {
            self.seen_generation = generation;
            self.resolve_fns();
            self.failed = false;
        }
        if self.live_reload {
            self.since_check += delta;
            if self.since_check >= 0.25 {
                self.since_check = 0.0;
                self.reload_if_changed();
            }
        }
        if let Some(f) = self.process_fn.clone() {
            let args = vec![self.self_ref(), self.state.clone(), convert::decimal_from_f64(delta)];
            self.run(&f, args, "process");
        }
    }

    fn physics_process(&mut self, delta: f64) {
        if let Some(f) = self.physics_fn.clone() {
            let args = vec![self.self_ref(), self.state.clone(), convert::decimal_from_f64(delta)];
            self.run(&f, args, "physics-process");
        }
    }
}

#[godot_api]
impl PlispNode {
    /// Evaluate p'lisp source in the shared runtime and return the result as EDN text (a tiny REPL).
    #[func]
    fn eval_string(&self, src: GString) -> GString {
        match rt::runtime().eval_str(&src.to_string()) {
            Ok(v) => GString::from(rt::Runtime::print(&v).as_str()),
            Err(e) => GString::from(format!("error: {e}").as_str()),
        }
    }

    /// The node's state, as EDN text.
    #[func]
    fn state_edn(&self) -> GString {
        GString::from(rt::Runtime::print(&self.state).as_str())
    }

    /// Load the script again now.
    #[func]
    fn reload(&mut self) {
        if self.load_script() {
            godot_print!("p'lisp: reloaded {}", self.script_path);
        }
    }
}

impl PlispNode {
    fn self_ref(&self) -> Value {
        match self.base().get_parent() {
            Some(p) => convert::object_ref(p.instance_id()),
            None => Value::Nil,
        }
    }

    fn run(&mut self, f: &Value, args: Vec<Value>, what: &str) {
        if self.failed {
            return;
        }
        match rt::runtime().call(f, args) {
            Ok(next) => self.state = next,
            Err(e) => {
                // Stop calling until the script changes, so one error is printed once, not every frame.
                self.failed = true;
                godot_error!("p'lisp {}/{what}: {e}", self.ns);
            }
        }
    }

    fn load_script(&mut self) -> bool {
        let path = self.script_path.clone();
        if path.is_empty() {
            godot_warn!("p'lisp: PlispNode has no script_path");
            return false;
        }
        let Some(file) = FileAccess::open(&path, ModeFlags::READ) else {
            godot_error!("p'lisp: cannot open {path}");
            return false;
        };
        let src = file.get_as_text().to_string();
        self.modified = FileAccess::get_modified_time(&path);
        let Some(ns) = ns_name(&src) else {
            godot_error!("p'lisp: {path} must start with (ns some.name)");
            return false;
        };
        let rt = rt::runtime();
        if let Err(e) = rt.load(&path.to_string(), &src) {
            godot_error!("p'lisp: {e}");
            self.failed = true;
            return false;
        }
        self.ns = ns;
        self.resolve_fns();
        self.failed = false;
        true
    }

    fn resolve_fns(&mut self) {
        if self.ns.is_empty() {
            return;
        }
        let rt = rt::runtime();
        self.ready_fn = rt.resolve(&self.ns, "ready");
        self.process_fn = rt.resolve(&self.ns, "process");
        self.physics_fn = rt.resolve(&self.ns, "physics-process");
    }

    fn reload_if_changed(&mut self) {
        if self.script_path.is_empty() {
            return;
        }
        let m = FileAccess::get_modified_time(&self.script_path);
        if m != 0 && m != self.modified {
            self.reload();
        }
    }
}

/// The namespace a script declares in its first form: `(ns game.player ...)` → `game.player`.
pub(crate) fn ns_name(src: &str) -> Option<String> {
    let first = calc_core::clojure_app::top_level_forms(src).into_iter().next()?;
    let rest = first.trim_start().strip_prefix("(ns")?;
    let name: String = rest
        .trim_start()
        .chars()
        .take_while(|c| !c.is_whitespace() && *c != ')' && *c != '{' && *c != '(')
        .collect();
    (!name.is_empty()).then_some(name)
}

#[cfg(test)]
mod tests {
    #[test]
    fn finds_the_namespace() {
        assert_eq!(super::ns_name(";; hi\n(ns game.player {:x 1})\n(defn f [])").as_deref(), Some("game.player"));
        assert_eq!(super::ns_name("(defn f [])"), None);
    }
}

/// Editor helper: shows `.plisp` files in the FileSystem dock and opens them in Godot's script editor,
/// by adding `plisp` to the editor's text file extensions. It runs only in the editor.
#[derive(GodotClass)]
#[class(tool, init, base = EditorPlugin)]
pub struct PlispEditorPlugin {
    /// The editor still has to hear that its settings changed (sent from a normal frame, see `process`).
    notify_pending: bool,
    highlighter: Option<Gd<editor::PlispHighlighter>>,
    repl_panel: Option<Gd<godot::classes::Control>>,
    base: Base<godot::classes::EditorPlugin>,
}

#[godot_api]
impl godot::classes::IEditorPlugin for PlispEditorPlugin {
    fn enter_tree(&mut self) {
        // Colours, rainbow brackets and parinfer for .plisp files in the script editor.
        let highlighter = editor::PlispHighlighter::new_gd();
        if let Some(mut se) = godot::classes::EditorInterface::singleton().get_script_editor() {
            se.register_syntax_highlighter(&highlighter);
        }
        self.highlighter = Some(highlighter);
        let panel = editor::make_repl_panel();
        self.base_mut().add_control_to_bottom_panel(&panel, "p'lisp REPL");
        self.repl_panel = Some(panel);
        fix_saved_highlighters();
        let Some(mut settings) = godot::classes::EditorInterface::singleton().get_editor_settings() else {
            return;
        };
        if !settings.has_setting(editor::PARINFER_SETTING) {
            settings.set_setting(editor::PARINFER_SETTING, &true.to_variant());
            settings.set_initial_value(editor::PARINFER_SETTING, &true.to_variant(), false);
        }
        let key = "docks/filesystem/textfile_extensions";
        let current = settings.get_setting(key).to::<GString>().to_string();
        if !current.split(',').any(|e| e.trim() == "plisp") {
            let next = if current.trim().is_empty() { "plisp".to_string() } else { format!("{current},plisp") };
            settings.set_setting(key, &GString::from(next.as_str()).to_variant());
            // set_setting alone does not tell the editor. Mark the setting changed, and later send the
            // editor's "settings changed" notification, as EditorSettings::notify_changes does: the editor then
            // refreshes its list of text file extensions (so a double-click opens .plisp files) and rescans.
            settings.mark_setting_changed(key);
            self.notify_pending = true;
            self.base_mut().set_process(true);
        }
    }

    fn exit_tree(&mut self) {
        if let Some(p) = self.repl_panel.take() {
            self.base_mut().remove_control_from_bottom_panel(&p);
            p.free();
        }
        if let Some(h) = self.highlighter.take() {
            if let Some(mut se) = godot::classes::EditorInterface::singleton().get_script_editor() {
                se.unregister_syntax_highlighter(&h);
            }
        }
    }

    /// Sends the notification from an ordinary frame once the editor's own scan is done. Not deferred: the
    /// rescan it starts opens a progress dialog, which Godot refuses during a deferred-call flush.
    fn process(&mut self, _delta: f64) {
        if !self.notify_pending {
            self.base_mut().set_process(false);
            return;
        }
        let ei = godot::classes::EditorInterface::singleton();
        if ei.get_resource_filesystem().is_some_and(|fs| fs.is_scanning()) {
            return;
        }
        self.notify_pending = false;
        self.base_mut().set_process(false);
        if let Some(mut root) = self.base().get_tree().and_then(|t| t.get_root()) {
            root.propagate_notification(10000);
        }
        godot_print!("p'lisp: .plisp files now show in the FileSystem dock and open in the script editor");
    }
}

/// Godot saves each open file's syntax highlighter in the project's script editor cache, and a saved choice
/// wins over picking by extension. A .plisp file opened before this plugin existed is saved as "Plain Text",
/// so switch those to p'lisp before the editor restores them.
fn fix_saved_highlighters() {
    let path = "res://.godot/editor/script_editor_cache.cfg";
    let mut cfg = godot::classes::ConfigFile::new_gd();
    if cfg.load(path) != godot::global::Error::OK {
        return;
    }
    let mut changed = false;
    for section in cfg.get_sections().as_slice() {
        if !section.to_string().ends_with(".plisp") {
            continue;
        }
        let state = cfg.get_value(section, "state");
        let Ok(mut d) = state.try_to::<VarDictionary>() else { continue };
        let current = d.get("syntax_highlighter").map(|v| v.to::<GString>().to_string());
        if current.as_deref() == Some("Plain Text") {
            d.set("syntax_highlighter", "p'lisp");
            cfg.set_value(section, "state", &d.to_variant());
            changed = true;
        }
    }
    if changed {
        cfg.save(path);
    }
}
