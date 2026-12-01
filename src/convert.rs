//! How values cross between Godot (`Variant`) and p'lisp (`Value`). See `docs/design/godot-scripting.md` §7.
//!
//! - Floats become exact decimals from their shortest round-trip text, so `0.1` stays `0.1`.
//! - Vector2/3 and Color become vectors of numbers. Going back, the target's current type decides.
//! - Objects become `{:godot/id n}` maps (the instance id as a signed 64-bit integer).

use calc_core::{value::Gc, Value};
use godot::builtin::{Rect2, Array, Color, VarDictionary, GString, NodePath, StringName, Variant, VariantType, Vector2, Vector2i, Vector3, Vector3i};
use godot::classes::Object;
use godot::meta::ToGodot;
use godot::obj::{Gd, InstanceId};
use num_bigint::BigInt;

pub const ID_KEY: &str = "godot/id";

pub fn decimal_from_f64(x: f64) -> Value {
    if !x.is_finite() {
        return Value::Nil;
    }
    if x == x.trunc() && x.abs() < 9.0e15 {
        return Value::Int(x as i64);
    }
    // Rust's Display for f64 is the shortest text that reads back to the same number.
    let s = format!("{x}");
    let (int, frac) = s.split_once('.').unwrap_or((&s, ""));
    let digits: String = format!("{int}{frac}");
    match digits.parse::<BigInt>() {
        Ok(u) => Value::decimal(u, frac.len() as i64, false).unwrap_or(Value::Nil),
        Err(_) => Value::Nil,
    }
}

/// A p'lisp number as an f64, or None when it is not a number.
pub fn to_f64(v: &Value) -> Option<f64> {
    match v {
        Value::Int(i) => Some(*i as f64),
        Value::BigInt(_) | Value::Ratio(_) | Value::Decimal(_) => {
            // Print and parse: exact enough, and this is not the hot path for ints.
            let s = calc_core::printer::print(v);
            if let Some((n, d)) = s.split_once('/') {
                Some(n.parse::<f64>().ok()? / d.parse::<f64>().ok()?)
            } else {
                s.trim_end_matches('M').trim_end_matches('N').parse::<f64>().ok()
            }
        }
        _ => None,
    }
}

pub fn object_ref(id: InstanceId) -> Value {
    Value::map(vec![(Value::keyword(ID_KEY), Value::Int(id.to_i64()))]).unwrap_or(Value::Nil)
}

/// The Godot object a `{:godot/id n}` map names, or None when it is not one or the object is gone.
pub fn object_of(v: &Value) -> Option<Gd<Object>> {
    let Value::Map(_) = v else { return None };
    let id = map_get(v, &Value::keyword(ID_KEY))?;
    let Value::Int(n) = id else { return None };
    let id = InstanceId::try_from_i64(n)?;
    Gd::<Object>::try_from_instance_id(id).ok()
}

pub fn map_get(m: &Value, k: &Value) -> Option<Value> {
    let Value::Map(map) = m else { return None };
    map.entries().iter().find(|(key, _)| key.equiv(k)).map(|(_, v)| v.clone())
}

fn items(v: &Value) -> Option<Vec<Value>> {
    match v {
        Value::Vector(s) | Value::List(s) => Some(s.items().to_vec()),
        _ => None,
    }
}

fn nums(v: &Value) -> Option<Vec<f64>> {
    items(v)?.iter().map(to_f64).collect()
}

pub fn to_value(v: &Variant) -> Value {
    match v.get_type() {
        VariantType::NIL => Value::Nil,
        VariantType::BOOL => Value::Bool(v.to::<bool>()),
        VariantType::INT => Value::Int(v.to::<i64>()),
        VariantType::FLOAT => decimal_from_f64(v.to::<f64>()),
        VariantType::STRING => Value::string(&v.to::<GString>().to_string()),
        VariantType::STRING_NAME => Value::string(&v.to::<StringName>().to_string()),
        VariantType::NODE_PATH => Value::string(&v.to::<NodePath>().to_string()),
        VariantType::VECTOR2 => {
            let p = v.to::<Vector2>();
            vec_of(&[p.x as f64, p.y as f64])
        }
        VariantType::VECTOR2I => {
            let p = v.to::<Vector2i>();
            Value::vector(vec![Value::Int(p.x as i64), Value::Int(p.y as i64)]).unwrap_or(Value::Nil)
        }
        VariantType::VECTOR3 => {
            let p = v.to::<Vector3>();
            vec_of(&[p.x as f64, p.y as f64, p.z as f64])
        }
        VariantType::VECTOR3I => {
            let p = v.to::<Vector3i>();
            Value::vector(vec![Value::Int(p.x as i64), Value::Int(p.y as i64), Value::Int(p.z as i64)])
                .unwrap_or(Value::Nil)
        }
        VariantType::COLOR => {
            let c = v.to::<Color>();
            vec_of(&[c.r as f64, c.g as f64, c.b as f64, c.a as f64])
        }
        VariantType::RECT2 => {
            let r = v.to::<Rect2>();
            Value::map(vec![
                (Value::keyword("position"), vec_of(&[r.position.x as f64, r.position.y as f64])),
                (Value::keyword("size"), vec_of(&[r.size.x as f64, r.size.y as f64])),
            ])
            .unwrap_or(Value::Nil)
        }
        VariantType::ARRAY => {
            let a = v.to::<Array<Variant>>();
            Value::vector(a.iter_shared().map(|x| to_value(&x)).collect()).unwrap_or(Value::Nil)
        }
        VariantType::DICTIONARY => {
            let d = v.to::<VarDictionary>();
            Value::map(d.iter_shared().map(|(k, x)| (key_value(&k), to_value(&x))).collect()).unwrap_or(Value::Nil)
        }
        VariantType::OBJECT => match v.try_to::<Gd<Object>>() {
            Ok(o) => object_ref(o.instance_id()),
            Err(_) => Value::Nil,
        },
        _ => Value::string(&v.stringify().to_string()),
    }
}

