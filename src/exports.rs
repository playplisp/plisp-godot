//! Exported properties: `(def ^{:export <schema>} name default)` in a script shows as an editable field in
//! Godot's Inspector (CADR-0240, `docs/design/data-schemas.md` §5 in the p'lisp repository).
//!
//! The list is read from the file with the reader only, never by running the script, so the editor and the game
//! read the same list the same way. This module is pure (no Godot calls) so it is unit tested; `lib.rs` turns an
//! [`Export`] into a Godot property.

use calc_core::{Form, Value};

/// The kinds of value an Inspector field can hold (`data-schemas.md` §5.3).
#[derive(Debug, Clone, PartialEq)]
pub enum Kind {
    Bool,
    Int,
    Double,
    Str { multiline: bool },
    Keyword,
    /// `[:enum :a :b]`: the choices as written, and whether they were keywords.
    Enum { choices: Vec<String>, keywords: bool },
    Vector2,
    Vector2i,
    Vector3,
    Color { alpha: bool },
    File(String),
}

/// One exported property.
#[derive(Debug, Clone, PartialEq)]
pub struct Export {
    /// The var's name as written (`max-speed`); the state key is this as a keyword.
    pub name: String,
    /// The Inspector name (`max_speed`).
    pub prop: String,
    pub kind: Kind,
    pub min: Option<f64>,
    pub max: Option<f64>,
    pub step: Option<f64>,
    /// Range extras for the hint string: `exp`, `or_greater`, `or_less`, `suffix:px`.
    pub extras: Vec<String>,
    pub group: Option<String>,
    pub default: Value,
}

impl Export {
    /// Godot's hint string for a range, `"min,max,step[,extras]"`, or `None` when the field has no range.
    pub fn range_hint(&self) -> Option<String> {
        if !matches!(self.kind, Kind::Int | Kind::Double) || (self.min.is_none() && self.max.is_none()) {
            return None;
        }
        let int = self.kind == Kind::Int;
        let step = self.step.unwrap_or(if int { 1.0 } else { 0.001 });
        // One open side: the Inspector still needs a span, so give it 100 and let it go further that way.
        let (lo, hi, mut extras) = match (self.min, self.max) {
            (Some(lo), Some(hi)) => (lo, hi, vec![]),
            (Some(lo), None) => (lo, lo + 100.0, vec!["or_greater".to_string()]),
            (None, Some(hi)) => (hi - 100.0, hi, vec!["or_less".to_string()]),
            (None, None) => unreachable!(),
        };
        for e in &self.extras {
            if !extras.contains(e) {
                extras.push(e.clone());
            }
        }
        let mut parts = vec![num(lo), num(hi), num(step)];
        parts.extend(extras);
        Some(parts.join(","))
    }

    /// Why `v` is not a valid value for this property, or `None` when it is.
    pub fn check(&self, v: &Value) -> Option<String> {
        let bad = |want: &str| Some(format!("{}: should be {want}, got {}", self.name, calc_core::printer::print(v)));
        let bounds = |x: f64| {
            if let Some(lo) = self.min.filter(|lo| x < *lo) {
                return Some(format!("{}: should be at least {}, got {}", self.name, num(lo), num(x)));
            }
            if let Some(hi) = self.max.filter(|hi| x > *hi) {
                return Some(format!("{}: should be at most {}, got {}", self.name, num(hi), num(x)));
            }
            None
        };
        match &self.kind {
            Kind::Bool => (!matches!(v, Value::Bool(_))).then(|| bad("true or false")).flatten(),
            Kind::Int => match v {
                Value::Int(i) => bounds(*i as f64),
                _ => bad("an integer"),
            },
            Kind::Double => match number(v) {
                Some(x) => bounds(x),
                None => bad("a number"),
            },
            Kind::Str { .. } | Kind::File(_) => (!matches!(v, Value::Str(_))).then(|| bad("a string")).flatten(),
            Kind::Keyword => (!matches!(v, Value::Keyword(_))).then(|| bad("a keyword")).flatten(),
            Kind::Enum { choices, keywords } => {
                let ok = match v {
                    Value::Keyword(k) => choices.iter().any(|c| c == k.as_str()),
                    Value::Str(t) => choices.iter().any(|c| c == &**t),
                    _ => false,
                };
                if ok {
                    return None;
                }
                let shown: Vec<String> =
                    choices.iter().map(|c| if *keywords { format!(":{c}") } else { format!("{c:?}") }).collect();
                bad(&format!("one of {}", shown.join(" ")))
            }
            Kind::Vector2 => (!numbers(v, &[2], false)).then(|| bad("[x y]")).flatten(),
            Kind::Vector2i => (!numbers(v, &[2], true)).then(|| bad("[x y] in whole numbers")).flatten(),
            Kind::Vector3 => (!numbers(v, &[3], false)).then(|| bad("[x y z]")).flatten(),
            Kind::Color { .. } => (!numbers(v, &[3, 4], false)).then(|| bad("[r g b] or [r g b a]")).flatten(),
        }
    }
}

