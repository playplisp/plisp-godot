//! The host functions behind `plisp.godot`: Godot's own reflection (`call`, `get`, `set`, ...), so every
//! class works, including classes from other extensions. See `docs/design/godot-scripting.md` §6.

use crate::convert::{object_of, object_ref, to_value, to_variant};
use calc_core::{env::Env, host, value::Gc, Error, Value};
use godot::builtin::{Callable, GString, NodePath, StringName, Variant};
use godot::classes::{ClassDb, Engine, Node, Object, ResourceLoader};
use godot::global::godot_print;
use godot::obj::{Gd, Singleton};
use godot::prelude::ToGodot;

pub const NS: &str = "plisp.godot";

type R = calc_core::Result<Value>;

fn err(msg: impl Into<String>) -> Error {
    Error::Eval(msg.into())
}

/// `:move-and-slide` → `move_and_slide`. Strings pass through as written.
pub fn snake(s: &str) -> String {
    s.replace('-', "_")
}

fn name_of(v: &Value, what: &str) -> calc_core::Result<String> {
    match v {
        Value::Keyword(s) | Value::Symbol(s) => Ok(snake(s)),
        Value::Str(s) => Ok(s.to_string()),
        _ => Err(err(format!("plisp.godot: {what} must be a keyword or a string, got {}", calc_core::printer::print(v)))),
    }
}

/// A property path: `:position`, `"position"` or `[:position :x]` → `position:x`.
fn path_of(v: &Value) -> calc_core::Result<String> {
    match v {
        Value::Vector(s) | Value::List(s) => {
            let parts: calc_core::Result<Vec<String>> = s.items().iter().map(|p| name_of(p, "a property")).collect();
            Ok(parts?.join(":"))
        }
        _ => name_of(v, "a property"),
    }
}

fn obj(v: &Value, f: &str) -> calc_core::Result<Gd<Object>> {
    object_of(v).ok_or_else(|| {
        err(format!(
            "plisp.godot/{f}: expected a Godot object ({{:godot/id n}}), got {}",
            calc_core::printer::print(v)
        ))
    })
}

fn arity(args: &[Value], min: usize, f: &str) -> calc_core::Result<()> {
    if args.len() < min {
        return Err(err(format!("plisp.godot/{f}: needs at least {min} arguments, got {}", args.len())));
    }
    Ok(())
}

fn call(args: &mut [Value]) -> R {
    arity(args, 2, "call")?;
    let mut o = obj(&args[0], "call")?;
    let method = name_of(&args[1], "a method")?;
    if !o.has_method(method.as_str()) {
        return Err(err(format!("plisp.godot/call: {} has no method {method}", o.get_class())));
    }
    let vargs: Vec<Variant> = args[2..].iter().map(|a| to_variant(a, None)).collect();
    Ok(to_value(&o.callv(method.as_str(), &vargs.iter().cloned().collect())))
}

fn get(args: &mut [Value]) -> R {
    arity(args, 2, "get")?;
    let o = obj(&args[0], "get")?;
    let path = path_of(&args[1])?;
    Ok(to_value(&o.get_indexed(&NodePath::from(path.as_str()))))
}

fn set(args: &mut [Value]) -> R {
    arity(args, 3, "set!")?;
    let mut o = obj(&args[0], "set!")?;
    let path = NodePath::from(path_of(&args[1])?.as_str());
    let like = o.get_indexed(&path).get_type();
    let like = if like == godot::builtin::VariantType::NIL { None } else { Some(like) };
    o.set_indexed(&path, &to_variant(&args[2], like));
    Ok(args[2].clone())
}

fn node(args: &mut [Value]) -> R {
    arity(args, 2, "node")?;
    let o = obj(&args[0], "node")?;
    let Ok(n) = o.try_cast::<Node>() else {
        return Err(err("plisp.godot/node: the first argument is not a node"));
    };
    let path = match &args[1] {
        Value::Str(s) => s.to_string(),
        other => path_of(other)?,
    };
    Ok(match n.get_node_or_null(path.as_str()) {
        Some(c) => object_ref(c.instance_id()),
        None => Value::Nil,
    })
}