/// VarDictionary keys that are strings become keywords, so `(:hp stats)` works.
fn key_value(k: &Variant) -> Value {
    match k.get_type() {
        VariantType::STRING | VariantType::STRING_NAME => Value::keyword(&k.to::<GString>().to_string()),
        _ => to_value(k),
    }
}

fn vec_of(xs: &[f64]) -> Value {
    Value::vector(xs.iter().map(|x| decimal_from_f64(*x)).collect()).unwrap_or(Value::Nil)
}

/// A p'lisp value as a Variant. `like` is the Variant the target holds now (a property's current value),
/// which decides what a vector of numbers becomes; without one, 2 numbers are a Vector2 and 3 a Vector3.
pub fn to_variant(v: &Value, like: Option<VariantType>) -> Variant {
    match v {
        Value::Nil => Variant::nil(),
        Value::Bool(b) => b.to_variant(),
        Value::Int(i) => match like {
            Some(VariantType::FLOAT) => (*i as f64).to_variant(),
            _ => i.to_variant(),
        },
        Value::BigInt(_) | Value::Ratio(_) | Value::Decimal(_) => to_f64(v).unwrap_or(0.0).to_variant(),
        Value::Str(s) => GString::from(&**s).to_variant(),
        Value::Keyword(s) | Value::Symbol(s) => match like {
            Some(VariantType::STRING) => GString::from(&**s).to_variant(),
            _ => StringName::from(&*crate::api::snake(s)).to_variant(),
        },
        Value::Vector(_) | Value::List(_) => {
            if let Some(n) = nums(v) {
                match (like, n.as_slice()) {
                    (Some(VariantType::VECTOR2I), [x, y]) => return Vector2i::new(*x as i32, *y as i32).to_variant(),
                    (Some(VariantType::VECTOR3I), [x, y, z]) => {
                        return Vector3i::new(*x as i32, *y as i32, *z as i32).to_variant();
                    }
                    (Some(VariantType::COLOR), [r, g, b]) => return Color::from_rgb(*r as f32, *g as f32, *b as f32).to_variant(),
                    (Some(VariantType::COLOR), [r, g, b, a]) => {
                        return Color::from_rgba(*r as f32, *g as f32, *b as f32, *a as f32).to_variant();
                    }
                    (None | Some(VariantType::VECTOR2), [x, y]) => return Vector2::new(*x as f32, *y as f32).to_variant(),
                    (None | Some(VariantType::VECTOR3), [x, y, z]) => {
                        return Vector3::new(*x as f32, *y as f32, *z as f32).to_variant();
                    }
                    _ => {}
                }
            }
            let mut a = Array::<Variant>::new();
            for x in items(v).unwrap_or_default() {
                a.push(&to_variant(&x, None));
            }
            a.to_variant()
        }
        Value::Map(_) => {
            if let Some(o) = object_of(v) {
                return o.to_variant();
            }
            let mut d = VarDictionary::new();
            if let Value::Map(m) = v {
                for (k, x) in m.entries().iter() {
                    let key = match k {
                        Value::Keyword(s) => GString::from(&**s).to_variant(),
                        _ => to_variant(k, None),
                    };
                    d.set(key, to_variant(x, None));
                }
            }
            d.to_variant()
        }
        other => GString::from(calc_core::printer::print(other).as_str()).to_variant(),
    }
}

#[allow(dead_code)]
fn _gc_is_used(_: Gc<()>) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn floats_become_short_exact_decimals() {
        assert_eq!(calc_core::printer::print(&decimal_from_f64(0.1)), "0.1");
        assert_eq!(calc_core::printer::print(&decimal_from_f64(-2.5)), "-2.5");
        assert_eq!(calc_core::printer::print(&decimal_from_f64(3.0)), "3");
        assert_eq!(to_f64(&decimal_from_f64(0.1)), Some(0.1));
        assert_eq!(to_f64(&decimal_from_f64(1234.5678)), Some(1234.5678));
    }
}
