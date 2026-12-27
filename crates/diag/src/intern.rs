//! A bounded interner for the one kind of span name that is not a source
//! literal: a span that carries a `route` field (the API's outermost layer
//! names the route template of the request it serves).
//!
//! A table path is a chain of `&'static str`, so a name built at run time is
//! leaked once and reused after: at most [`MAX_INTERNED`] of them, each at
//! most [`MAX_ROUTE_BYTES`] of route, so the leak is bounded to a few tens of
//! kilobytes whatever clients send. The router's templates are a finite set
//! chosen in the source (a hostile client cannot make a new one: an
//! unmatched path is the fixed `<unmatched>`); the bound is there for the
//! day a caller passes something else, and a name past it is counted under
//! the span's plain name, never dropped. A byte that would break a collapsed
//! stack or a table (`;`, a space, a control character) is written `_`.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock, PoisonError};

/// Most `name:route` strings ever leaked.
pub const MAX_INTERNED: usize = 512;
/// Most bytes of a route kept in a name.
pub const MAX_ROUTE_BYTES: usize = 128;

type Names = HashMap<&'static str, HashMap<String, &'static str>>;

/// A bounded set of leaked `name:route` strings; the profiler uses the one
/// behind [`name_with_route`].
#[derive(Debug)]
pub struct Interner {
    names: Mutex<Names>,
    max: usize,
}

impl Interner {
    /// An interner that leaks at most `max` strings.
    pub fn new(max: usize) -> Self {
        Self { names: Mutex::new(HashMap::new()), max }
    }

    /// The span name `name:route`, leaked once; `name` alone when full.
    pub fn name_with_route(&self, name: &'static str, route: &str) -> &'static str {
        let route = clean(route);
        let mut names = self.names.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(found) = names.get(name).and_then(|routes| routes.get(&route)) {
            return found;
        }
        let held: usize = names.values().map(HashMap::len).sum();
        if held >= self.max {
            return name;
        }
        let leaked: &'static str = Box::leak(format!("{name}:{route}").into_boxed_str());
        names.entry(name).or_default().insert(route, leaked);
        leaked
    }
}

fn clean(route: &str) -> String {
    let mut out = String::with_capacity(route.len().min(MAX_ROUTE_BYTES));
    for c in route.chars() {
        if out.len() + c.len_utf8() > MAX_ROUTE_BYTES {
            break;
        }
        out.push(if c == ';' || c == ' ' || c.is_control() { '_' } else { c });
    }
    out
}

/// The profiler's own interner, bounded by [`MAX_INTERNED`].
pub fn name_with_route(name: &'static str, route: &str) -> &'static str {
    static GLOBAL: OnceLock<Interner> = OnceLock::new();
    GLOBAL.get_or_init(|| Interner::new(MAX_INTERNED)).name_with_route(name, route)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_route_is_joined_to_its_name_and_reused() {
        let a = name_with_route("api_request_test", "/api/streams");
        let b = name_with_route("api_request_test", "/api/streams");
        assert_eq!(a, "api_request_test:/api/streams");
        assert!(std::ptr::eq(a, b), "the same string, not a second leak");
    }

    #[test]
    fn a_separator_or_control_character_is_replaced() {
        assert_eq!(name_with_route("n_sep", "a;b c\nd"), "n_sep:a_b_c_d");
    }

    #[test]
    fn a_long_route_is_cut_on_a_character_boundary() {
        let route = "\u{e9}".repeat(MAX_ROUTE_BYTES);
        let name = name_with_route("n_long", &route);
        assert!(name.len() <= "n_long:".len() + MAX_ROUTE_BYTES);
        assert!(name.ends_with('\u{e9}'));
    }

    #[test]
    fn the_interner_is_bounded_and_falls_back_to_the_plain_name() {
        let interner = Interner::new(8);
        for i in 0..8 {
            assert_ne!(interner.name_with_route("flood", &format!("/r{i}")), "flood");
        }
        assert_eq!(interner.name_with_route("flood", "/one-more"), "flood");
        // A route already held is still found when the interner is full.
        assert_eq!(interner.name_with_route("flood", "/r3"), "flood:/r3");
    }
}
