//! Keeps reference-counted Godot objects (loaded resources) alive while p'lisp holds their id.
//! A `{:godot/id n}` map does not keep an object alive, so the runtime pins every resource it hands out
//! until `(plisp.godot/release r)` or until the runtime ends. `docs/design/godot-scripting.md` §7.

use godot::classes::Object;
use godot::obj::{Gd, InstanceId};
use std::cell::RefCell;
use std::collections::HashMap;

thread_local! {
    static PINS: RefCell<HashMap<i64, Gd<Object>>> = RefCell::new(HashMap::new());
}

pub fn pin(o: Gd<Object>) {
    PINS.with(|p| {
        p.borrow_mut().insert(o.instance_id().to_i64(), o);
    });
}

pub fn unpin(id: InstanceId) {
    PINS.with(|p| {
        p.borrow_mut().remove(&id.to_i64());
    });
}
