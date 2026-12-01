//! The script editor for `.plisp` files: syntax colours with rainbow brackets, and parinfer.
//!
//! `PlispHighlighter` is registered with Godot's script editor, which offers it for files whose extension is
//! `plisp` (and in Edit > Syntax Highlighter). While a file uses it, it also runs parinfer's indent mode on
//! every edit, so closing brackets follow indentation. Turn parinfer off with the editor setting
//! `plisp/editor/parinfer`.

use crate::lisp_text::{self, Kind, LineStart};
use godot::classes::{EditorInterface, EditorSyntaxHighlighter, IEditorSyntaxHighlighter, TextEdit};
use godot::prelude::*;
use std::cell::{Cell, RefCell};

pub const PARINFER_SETTING: &str = "plisp/editor/parinfer";

/// Rainbow bracket colours, readable on Godot's dark and light editor themes.
const RAINBOW: [&str; 6] = ["#e5a50a", "#4fb3bf", "#e66b5b", "#6aa0ff", "#c9a227", "#b08cd9"];

#[derive(GodotClass)]
#[class(tool, init, base = EditorSyntaxHighlighter)]
pub struct PlispHighlighter {
    /// Line start states, for the text version they were computed from.
    starts: RefCell<(i64, Vec<LineStart>)>,
    /// The text edit whose edits run parinfer (connected once).
    connected: Cell<Option<InstanceId>>,
    base: Base<EditorSyntaxHighlighter>,
}

fn color(key: &str, fallback: &str) -> Color {
    let v = EditorInterface::singleton()
        .get_editor_settings()
        .map(|s| s.get_setting(&format!("text_editor/theme/highlighting/{key}")))
        .unwrap_or_default();
    v.try_to::<Color>().unwrap_or_else(|_| Color::from_html(fallback).unwrap_or(Color::WHITE))
}

fn kind_color(k: Kind) -> Color {
    match k {
        Kind::Plain => color("text_color", "#cdcfd2"),
        Kind::Comment => color("comment_color", "#808080"),
        Kind::Str => color("string_color", "#ffeda1"),
        Kind::Number => color("number_color", "#a1ffe0"),
        Kind::Keyword => color("member_variable_color", "#bce0ff"),
        Kind::Special => color("keyword_color", "#ff7085"),
        Kind::Bracket(d) => Color::from_html(RAINBOW[d as usize % 6]).unwrap_or(Color::WHITE),
    }
}

#[godot_api]
impl IEditorSyntaxHighlighter for PlispHighlighter {
    fn get_name(&self) -> GString {
        "p'lisp".into()
    }

    fn get_supported_languages(&self) -> PackedStringArray {
        PackedStringArray::from(&[GString::from("plisp"), GString::from("p'lisp")])
    }

    fn create(&self) -> Option<Gd<EditorSyntaxHighlighter>> {
        Some(PlispHighlighter::new_gd().upcast())
    }

    fn get_line_syntax_highlighting(&self, line: i32) -> VarDictionary {
        let mut out = VarDictionary::new();
        let Some(te) = self.base().get_text_edit() else { return out };
        self.hook_parinfer(&te);
        let version = te.get_version() as i64;
        {
            let cache = self.starts.borrow();
            if cache.0 != version || cache.1.len() != te.get_line_count() as usize + 1 {
                drop(cache);
                let lines: Vec<String> = (0..te.get_line_count()).map(|i| te.get_line(i).to_string()).collect();
                let refs: Vec<&str> = lines.iter().map(String::as_str).collect();
                *self.starts.borrow_mut() = (version, lisp_text::line_starts(&refs));
            }
        }
        let st = self.starts.borrow().1.get(line as usize).copied().unwrap_or_default();
        let text = te.get_line(line).to_string();
        // Columns are characters; Godot wants a colour where each run starts, and the plain colour after it.
        let plain = kind_color(Kind::Plain);
        let mut runs: Vec<(usize, usize, Kind)> = Vec::new();
        lisp_text::scan_line(&text, st, &mut |c, n, k| runs.push((c, n, k)));
        let mut set = |col: usize, c: Color| {
            let mut d = VarDictionary::new();
            d.set("color", c);
            out.set(col as i64, d);
        };
        set(0, plain);
        for (c, n, k) in runs {
            set(c, kind_color(k));
            set(c + n, plain);
        }
        out
    }
}

thread_local! {
    /// The text from before the last parinfer edit: seeing it again means the user pressed Undo.
    static BEFORE_FIX: RefCell<Option<Vec<String>>> = const { RefCell::new(None) };
}