fn num(x: f64) -> String {
    if x.fract() == 0.0 && x.abs() < 1e15 { format!("{}", x as i64) } else { format!("{x}") }
}

fn number(v: &Value) -> Option<f64> {
    crate::convert::to_f64(v)
}

fn numbers(v: &Value, lens: &[usize], ints: bool) -> bool {
    let (Value::Vector(s) | Value::List(s)) = v else { return false };
    let xs = s.items();
    lens.contains(&xs.len()) && xs.iter().all(|x| if ints { matches!(x, Value::Int(_)) } else { number(x).is_some() })
}

/// The exported properties of a script, and one line for each export that could not be taken.
pub fn read(src: &str) -> (Vec<Export>, Vec<String>) {
    let mut out = Vec::new();
    let mut warnings = Vec::new();
    for text in calc_core::clojure_app::top_level_forms(src) {
        if !text.contains("export") {
            continue;
        }
        let Ok(form) = calc_core::read(&text) else { continue };
        match export_of(&form) {
            Ok(Some(e)) => {
                if matches!(e.prop.as_str(), "script_path" | "live_reload") {
                    warnings.push(format!("{}: that name belongs to PlispNode itself; rename the def", e.name));
                } else if let Some(w) = e.check(&e.default) {
                    warnings.push(format!("{w} (the default)"));
                } else {
                    out.push(e);
                }
            }
            Ok(None) => {}
            Err(w) => warnings.push(w),
        }
    }
    (out, warnings)
}

/// `(" dynamic" [name [meta …]] (def name … default))`, the reader's shape for a def whose name has metadata.
fn export_of(form: &Form) -> Result<Option<Export>, String> {
    let Form::List(items) = form else { return Ok(None) };
    let [Form::Symbol(head), Form::Vector(named), Form::List(def)] = &items[..] else { return Ok(None) };
    if head.as_str() != " dynamic" {
        return Ok(None);
    }
    let Some(Form::Symbol(op)) = def.first() else { return Ok(None) };
    if !matches!(op.as_str(), "def" | "defonce") {
        return Ok(None);
    }
    let [Form::Symbol(name), Form::Vector(metas), ..] = &named[..] else { return Ok(None) };
    let name = name.as_str().to_string();
    // `^:export` or `^{:export schema}`; any other metadata is not ours.
    let mut schema: Option<Option<&Form>> = None;
    for m in metas.iter() {
        match m {
            Form::Keyword(k) if k.as_str() == "export" => schema = Some(None),
            Form::Map(entries) => {
                for (k, v) in entries.iter() {
                    if matches!(k, Form::Keyword(k) if k.as_str() == "export") {
                        schema = Some(match v {
                            Form::Bool(true) => None,
                            other => Some(other),
                        });
                    }
                }
            }
            _ => {}
        }
    }
    let Some(schema) = schema else { return Ok(None) };
    // `(def name default)` or `(def name "doc" default)`.
    let default_form = match &def[..] {
        [_, _, d] => d,
        [_, _, Form::Str(_), d] => d,
        _ => return Err(format!("{name}: an exported def needs a default value")),
    };
    let Some(mut default) = literal(default_form) else {
        return Err(format!("{name}: an exported default must be written out in the file, not computed"));
    };
    let mut e = Export {
        prop: crate_snake(&name),
        name: name.clone(),
        kind: Kind::Bool,
        min: None,
        max: None,
        step: None,
        extras: vec![],
        group: None,
        default: Value::Nil,
    };
    match schema {
        None => {
            e.kind = match &default {
                Value::Bool(_) => Kind::Bool,
                Value::Int(_) => Kind::Int,
                Value::Str(_) => Kind::Str { multiline: false },
                Value::Keyword(_) => Kind::Keyword,
                v if v.is_number() => Kind::Double,
                _ => return Err(format!("{name}: ^:export needs a schema for this default, as in ^{{:export [:vector :int]}}")),
            }
        }
        Some(s) => schema_into(&mut e, s)?,
    }
    // A whole number default of a :double field is fine: 400 means 400.0.
    if e.kind == Kind::Double {
        if let Value::Int(i) = default {
            default = Value::decimal(num_bigint::BigInt::from(i), 0, false).unwrap_or(Value::Int(i));
        }
    }
    e.default = default;
    Ok(Some(e))
}

