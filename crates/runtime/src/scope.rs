//! The values in scope for one web request: an immutable map from name to value.

use crate::{Func, List, Loc, Str};
use std::any::Any;
use std::collections::HashMap;
use std::rc::Rc;

/// Name to value. `with` makes a new map; clones share the old one.
#[derive(Clone, Default, Debug)]
pub struct Values(Rc<HashMap<String, Rc<dyn Any>>>);

impl PartialEq for Values {
    fn eq(&self, other: &Values) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}

impl crate::Nullable for Values {}

impl Values {
    pub fn with<T: 'static>(&self, name: &str, value: T) -> Values {
        let mut map = (*self.0).clone();
        map.insert(name.to_string(), Rc::new(value));
        Values(Rc::new(map))
    }

    pub fn get<T: Clone + 'static>(&self, name: &str) -> Option<T> {
        self.0.get(name)?.downcast_ref::<T>().cloned()
    }
}

pub fn values_empty() -> Values {
    Values::default()
}

pub fn values_with<T: Clone + 'static>(values: Values, name: Str, value: T) -> Values {
    values.with(&name, value)
}

pub fn values_get<T: Clone + 'static>(values: Values, name: Str) -> Option<T> {
    values.get(&name)
}

type RequestFn<E> = dyn Fn(Str, Str, List<(Str, Str)>, Str) -> Result<(i64, Str), E>;

/// Serves `handler` on 127.0.0.1:`port`; a status outside 0..=65535 answers 500.
pub fn serve_http_at<E>(port: i64, handler: Func<RequestFn<E>>, loc: &Loc) -> Result<(), E> {
    crate::server::serve(port, loc, &mut |method, path, headers, body| {
        let headers = headers
            .iter()
            .map(|(k, v)| (k.as_str().into(), v.as_str().into()));
        match (handler.0)(method.into(), path.into(), headers.collect(), body.into()) {
            Ok((status, text)) => (status_code(status), text.to_string()),
            Err(_) => (500, String::new()),
        }
    });
    Ok(())
}

fn status_code(status: i64) -> u16 {
    u16::try_from(status).unwrap_or(500)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_status_outside_u16_answers_500() {
        assert_eq!(status_code(404), 404);
        assert_eq!(status_code(70000), 500);
        assert_eq!(status_code(-1), 500);
    }

    #[test]
    fn a_value_of_another_type_reads_as_none() {
        let v = Values::default().with("n", 1_i64);
        assert_eq!(v.get::<i64>("n"), Some(1));
        assert_eq!(v.get::<Str>("n"), None);
        assert_eq!(v.get::<i64>("m"), None);
    }

    #[test]
    fn with_leaves_the_original_unchanged() {
        let a = Values::default().with("n", 1_i64);
        let b = a.with("n", 2_i64).with("m", 3_i64);
        assert_eq!(a.get::<i64>("n"), Some(1));
        assert_eq!(a.get::<i64>("m"), None);
        assert_eq!(b.get::<i64>("n"), Some(2));
    }
}