fn parinfer_on() -> bool {
    EditorInterface::singleton()
        .get_editor_settings()
        .map(|s| s.get_setting(PARINFER_SETTING))
        .map(|v| v.try_to::<bool>().unwrap_or(true))
        .unwrap_or(true)
}

/// Run parinfer on `te` and apply only the lines that change, as one undo step.
fn run_parinfer(mut te: Gd<TextEdit>) {
    if !parinfer_on() {
        return;
    }
    let lines: Vec<String> = (0..te.get_line_count()).map(|i| te.get_line(i).to_string()).collect();
    // After an Undo that took back our own fix, leave the text alone, so Undo keeps working.
    let undone = BEFORE_FIX.with(|b| b.borrow().as_ref() == Some(&lines));
    if undone {
        BEFORE_FIX.with(|b| *b.borrow_mut() = None);
        return;
    }
    let cursor = Some((te.get_caret_line() as usize, te.get_caret_column() as usize));
    let fixed = lisp_text::parinfer_indent(&lines, cursor);
    if fixed == lines {
        return;
    }
    BEFORE_FIX.with(|b| *b.borrow_mut() = Some(lines.clone()));
    let (cl, cc) = (te.get_caret_line(), te.get_caret_column());
    te.begin_complex_operation();
    for (i, (old, new)) in lines.iter().zip(fixed.iter()).enumerate() {
        if old != new {
            te.set_line(i as i32, new.as_str());
        }
    }
    te.end_complex_operation();
    te.set_caret_line(cl);
    te.set_caret_column(cc);
}

impl PlispHighlighter {
    fn hook_parinfer(&self, te: &Gd<TextEdit>) {
        if self.connected.get() == Some(te.instance_id()) {
            return;
        }
        self.connected.set(Some(te.instance_id()));
        // Lisp style for this editor: two spaces, never tabs (parinfer counts columns), and no automatic
        // closing brackets, which parinfer adds itself.
        if let Ok(mut ce) = te.clone().try_cast::<godot::classes::CodeEdit>() {
            ce.set_indent_using_spaces(true);
            ce.set_indent_size(2);
            if parinfer_on() {
                ce.set_auto_brace_completion_enabled(false);
            }
        }
        let id = te.instance_id();
        let callable = Callable::from_fn("plisp_parinfer", move |_args: &[&Variant]| {
            if let Ok(te) = Gd::<TextEdit>::try_from_instance_id(id) {
                run_parinfer(te);
            }
        });
        te.clone().connect("text_changed", &callable);
        // Cmd+Enter (Ctrl+Enter) evaluates the top-level form at the cursor in the running game.
        let eval_key = Callable::from_fn("plisp_eval_at_cursor", move |args: &[&Variant]| {
            let Some(ev) = args.first().and_then(|a| a.try_to::<Gd<godot::classes::InputEventKey>>().ok()) else {
                return;
            };
            let enter = matches!(ev.get_keycode(), godot::global::Key::ENTER | godot::global::Key::KP_ENTER);
            if !(ev.is_pressed() && !ev.is_echo() && enter && (ev.is_meta_pressed() || ev.is_ctrl_pressed())) {
                return;
            }
            if let Ok(mut te) = Gd::<TextEdit>::try_from_instance_id(id) {
                te.accept_event();
                eval_at_cursor(&te);
            }
        });
        te.clone().connect("gui_input", &eval_key);
    }
}

// ---- evaluating in the running game ------------------------------------------------------------------------

thread_local! {
    static REPL_OUT: RefCell<Option<Gd<godot::classes::RichTextLabel>>> = const { RefCell::new(None) };
    static REPL_NS: RefCell<Option<String>> = const { RefCell::new(None) };
    static REPL_PROMPT: RefCell<Option<Gd<godot::classes::Label>>> = const { RefCell::new(None) };
}

fn nrepl_port() -> u16 {
    let ps = godot::classes::ProjectSettings::singleton();
    let key = "plisp/nrepl/port";
    if ps.has_setting(key) { ps.get_setting(key).try_to::<i64>().unwrap_or(7888) as u16 } else { 7888 }
}

