//! The p'lisp side: one runtime per thread (Godot's main thread), scripts as namespaces.
//!
//! This is a thin adapter over calc-core. When the `plisp-embed` crate (LIB1) is published it replaces this
//! file, and nothing outside it changes: the rest of the plugin only uses `Runtime`.

use calc_core::{env::Env, eval, reader, value::Gc, Error, Value};
use std::cell::{Cell, RefCell};

/// Steps one lifecycle call may take before it is stopped. Counted in polls of 256 steps.
pub const DEFAULT_STEP_BUDGET: u32 = 5_000_000;

/// p'lisp helpers every script can use, loaded once per runtime.
const PRELUDE: &str = include_str!("godot.plisp");

pub struct Runtime {
    env: Env,
    polls: Gc<Cell<u32>>,
    budget_hit: Gc<Cell<bool>>,
    budget: Cell<u32>,
}

thread_local! {
    static RT: RefCell<Option<Gc<Runtime>>> = const { RefCell::new(None) };
}

/// The runtime of this thread, made on first use.
pub fn runtime() -> Gc<Runtime> {
    RT.with(|rt| {
        rt.borrow_mut()
            .get_or_insert_with(|| {
                let r = Gc::new(Runtime::new(DEFAULT_STEP_BUDGET));
                crate::api::register_all(&r.env);
                if let Err(e) = r.load("plisp/godot.plisp", PRELUDE) {
                    panic!("p'lisp: the plisp.godot prelude failed to load: {e}");
                }
                r
            })
            .clone()
    })
}

impl Runtime {
    pub fn new(step_budget: u32) -> Self {
        let env = Env::with_prelude();
        let polls: Gc<Cell<u32>> = Gc::new(Cell::new(0));
        let budget_hit: Gc<Cell<bool>> = Gc::new(Cell::new(false));
        let rt = Runtime { env, polls, budget_hit, budget: Cell::new(step_budget) };
        let (p, hit, limit) = (rt.polls.clone(), rt.budget_hit.clone(), step_budget / 256);
        rt.env.set_hooks(
            Gc::new(move || {
                p.set(p.get() + 1);
                if limit > 0 && p.get() > limit {
                    hit.set(true);
                    true
                } else {
                    false
                }
            }),
            Gc::new(|| {}),
        );
        rt
    }

    pub fn env(&self) -> &Env {
        &self.env
    }

    pub fn step_budget(&self) -> u32 {
        self.budget.get()
    }

    /// Start counting a new top-level call. Nested calls (a host function that calls back in) keep counting
    /// against the outermost call, so nesting never dodges the budget.
    fn begin(&self, depth: &Cell<u32>) {
        if depth.get() == 0 {
            self.polls.set(0);
            self.budget_hit.set(false);
        }
        depth.set(depth.get() + 1);
    }

    fn end(&self, depth: &Cell<u32>) {
        depth.set(depth.get() - 1);
    }

    fn explain(&self, e: Error) -> String {
        if self.budget_hit.get() {
            format!("stopped after {} steps (the step budget); is there an endless loop?", self.budget.get())
        } else {
            e.to_string()
        }
    }

    /// Evaluate every top-level form of `src`, in order. Returns the last value.
    pub fn load(&self, file: &str, src: &str) -> Result<Value, String> {
        let _g = Depth::enter(self);
        let mut last = Value::Nil;
        for form in calc_core::clojure_app::top_level_forms(src) {
            calc_core::mem::rearm();
            let f = reader::read(form).map_err(|e| format!("{file}: {}", self.explain(e)))?;
            last = eval::eval(&f, &self.env).map_err(|e| format!("{file}: {}", self.explain(e)))?;
        }
        Ok(last)
    }

    /// Evaluate one string (a REPL line).
    pub fn eval_str(&self, src: &str) -> Result<Value, String> {
        self.load("repl", src)
    }

    /// The function `ns/name`, or None when the script does not define it.
    pub fn resolve(&self, ns: &str, name: &str) -> Option<Value> {
        let src = format!("(when-let [v (resolve '{ns}/{name})] @v)");
        match self.eval_str(&src) {
            Ok(Value::Nil) | Err(_) => None,
            Ok(v) => Some(v),
        }
    }

    /// Call a function value with arguments.
    pub fn call(&self, f: &Value, args: Vec<Value>) -> Result<Value, String> {
        let _g = Depth::enter(self);
        calc_core::mem::rearm();
        let mut args = args;
        eval::Cx::new(&self.env).call(f, &mut args).map_err(|e| self.explain(e))
    }

    /// Print a value as EDN.
    pub fn print(v: &Value) -> String {
        calc_core::printer::print(v)
    }
}

thread_local! {
    static DEPTH: Cell<u32> = const { Cell::new(0) };
}

/// Marks one call into the runtime, so the step budget counts per outermost call.
struct Depth<'a>(&'a Runtime);

impl<'a> Depth<'a> {
    fn enter(rt: &'a Runtime) -> Self {
        DEPTH.with(|d| rt.begin(d));
        Depth(rt)
    }
}

impl Drop for Depth<'_> {
    fn drop(&mut self) {
        DEPTH.with(|d| self.0.end(d));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loads_a_namespace_and_calls_its_functions() {
        let rt = runtime();
        rt.load("t.plisp", "(ns t.a) (defn ready [self state] (assoc state :hits 0))").unwrap();
        let f = rt.resolve("t.a", "ready").expect("ready");
        let v = rt.call(&f, vec![Value::Nil, Value::map(vec![]).unwrap()]).unwrap();
        assert_eq!(Runtime::print(&v), "{:hits 0}");
        assert!(rt.resolve("t.a", "process").is_none());
    }

    #[test]
    fn an_endless_loop_stops_with_a_clear_message() {
        let rt = Runtime::new(100_000);
        let e = rt.eval_str("(loop [] (recur))").unwrap_err();
        assert!(e.contains("step budget"), "{e}");
        // usable afterwards
        assert_eq!(Runtime::print(&rt.eval_str("(+ 1 2)").unwrap()), "3");
    }

    #[test]
    fn reload_replaces_functions() {
        let rt = runtime();
        rt.load("t.plisp", "(ns t.b) (defn f [] 1)").unwrap();
        let before = rt.resolve("t.b", "f").unwrap();
        rt.load("t.plisp", "(ns t.b) (defn f [] 2)").unwrap();
        let after = rt.resolve("t.b", "f").unwrap();
        assert_eq!(Runtime::print(&rt.call(&before, vec![]).unwrap()), "1");
        assert_eq!(Runtime::print(&rt.call(&after, vec![]).unwrap()), "2");
    }
}
