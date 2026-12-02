//! p'lisp as a scripting language for Godot 4. Stage 1: a `PlispNode` that runs a `.plisp` script for its
//! parent node, with live reload. Design: `docs/design/godot-scripting.md` in the p'lisp repository.

mod api;
mod convert;
mod editor;
mod exports;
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
///
/// A def marked `^{:export <schema>}` in the script shows on this node in the Inspector, and its value starts
/// the node's state under the def's keyword (see `exports.rs`). This is a tool class so the Inspector can ask
/// for those properties; in the editor the script never runs.
#[derive(GodotClass)]
#[class(tool, base = Node)]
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
    /// The script's exported properties, read from the file (not run), and the file time they came from.
    exports: Vec<exports::Export>,
    exports_from: (String, u64),
    /// Values set in the Inspector or saved in the scene, by property name. An export without one follows its
    /// def, so editing the def (in the file or at the REPL) changes the node.
    values: std::collections::HashMap<String, Variant>,
    /// Each export's def value at the last sync, to see when a reload or REPL eval changed the default.
    defaults: std::collections::HashMap<String, Value>,
    running: bool,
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
            exports: Vec::new(),
            exports_from: (String::new(), 0),
            values: std::collections::HashMap::new(),
            defaults: std::collections::HashMap::new(),
            running: false,
            base,
        }
    }

    fn enter_tree(&mut self) {
        if in_editor() {
            return;
        }
        live::node_entered();
    }

    fn exit_tree(&mut self) {
        if in_editor() {
            return;
        }
        live::node_exited();
    }

    fn ready(&mut self) {
        if in_editor() {
            return;
        }
        if !self.load_script() {
            return;
        }
        self.running = true;
        self.state = Value::map(vec![]).unwrap_or(Value::Nil);
        self.sync_exports(true);
        if let Some(f) = self.ready_fn.clone() {
            let args = vec![self.self_ref(), self.state.clone()];
            self.run(&f, args, "ready");
        }
    }

    fn process(&mut self, delta: f64) {
        if in_editor() {
            // Keep the Inspector in step with the file while it is edited.
            self.since_check += delta;
            if self.since_check >= 0.5 {
                self.since_check = 0.0;
                if self.refresh_exports() {
                    self.base_mut().notify_property_list_changed();
                }
            }
            return;
        }
        live::frame();
        // A REPL eval may have redefined this script's functions: look them up again.
        let generation = rt::GENERATION.with(|g| g.get());
        if generation != self.seen_generation {
            self.seen_generation = generation;
            self.resolve_fns();
            self.failed = false;
            self.sync_exports(false);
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
        if in_editor() {
            return;
        }
        if let Some(f) = self.physics_fn.clone() {
            let args = vec![self.self_ref(), self.state.clone(), convert::decimal_from_f64(delta)];
            self.run(&f, args, "physics-process");
        }
    }

    fn get_property_list(&mut self) -> Vec<godot::meta::PropertyInfo> {
        self.refresh_exports();
        let mut out = Vec::new();
        let mut group: Option<&str> = None;
        let mut sorted: Vec<&exports::Export> = self.exports.iter().filter(|e| e.group.is_none()).collect();
        sorted.extend(self.exports.iter().filter(|e| e.group.is_some()));
        for e in sorted {
            if e.group.as_deref() != group {
                group = e.group.as_deref();
                if let Some(g) = group {
                    out.push(godot::meta::PropertyInfo::new_group(g, ""));
                }
            }
            out.push(property_info(e, self.values.contains_key(&e.prop)));
        }
        out
    }

    fn get_property(&self, property: StringName) -> Option<Variant> {
        let name = property.to_string();
        let e = self.exports.iter().find(|e| e.prop == name)?;
        // While the game runs, show the node's live value.
        if self.running {
            if let Some(v) = convert::map_get(&self.state, &Value::keyword(&e.name)) {
                return Some(variant_of(e, &v));
            }
        }
        Some(self.values.get(&name).cloned().unwrap_or_else(|| variant_of(e, &e.default)))
    }

    fn set_property(&mut self, property: StringName, value: Variant) -> bool {
        let name = property.to_string();
        if matches!(name.as_str(), "script_path" | "live_reload" | "name") || name.contains('/') {
            return false;
        }
        self.refresh_exports();
        let Some(e) = self.exports.iter().find(|e| e.prop == name).cloned() else { return false };
        let v = value_of(&e, &value);
        if let Some(why) = e.check(&v) {
            if self.running {
                godot_error!("p'lisp: {why}");
            } else {
                godot_warn!("p'lisp: {why}; using the default");
            }
            return true;
        }
        // Back at the default (the revert arrow): forget the value, so the field follows the def again.
        let variant = variant_of(&e, &v);
        if variant == variant_of(&e, &e.default) {
            self.values.remove(&name);
        } else {
            self.values.insert(name, variant);
        }
        if self.running {
            self.state = assoc(&self.state, Value::keyword(&e.name), v);
        }
        true
    }

    fn property_get_revert(&self, property: StringName) -> Option<Variant> {
        let name = property.to_string();
        self.exports.iter().find(|e| e.prop == name).map(|e| variant_of(e, &e.default))
    }
}