fn schema_into(e: &mut Export, s: &Form) -> Result<(), String> {
    let name = e.name.clone();
    let refuse = || {
        Err(format!(
            "{name}: Godot's Inspector can't show {}. Exportable schemas: docs/design/data-schemas.md §5.3 in the p'lisp repository",
            show(s)
        ))
    };
    let (ty, props, children): (&str, &[(Form, Form)], &[Form]) = match s {
        Form::Keyword(k) => (k.as_str(), &[], &[]),
        Form::Vector(v) => match &v[..] {
            [Form::Keyword(k), Form::Map(p), rest @ ..] => (k.as_str(), &p[..], rest),
            [Form::Keyword(k), rest @ ..] => (k.as_str(), &[], rest),
            _ => return refuse(),
        },
        Form::Symbol(_) => return Err(format!("{name}: an exported schema must be written out in the file, not computed")),
        _ => return refuse(),
    };
    let prop = |key: &str| props.iter().find(|(k, _)| matches!(k, Form::Keyword(x) if x.as_str() == key)).map(|(_, v)| v);
    let pnum = |key: &str| prop(key).and_then(literal).and_then(|v| number(&v));
    let ptrue = |key: &str| matches!(prop(key), Some(Form::Bool(true)));
    e.group = match prop("export/group") {
        Some(Form::Str(g)) => Some(g.as_str().to_string()),
        _ => None,
    };
    e.kind = match ty {
        "boolean" => Kind::Bool,
        "int" | "double" => {
            e.min = pnum("min");
            e.max = pnum("max");
            e.step = pnum("export/step");
            if ptrue("godot/exp") {
                e.extras.push("exp".into());
            }
            if ptrue("godot/or-greater") {
                e.extras.push("or_greater".into());
            }
            if ptrue("godot/or-less") {
                e.extras.push("or_less".into());
            }
            if let Some(Form::Str(sfx)) = prop("export/suffix") {
                e.extras.push(format!("suffix:{}", sfx.as_str()));
            }
            if ty == "int" { Kind::Int } else { Kind::Double }
        }
        "string" => Kind::Str { multiline: ptrue("export/multiline") },
        "keyword" => Kind::Keyword,
        "enum" => {
            let mut choices = Vec::new();
            let mut keywords = true;
            for c in children {
                match c {
                    Form::Keyword(k) => choices.push(k.as_str().to_string()),
                    Form::Str(t) => {
                        keywords = false;
                        choices.push(t.as_str().to_string());
                    }
                    _ => return refuse(),
                }
            }
            if choices.is_empty() {
                return refuse();
            }
            Kind::Enum { choices, keywords }
        }
        "engine/vector2" => Kind::Vector2,
        "engine/vector2i" => Kind::Vector2i,
        "engine/vector3" => Kind::Vector3,
        "engine/color" => Kind::Color { alpha: !ptrue("godot/no-alpha") },
        "engine/file" => match children {
            [Form::Str(p)] => Kind::File(p.as_str().to_string()),
            [] => Kind::File(String::new()),
            _ => return refuse(),
        },
        "engine/asset" | "engine/node" | "vector" | "maybe" => {
            return Err(format!("{name}: {} exports are not in this version of the plugin yet", show(s)));
        }
        _ => return refuse(),
    };
    Ok(())
}

