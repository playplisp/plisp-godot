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
    }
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