#[godot_api]
impl PlispNode {
    /// Evaluate p'lisp source in the shared runtime and return the result as EDN text (a tiny REPL).
    #[func]
    fn eval_string(&self, src: GString) -> GString {
        // Like a REPL eval: nodes look up their functions and exported defaults again.
        rt::GENERATION.with(|g| g.set(g.get() + 1));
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
        // Let the script read this node's own properties while it runs: Godot calls back into get_property.
        let result = {
            let _guard = self.base_mut();
            rt::runtime().call(f, args)
        };
        match result {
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
        if self.refresh_exports() && self.running {
            self.base_mut().notify_property_list_changed();
        }
        if self.running {
            self.sync_exports(false);
        }
        true
    }

    /// Read the script's exports again if the file changed. True when the list changed.
    fn refresh_exports(&mut self) -> bool {
        let path = self.script_path.to_string();
        if path.is_empty() {
            let changed = !self.exports.is_empty();
            self.exports.clear();
            self.exports_from = (path, 0);
            return changed;
        }
        let m = FileAccess::get_modified_time(&self.script_path);
        if self.exports_from == (path.clone(), m) {
            return false;
        }
        self.exports_from = (path.clone(), m);
        let Some(file) = FileAccess::open(&self.script_path, ModeFlags::READ) else { return false };
        let (mut list, warnings) = exports::read(&file.get_as_text().to_string());
        for w in warnings {
            godot_warn!("p'lisp: {path}: {w}");
        }
        let taken = node_property_names();
        list.retain(|e| {
            let free = !taken.contains(&e.prop);
            if !free {
                godot_warn!("p'lisp: {path}: {}: Node already has a property {}; rename the def", e.name, e.prop);
            }
            free
        });
        let changed = list != self.exports;
        self.exports = list;
        changed
    }

    /// Keep the state's export keys in step with the rule shared with the Unity plugin: a node's own saved value
    /// wins over the def; the def is only the default. `start` fills every key when the node starts. Later, when a
    /// def's value changes (a reload, a REPL def), a node with no saved value that still holds the old default
    /// moves to the new one; a value the script changed is game state and stays.
    fn sync_exports(&mut self, start: bool) {
        let rt = rt::runtime();
        for e in self.exports.clone() {
            let key = Value::keyword(&e.name);
            let def = rt.resolve(&self.ns, &e.name).unwrap_or_else(|| e.default.clone());
            let old = self.defaults.insert(e.prop.clone(), def.clone());
            let held = convert::map_get(&self.state, &key);
            let v = match (self.values.get(&e.prop), held) {
                (Some(saved), _) if start => value_of(&e, saved),
                (Some(_), Some(_)) => continue,
                (Some(saved), None) => value_of(&e, saved),
                (None, None) => def,
                (None, Some(_)) if start => def,
                (None, Some(now)) => match old {
                    Some(old) if !old.equiv(&def) && now.equiv(&old) => def,
                    _ => continue,
                },
            };
            if let Some(why) = e.check(&v) {
                godot_warn!("p'lisp: {why}");
                continue;
            }
            self.state = assoc(&self.state, key, v);
        }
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

/// The properties every PlispNode already has (Node's and its own), which an export must not hide.
fn node_property_names() -> std::collections::HashSet<String> {
    thread_local! {
        static NAMES: std::collections::HashSet<String> = {
            let mut names: std::collections::HashSet<String> = godot::classes::ClassDb::singleton()
                .class_get_property_list("Node")
                .iter_shared()
                .filter_map(|d| d.get("name").map(|n| n.to_string()))
                .collect();
            names.extend(["script_path".to_string(), "live_reload".to_string()]);
            names
        };
    }
    NAMES.with(|n| n.clone())
}

fn in_editor() -> bool {
    godot::classes::Engine::singleton().is_editor_hint()
}

/// `(assoc m k v)` on a map value (a non-map becomes a new map).
fn assoc(m: &Value, k: Value, v: Value) -> Value {
    let mut entries: Vec<(Value, Value)> = match m {
        Value::Map(map) => map.entries().to_vec(),
        _ => Vec::new(),
    };
    match entries.iter_mut().find(|(key, _)| key.equiv(&k)) {
        Some(slot) => slot.1 = v,
        None => entries.push((k, v)),
    }
    Value::map(entries).unwrap_or_else(|_| m.clone())
}

fn variant_type(e: &exports::Export) -> VariantType {
    use exports::Kind::*;
    match e.kind {
        Bool => VariantType::BOOL,
        Int => VariantType::INT,
        Double => VariantType::FLOAT,
        Str { .. } | Enum { .. } | File(_) => VariantType::STRING,
        Keyword => VariantType::STRING_NAME,
        Vector2 => VariantType::VECTOR2,
        Vector2i => VariantType::VECTOR2I,
        Vector3 => VariantType::VECTOR3,
        Color { .. } => VariantType::COLOR,
    }
}

/// `saved`: the node has its own value, so it is stored in the scene. Without one the field follows the def,
/// and storing the def's current value would pin the node to it.
fn property_info(e: &exports::Export, saved: bool) -> godot::meta::PropertyInfo {
    use exports::Kind;
    use godot::global::{PropertyHint, PropertyUsageFlags};
    let (hint, hint_string) = match &e.kind {
        Kind::Int | Kind::Double => match e.range_hint() {
            Some(h) => (PropertyHint::RANGE, h),
            None => (PropertyHint::NONE, String::new()),
        },
        Kind::Str { multiline: true } => (PropertyHint::MULTILINE_TEXT, String::new()),
        Kind::Enum { choices, .. } => (PropertyHint::ENUM, choices.join(",")),
        Kind::File(pattern) => (PropertyHint::FILE, pattern.clone()),
        Kind::Color { alpha: false } => (PropertyHint::COLOR_NO_ALPHA, String::new()),
        _ => (PropertyHint::NONE, String::new()),
    };
    godot::meta::PropertyInfo {
        variant_type: variant_type(e),
        class_id: godot::meta::ClassId::none(),
        property_name: StringName::from(e.prop.as_str()),
        hint_info: godot::meta::PropertyHintInfo { hint, hint_string: GString::from(hint_string.as_str()) },
        usage: if saved { PropertyUsageFlags::DEFAULT } else { PropertyUsageFlags::EDITOR },
    }
}

/// A p'lisp value as this property's Variant.
fn variant_of(e: &exports::Export, v: &Value) -> Variant {
    use exports::Kind;
    match (&e.kind, v) {
        (Kind::Keyword, Value::Keyword(k)) => StringName::from(&**k).to_variant(),
        (Kind::Enum { .. }, Value::Keyword(k)) => GString::from(&**k).to_variant(),
        (Kind::Enum { .. }, Value::Str(k)) => GString::from(&**k).to_variant(),
        _ => convert::to_variant(v, Some(variant_type(e))),
    }
}

/// A Variant from the Inspector, a scene file or GDScript as this property's p'lisp value.
fn value_of(e: &exports::Export, v: &Variant) -> Value {
    use exports::Kind;
    let text = || v.stringify().to_string();
    match &e.kind {
        Kind::Keyword => Value::keyword(&text()),
        Kind::Enum { keywords: true, .. } => Value::keyword(&text()),
        Kind::Enum { keywords: false, .. } => Value::string(&text()),
        // An integral float set on an int property (from GDScript, say) is still an int.
        Kind::Int if v.get_type() == VariantType::FLOAT && v.to::<f64>().fract() == 0.0 => Value::Int(v.to::<f64>() as i64),
        _ => convert::to_value(v),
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
    since_check: f64,
    /// Editors already switched to the p'lisp highlighter once (a later choice by hand is kept).
    switched: std::collections::HashSet<i64>,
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
            // Not in a headless run (an import or a CI check): it quits right away, and a rescan still running
            // then aborts the process.
            let headless = godot::classes::DisplayServer::singleton().get_name().to_string() == "headless";
            self.notify_pending = !headless;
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
    fn ready(&mut self) {
        // Stays on: process() also puts the p'lisp highlighter on .plisp files that open as plain text.
        self.base_mut().set_process(true);
    }

    fn process(&mut self, delta: f64) {
        self.since_check += delta;
        if self.since_check >= 0.5 {
            self.since_check = 0.0;
            editor::use_plisp_highlighter_on_open_files(&mut self.switched);
        }
        if !self.notify_pending {
            return;
        }
        let ei = godot::classes::EditorInterface::singleton();
        if ei.get_resource_filesystem().is_some_and(|fs| fs.is_scanning()) {
            return;
        }
        self.notify_pending = false;
        if let Some(mut root) = self.base().get_tree().and_then(|t| t.get_root()) {
            root.propagate_notification(10000);
        }
        godot_print!("p'lisp: .plisp files now show in the FileSystem dock and open in the script editor");
    }

}