/// A literal default as a value: numbers, strings, keywords, booleans, nil and vectors of those.
fn literal(f: &Form) -> Option<Value> {
    Some(match f {
        Form::Nil => Value::Nil,
        Form::Bool(b) => Value::Bool(*b),
        Form::Int(i) => Value::Int(*i),
        Form::Decimal(u, s) => Value::decimal((**u).clone(), *s, false).ok()?,
        Form::Ratio(n, d) => Value::ratio((**n).clone(), (**d).clone()).ok()?,
        Form::Str(s) => Value::string(s.as_str()),
        Form::Keyword(k) => Value::keyword(k.as_str()),
        Form::Vector(items) => Value::vector(items.iter().map(literal).collect::<Option<Vec<_>>>()?).ok()?,
        _ => return None,
    })
}

fn show(f: &Form) -> String {
    match f {
        Form::Keyword(k) => format!(":{}", k.as_str()),
        Form::Symbol(s) => s.as_str().to_string(),
        Form::Str(s) => format!("{:?}", s.as_str()),
        Form::Int(i) => i.to_string(),
        Form::Vector(v) => format!("[{}]", v.iter().map(show).collect::<Vec<_>>().join(" ")),
        Form::Map(m) => format!("{{{}}}", m.iter().map(|(k, v)| format!("{} {}", show(k), show(v))).collect::<Vec<_>>().join(" ")),
        Form::List(v) => format!("({})", v.iter().map(show).collect::<Vec<_>>().join(" ")),
        _ => "…".to_string(),
    }
}

fn crate_snake(s: &str) -> String {
    s.trim_end_matches('?').replace('-', "_")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn one(src: &str) -> Export {
        let (mut v, w) = read(src);
        assert!(w.is_empty(), "{w:?}");
        assert_eq!(v.len(), 1);
        v.remove(0)
    }

    #[test]
    fn a_double_range() {
        let e = one("(ns a)\n(def ^{:export [:double {:min 0 :max 30}]} speed 7)");
        assert_eq!(e.name, "speed");
        assert_eq!(e.kind, Kind::Double);
        assert_eq!(e.range_hint().as_deref(), Some("0,30,0.001"));
        assert_eq!(calc_core::printer::print(&e.default), "7");
        assert!(e.check(&e.default).is_none());
        assert!(e.check(&Value::Int(31)).unwrap().contains("at most 30"));
    }

    #[test]
    fn inferred_from_the_default_and_names() {
        let (v, w) = read("(def ^:export max-speed 400)\n(def ^:export title \"Hi\")\n(def ^:export on? true)\n(def plain 1)");
        assert!(w.is_empty(), "{w:?}");
        assert_eq!(v.iter().map(|e| e.prop.as_str()).collect::<Vec<_>>(), ["max_speed", "title", "on"]);
        assert_eq!(v[0].kind, Kind::Int);
    }

    #[test]
    fn enums_extras_groups_and_one_bound() {
        let e = one("(def ^{:export [:enum :easy :hard]} level :easy)");
        assert_eq!(e.kind, Kind::Enum { choices: vec!["easy".into(), "hard".into()], keywords: true });
        assert!(e.check(&Value::keyword("medium")).is_some());
        let e = one("(def ^{:export [:int {:min 1 :export/step 5 :export/suffix \"px\" :export/group \"Move\"}]} jump 10)");
        assert_eq!(e.range_hint().as_deref(), Some("1,101,5,or_greater,suffix:px"));
        assert_eq!(e.group.as_deref(), Some("Move"));
    }

    #[test]
    fn refuses_what_it_cannot_show() {
        let (v, w) = read("(def ^{:export [:or :int :string]} x 1)\n(def ^{:export Pos} y 1)\n(def ^:export z (+ 1 2))\n(def ^{:export [:int {:max 3}]} n 5)");
        assert!(v.is_empty());
        assert_eq!(w.len(), 4, "{w:?}");
        assert!(w[0].contains("can't show [:or :int :string]"));
        assert!(w[1].contains("not computed"));
        assert!(w[2].contains("not computed"));
        assert!(w[3].contains("at most 3"));
    }

    #[test]
    fn vectors_and_colours() {
        let e = one("(def ^{:export :engine/vector2} start [1 2.5])");
        assert!(e.check(&e.default).is_none());
        assert!(e.check(&Value::Int(1)).is_some());
        let e = one("(def ^{:export [:engine/color {:godot/no-alpha true}]} tint [1 0 0])");
        assert_eq!(e.kind, Kind::Color { alpha: false });
    }
}
