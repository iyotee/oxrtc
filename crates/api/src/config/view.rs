//! The effective configuration of the running server, shared (F22LD3).
//!
//! The binary loads the configuration, builds an [`Effective`] from it and
//! hands this cell to the API (`GET /api/config?effective`); a reload that is
//! accepted puts the new one in, so the route answers what the server was
//! last told, not what it started with.

use std::fmt;
use std::sync::{Arc, PoisonError, RwLock};

use super::print::Effective;

/// A cell holding the latest [`Effective`], cheap to clone and share.
#[derive(Clone)]
pub struct EffectiveView {
    cell: Arc<RwLock<Arc<Effective>>>,
}

impl EffectiveView {
    /// A cell holding `effective`.
    pub fn new(effective: Effective) -> Self {
        Self { cell: Arc::new(RwLock::new(Arc::new(effective))) }
    }

    /// Replaces what the cell holds.
    pub fn set(&self, effective: Effective) {
        *self.cell.write().unwrap_or_else(PoisonError::into_inner) = Arc::new(effective);
    }

    /// What the cell holds now.
    pub fn get(&self) -> Arc<Effective> {
        self.cell.read().unwrap_or_else(PoisonError::into_inner).clone()
    }
}

impl fmt::Debug for EffectiveView {
    /// Nothing of the configuration, secrets hidden or not.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("EffectiveView")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Provenance;
    use serde_norway::Value;

    #[test]
    fn a_set_is_seen_by_every_clone() {
        let one = EffectiveView::new(Effective::new(&Value::Null, &Provenance::default(), vec![]));
        let two = one.clone();
        let tree: Value = serde_norway::from_str("log: {level: trace}").unwrap_or(Value::Null);
        one.set(Effective::new(&tree, &Provenance::of(&tree, 1), vec!["x.yaml".into()]));
        assert!(two.get().to_yaml().contains("level: trace  # source 1: x.yaml"));
    }
}