/// Show one exchange in the REPL panel (and the Output panel).
fn show(code: &str, result: &Result<crate::nrepl::Reply, String>) {
    let mut text = format!("[color=gray]> {}[/color]\n", code.trim().replace('[', "[lb]"));
    match result {
        Ok(r) => {
            if !r.out.is_empty() {
                text.push_str(&r.out.replace('[', "[lb]"));
            }
            for v in &r.values {
                text.push_str(&format!("[color=#4fb3bf]{}[/color]\n", v.replace('[', "[lb]")));
                godot_print!("p'lisp => {v}");
            }
            if !r.err.is_empty() {
                text.push_str(&format!("[color=#e66b5b]{}[/color]\n", r.err.trim().replace('[', "[lb]")));
                godot_warn!("p'lisp: {}", r.err.trim());
            }
        }
        Err(e) => {
            text.push_str(&format!("[color=#e66b5b]{}[/color]\n", e.replace('[', "[lb]")));
            godot_warn!("p'lisp: {e}");
        }
    }
    REPL_OUT.with(|o| {
        if let Some(out) = o.borrow_mut().as_mut() {
            out.append_text(&text);
        }
    });
}

fn set_repl_ns(ns: &str) {
    REPL_NS.with(|x| *x.borrow_mut() = Some(ns.to_string()));
    REPL_PROMPT.with(|p| {
        if let Some(l) = p.borrow_mut().as_mut() {
            l.set_text(&format!("{ns}=>"));
        }
    });
}

/// The namespace a typed `(in-ns 'x)` or `(ns x ...)` switches to.
fn switched_ns(code: &str) -> Option<String> {
    let c = code.trim_start();
    let rest = c.strip_prefix("(in-ns").map(|r| r.trim_start().trim_start_matches('\''))
        .or_else(|| c.strip_prefix("(ns ").map(str::trim_start))?;
    let name: String = rest.chars().take_while(|ch| !ch.is_whitespace() && *ch != ')').collect();
    (!name.is_empty()).then_some(name)
}

/// The namespace of the .plisp file open in the script editor, if any.
fn open_script_ns() -> Option<String> {
    let se = EditorInterface::singleton().get_script_editor()?;
    let te = se.get_current_editor()?.get_base_editor()?.try_cast::<TextEdit>().ok()?;
    crate::ns_name(&te.get_text().to_string())
}

fn eval_in_game(code: &str, ns: Option<&str>) {
    let r = crate::nrepl::eval_remote(nrepl_port(), code, ns, std::time::Duration::from_secs(3));
    if r.is_ok() {
        if let Some(n) = switched_ns(code) {
            set_repl_ns(&n);
        } else if let Some(n) = r.as_ref().ok().and_then(|x| x.ns.clone()) {
            set_repl_ns(&n);
        } else if let Some(n) = ns {
            set_repl_ns(n);
        }
    }
    show(code, &r);
}

fn eval_at_cursor(te: &Gd<TextEdit>) {
    let lines: Vec<String> = (0..te.get_line_count()).map(|i| te.get_line(i).to_string()).collect();
    let refs: Vec<&str> = lines.iter().map(String::as_str).collect();
    let Some((a, b)) = lisp_text::top_level_form(&refs, te.get_caret_line() as usize) else { return };
    let code = lines[a..=b].join("\n");
    let ns = crate::ns_name(&lines.join("\n"));
    eval_in_game(&code, ns.as_deref());
}

/// The REPL panel at the bottom of the editor: output above, a prompt below.
pub fn make_repl_panel() -> Gd<godot::classes::Control> {
    use godot::classes::{control::SizeFlags, LineEdit, RichTextLabel, VBoxContainer};
    let mut panel = VBoxContainer::new_alloc();
    panel.set_name("p'lisp REPL");
    panel.set_custom_minimum_size(Vector2::new(0.0, 160.0));
    let mut out = RichTextLabel::new_alloc();
    out.set_use_bbcode(true);
    out.set_scroll_follow(true);
    out.set_selection_enabled(true);
    out.set_v_size_flags(SizeFlags::EXPAND_FILL);
    out.append_text(&format!(
        "[color=gray]Evaluates in the running game, in the namespace shown at the prompt (the open script's until you switch with (in-ns 'x)). Run the project ({}), then type a form and press Enter, or press {} on a form in a .plisp file.[/color]\n",
        crate::nrepl::run_hint(),
        crate::nrepl::eval_hint()
    ));
    panel.add_child(&out);
    REPL_OUT.with(|o| *o.borrow_mut() = Some(out));
    let mut row = godot::classes::HBoxContainer::new_alloc();
    let mut prompt = godot::classes::Label::new_alloc();
    prompt.set_text("=>");
    row.add_child(&prompt);
    REPL_PROMPT.with(|p| *p.borrow_mut() = Some(prompt));
    let mut input = LineEdit::new_alloc();
    input.set_placeholder("(def speed 900)   runs in the namespace on the left: the open script's, or the last (in-ns ...)");
    input.set_h_size_flags(SizeFlags::EXPAND_FILL);
    let input_id = input.instance_id();
    input.connect(
        "text_submitted",
        &Callable::from_fn("plisp_repl_submit", move |args: &[&Variant]| {
            let code = args.first().map(|a| a.to::<GString>().to_string()).unwrap_or_default();
            if code.trim().is_empty() {
                return;
            }
            // The namespace: the last one this panel used, else the open script's, so (def speed 900)
            // changes the script's speed rather than user/speed.
            let ns = REPL_NS.with(|x| x.borrow().clone()).or_else(open_script_ns);
            eval_in_game(&code, ns.as_deref());
            if let Ok(mut i) = Gd::<LineEdit>::try_from_instance_id(input_id) {
                i.clear();
            }
        }),
    );
    row.add_child(&input);
    panel.add_child(&row);
    panel.upcast()
}