fn new(args: &mut [Value]) -> R {
    arity(args, 1, "new")?;
    let class = name_of(&args[0], "a class name")?;
    let v = ClassDb::singleton().instantiate(class.as_str());
    if v.is_nil() {
        return Err(err(format!("plisp.godot/new: no class {class}")));
    }
    Ok(to_value(&v))
}

fn load(args: &mut [Value]) -> R {
    arity(args, 1, "load")?;
    let path = name_of(&args[0], "a path")?;
    match ResourceLoader::singleton().load(path.as_str()) {
        Some(r) => {
            crate::pins::pin(r.clone().upcast());
            Ok(object_ref(r.instance_id()))
        }
        None => Err(err(format!("plisp.godot/load: cannot load {path}"))),
    }
}

fn emit(args: &mut [Value]) -> R {
    arity(args, 2, "emit")?;
    let mut o = obj(&args[0], "emit")?;
    let signal = name_of(&args[1], "a signal")?;
    let vargs: Vec<Variant> = args[2..].iter().map(|a| to_variant(a, None)).collect();
    o.emit_signal(signal.as_str(), &vargs);
    Ok(Value::Nil)
}

fn singleton(args: &mut [Value]) -> R {
    arity(args, 1, "singleton")?;
    let name = match &args[0] {
        Value::Keyword(s) | Value::Symbol(s) => s.to_string(),
        Value::Str(s) => s.to_string(),
        v => return Err(err(format!("plisp.godot/singleton: bad name {}", calc_core::printer::print(v)))),
    };
    match Engine::singleton().get_singleton(&StringName::from(name.as_str())) {
        Some(o) => Ok(object_ref(o.instance_id())),
        None => Err(err(format!("plisp.godot/singleton: no singleton {name}"))),
    }
}

fn print(args: &mut [Value]) -> R {
    let text: Vec<String> = args
        .iter()
        .map(|a| match a {
            Value::Str(s) => s.to_string(),
            v => calc_core::printer::print(v),
        })
        .collect();
    godot_print!("{}", text.join(" "));
    Ok(Value::Nil)
}

/// `(connect obj :signal f)`: when the signal fires, call `f` with the signal's arguments.
fn connect(args: &mut [Value]) -> R {
    arity(args, 3, "connect")?;
    let mut o = obj(&args[0], "connect")?;
    let signal = name_of(&args[1], "a signal")?;
    let f = args[2].clone();
    let label = format!("plisp:{signal}");
    let callable = Callable::from_fn(&label, move |vargs: &[&Variant]| {
        let rt = crate::rt::runtime();
        let vals = vargs.iter().map(|v| to_value(v)).collect();
        if let Err(e) = rt.call(&f, vals) {
            godot::global::godot_error!("p'lisp signal handler: {e}");
        }
    });
    o.connect(signal.as_str(), &callable);
    Ok(Value::Nil)
}

fn release(args: &mut [Value]) -> R {
    arity(args, 1, "release")?;
    if let Some(o) = object_of(&args[0]) {
        crate::pins::unpin(o.instance_id());
    }
    Ok(Value::Nil)
}

pub fn register_all(env: &Env) {
    let fns: &[(&str, fn(&mut [Value]) -> R)] = &[
        ("call", call),
        ("get", get),
        ("set!", set),
        ("node", node),
        ("new", new),
        ("load", load),
        ("emit", emit),
        ("singleton", singleton),
        ("print", print),
        ("connect", connect),
        ("release", release),
    ];
    for (name, f) in fns {
        let f = *f;
        let hf: host::HostFn = Gc::new(move |args: &mut [Value]| f(args));
        host::register(env, NS, name, hf).unwrap_or_else(|e| panic!("p'lisp: cannot register {NS}/{name}: {e}"));
    }
}

#[allow(dead_code)]
fn _uses(_: GString) {
    let _ = ().to_variant();
}
