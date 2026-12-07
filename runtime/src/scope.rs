//! App-scoped values: created once per program, looked up by name.

use std::any::Any;
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

/// A store of typed values keyed by name. Clones share the same store.
#[derive(Clone, Default)]
pub struct AppScope(Rc<RefCell<HashMap<String, Box<dyn Any>>>>);

impl AppScope {
    pub fn new() -> AppScope {
        AppScope::default()
    }

    /// Store `value` under `name` unless the name already holds one.
    pub fn put<T: 'static>(&self, name: &str, value: T) {
        self.0
            .borrow_mut()
            .entry(name.to_string())
            .or_insert_with(|| Box::new(value));
    }

    /// The value under `name`, if there is one of type `T`.
    pub fn get<T: Clone + 'static>(&self, name: &str) -> Option<T> {
        self.0.borrow().get(name)?.downcast_ref::<T>().cloned()
    }

    /// The value under `name`, created by `init` the first time.
    pub fn get_or_init<T: Clone + 'static>(&self, name: &str, init: impl FnOnce() -> T) -> T {
        if let Some(v) = self.get(name) {
            return v;
        }
        let v = init();
        self.put(name, v.clone());
        v
    }

    pub fn has(&self, name: &str) -> bool {
        self.0.borrow().contains_key(name)
    }
}

thread_local! {
    static APP: AppScope = AppScope::new();
}

/// The program's app scope.
pub fn app() -> AppScope {
    APP.with(AppScope::clone)
}

pub fn app_put<T: 'static>(name: &str, value: T) {
    app().put(name, value);
}

pub fn app_get<T: Clone + 'static>(name: &str) -> Option<T> {
    app().get(name)
}

pub fn app_get_or_init<T: Clone + 'static>(name: &str, init: impl FnOnce() -> T) -> T {
    app().get_or_init(name, init)
}

pub fn scope_new() -> AppScope {
    AppScope::new()
}

pub fn scope_has(scope: AppScope, name: String) -> bool {
    scope.has(&name)
}

pub fn scope_put_int(scope: AppScope, name: String, value: i64) {
    scope.put(&name, value);
}

pub fn scope_get_int(scope: AppScope, name: String) -> Option<i64> {
    scope.get(&name)
}

pub fn scope_put_text(scope: AppScope, name: String, value: String) {
    scope.put(&name, value);
}

pub fn scope_get_text(scope: AppScope, name: String) -> Option<String> {
    scope.get(&name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn put_keeps_the_first_value() {
        let s = AppScope::new();
        s.put("n", 1_i64);
        s.put("n", 2_i64);
        assert_eq!(s.get::<i64>("n"), Some(1));
        assert_eq!(s.get::<String>("n"), None);
        assert!(!s.has("m"));
    }

    #[test]
    fn get_or_init_runs_once_and_clones_share() {
        let s = AppScope::new();
        let t = s.clone();
        assert_eq!(s.get_or_init("a", || 5_i64), 5);
        assert_eq!(t.get_or_init("a", || 9_i64), 5);
    }
}