// ---- picking the highlighter for open files ----------------------------------------------------------------

/// The "p'lisp" item of a Syntax Highlighter menu on a visible path under `node`. The script editor moves each
/// text editor's Edit menu into its own menu bar and shows only the current editor's, so a visible path means
/// the current editor's menu.
fn find_menu_item(node: Gd<godot::classes::Node>, depth: u32) -> Option<(Gd<godot::classes::PopupMenu>, i32)> {
    if let Ok(ci) = node.clone().try_cast::<godot::classes::Control>() {
        if !ci.is_visible() {
            return None;
        }
    }
    if let Ok(menu) = node.clone().try_cast::<godot::classes::PopupMenu>() {
        for i in 0..menu.get_item_count() {
            if menu.get_item_text(i).to_string() == "p'lisp" {
                let id = menu.get_item_id(i);
                return Some((menu, id));
            }
        }
    }
    if depth > 16 {
        return None;
    }
    let n = node.get_child_count_ex().include_internal(true).done();
    for i in 0..n {
        if let Some(c) = node.get_child_ex(i).include_internal(true).done() {
            if let Some(found) = find_menu_item(c, depth + 1) {
                return Some(found);
            }
        }
    }
    None
}

/// Godot keeps each open file's highlighter in its own saved state, and a file first opened as plain text stays
/// plain. When the current editor holds p'lisp (its first form is `(ns ...)`) and does not use the p'lisp
/// highlighter yet, pick p'lisp from its Syntax Highlighter menu, once, so Godot saves the choice itself.
pub fn use_plisp_highlighter_on_open_files(switched: &mut std::collections::HashSet<i64>) {
    let Some(se) = EditorInterface::singleton().get_script_editor() else { return };
    if !se.is_visible_in_tree() {
        return; // the Script screen is not showing; its menus are hidden, so try again when it is
    }
    let Some(ed) = se.get_current_editor() else { return };
    let key = ed.instance_id().to_i64();
    if switched.contains(&key) {
        return;
    }
    let Some(base) = ed.get_base_editor() else { return };
    let Ok(te) = base.try_cast::<TextEdit>() else { return };
    if te.get_syntax_highlighter().is_some_and(|h| h.try_cast::<PlispHighlighter>().is_ok()) {
        switched.insert(key);
        return;
    }
    let text = te.get_text().to_string();
    let first = text.lines().map(str::trim_start).find(|l| !l.is_empty() && !l.starts_with(';'));
    if !first.is_some_and(|l| l.starts_with("(ns ")) {
        return;
    }
    switched.insert(key);
    match find_menu_item(se.upcast(), 0) {
        Some((mut menu, id)) => {
            menu.emit_signal("id_pressed", &[id.to_variant()]);
            let now_plisp = te.get_syntax_highlighter().is_some_and(|h| h.try_cast::<PlispHighlighter>().is_ok());
            godot_print!("p'lisp: switched an open .plisp file to the p'lisp highlighter (ok: {now_plisp})");
        }
        None => godot_warn!(
            "p'lisp: could not find the Syntax Highlighter menu; choose Edit > Syntax Highlighter > p'lisp once"
        ),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn sees_namespace_switches() {
        assert_eq!(super::switched_ns("(in-ns 'creeps.player)").as_deref(), Some("creeps.player"));
        assert_eq!(super::switched_ns("(ns game.a (:require [x]))").as_deref(), Some("game.a"));
        assert_eq!(super::switched_ns("(def speed 900)"), None);
    }
}
