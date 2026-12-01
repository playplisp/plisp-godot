//! Runs the game's nREPL server (src/nrepl.rs) once per frame, in debug builds of the running game.
//! Project settings: `plisp/nrepl/enabled` (default true), `plisp/nrepl/port` (default 7888),
//! `plisp/nrepl/enabled_in_release` (default false).

use crate::nrepl;
use godot::classes::{Engine, FileAccess, Os, ProjectSettings, file_access::ModeFlags};
use godot::prelude::*;
use std::cell::Cell;

thread_local! {
    static LAST_FRAME: Cell<u64> = const { Cell::new(u64::MAX) };
    static STARTED: Cell<bool> = const { Cell::new(false) };
}

fn setting(name: &str, default: Variant) -> Variant {
    let ps = ProjectSettings::singleton();
    if ps.has_setting(name) { ps.get_setting(name) } else { default }
}

pub fn port() -> u16 {
    setting("plisp/nrepl/port", (nrepl::DEFAULT_PORT as i64).to_variant()).try_to::<i64>().unwrap_or(7888) as u16
}

fn enabled() -> bool {
    if Engine::singleton().is_editor_hint() {
        return false;
    }
    if !setting("plisp/nrepl/enabled", true.to_variant()).try_to::<bool>().unwrap_or(true) {
        return false;
    }
    Os::singleton().is_debug_build()
        || setting("plisp/nrepl/enabled_in_release", false.to_variant()).try_to::<bool>().unwrap_or(false)
}

/// Call at the start of every PlispNode frame; only the first call in a frame does anything.
pub fn frame() {
    let f = Engine::singleton().get_process_frames();
    if LAST_FRAME.with(|l| l.replace(f)) == f {
        return;
    }
    if !STARTED.with(|s| s.get()) {
        STARTED.with(|s| s.set(true));
        if !enabled() {
            return;
        }
        let port = port();
        // The core's Server is still a stub until LIB1-N4 lands; never take the game down for it.
        match std::panic::catch_unwind(|| nrepl::ensure_started(port)) {
            Ok(Ok(Some(p))) => {
                godot_print!("p'lisp: nREPL on 127.0.0.1:{p}");
                if let Some(mut f) = FileAccess::open("res://.nrepl-port", ModeFlags::WRITE) {
                    f.store_string(&p.to_string());
                }
            }
            Ok(Ok(None)) => {}
            Ok(Err(e)) => godot_warn!("p'lisp: nREPL is off: {e}"),
            Err(_) => godot_warn!("p'lisp: nREPL is off: this build's nREPL core is not finished yet"),
        }
    }
    if std::panic::catch_unwind(nrepl::pump).is_err() {
        godot_warn!("p'lisp: nREPL stopped after an internal error");
    }
}
