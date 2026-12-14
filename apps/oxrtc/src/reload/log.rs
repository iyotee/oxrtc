//! `log.level`, the first key that takes effect at once (PLAN-F22-CONFIG.md
//! F22RL1 (7)): the logger's level changes and nothing running is touched.
//! The other `log.*` keys (a level per module, a format, a sink) arrive with
//! `F22LG1` to `F22LG4`, which add their own prefixes here.

use std::sync::Arc;

use super::{Applied, Change, Component, Prepared};

/// What sets the level: [`crate::logging::LevelSetter::set_level`] in the
/// server, a recorder in a test.
pub type SetLevel = Arc<dyn Fn(&str) + Send + Sync>;

/// Applies `log.level` live.
pub struct LogComponent {
    set: SetLevel,
}

impl LogComponent {
    /// A component that calls `set` with the new level.
    pub fn new(set: SetLevel) -> Self {
        Self { set }
    }
}

struct PreparedLevel {
    set: SetLevel,
    level: String,
}

impl Prepared for PreparedLevel {
    fn commit(self: Box<Self>) -> Applied {
        (self.set)(&self.level);
        tracing::info!(level = %self.level, "reload: log.level applied");
        Applied::default()
    }
}

impl Component for LogComponent {
    fn name(&self) -> &'static str {
        "log"
    }

    fn prefixes(&self) -> &'static [&'static str] {
        &["log.level"]
    }

    /// Refuses a level the logger does not know, where a start would warn
    /// and use `info`: a reload that keeps the running level and says why is
    /// better than one that silently picks another.
    fn prepare(&self, change: &Change) -> Result<Box<dyn Prepared>, String> {
        let level = change.new.log.level.clone();
        if crate::logging::parse_level(&level).is_none() {
            let shown: String = level.chars().take(32).collect();
            return Err(format!("log.level: {shown:?} is not trace, debug, info, warn, error or disabled"));
        }
        Ok(Box::new(PreparedLevel { set: self.set.clone(), level }))
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use oxrtc_api::config::Config;

    use super::*;

    fn change(level: &str) -> Change {
        let new = Config { log: oxrtc_api::config::LogSection { level: level.to_owned() }, ..Config::default() };
        Change { keys: vec!["log.level".into()], old: Arc::default(), new: Arc::new(new) }
    }

    #[test]
    fn a_known_level_is_set_at_commit_and_not_before() {
        let seen = Arc::new(Mutex::new(Vec::<String>::new()));
        let record = seen.clone();
        let component = LogComponent::new(Arc::new(move |l| record.lock().expect("lock").push(l.to_owned())));
        let prepared = component.prepare(&change("debug")).expect("debug is a level");
        assert!(seen.lock().expect("lock").is_empty(), "nothing is visible before the commit");
        assert!(prepared.commit().refused.is_empty());
        assert_eq!(*seen.lock().expect("lock"), ["debug"]);
    }

    #[test]
    fn an_unknown_level_is_refused_and_never_set() {
        let component = LogComponent::new(Arc::new(|_| panic!("never called")));
        let error = component.prepare(&change("verbose")).err().expect("refused");
        assert!(error.contains("log.level") && error.contains("verbose"), "{error}");
    }
}
