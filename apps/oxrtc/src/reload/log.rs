//! The `log:` section, the first keys that take effect at once (PLAN-F22-CONFIG.md
//! F22RL1 (7)): the level of the logger and of each module changes and
//! nothing running is touched. The other `log.*` keys (a format, a sink)
//! arrive with `F22LG2` to `F22LG6`, which widen what this component applies.

use std::sync::Arc;

use oxrtc_api::config::LogSection;

use super::{Applied, Change, Component, Prepared};

/// What applies the section: [`crate::logging::LogApplier::apply`] in the
/// server, a recorder in a test.
pub type ApplyLog = Arc<dyn Fn(&LogSection) + Send + Sync>;

/// Applies `log:` live.
pub struct LogComponent {
    apply: ApplyLog,
}

impl LogComponent {
    /// A component that calls `apply` with the new section.
    pub fn new(apply: ApplyLog) -> Self {
        Self { apply }
    }
}

struct PreparedLog {
    apply: ApplyLog,
    section: LogSection,
}

impl Prepared for PreparedLog {
    fn commit(self: Box<Self>) -> Applied {
        (self.apply)(&self.section);
        tracing::info!(level = %self.section.level, modules = self.section.modules.len(), "reload: log applied");
        Applied::default()
    }
}

impl Component for LogComponent {
    fn name(&self) -> &'static str {
        "log"
    }

    fn prefixes(&self) -> &'static [&'static str] {
        &["log"]
    }

    /// Refuses a level or a module the logger does not know, where a start
    /// would warn and use the default: a reload that keeps the running
    /// levels and says why is better than one that silently picks others.
    fn prepare(&self, change: &Change) -> Result<Box<dyn Prepared>, String> {
        let said = crate::logging::check(&change.new.log);
        if !said.is_empty() {
            return Err(said.join("; "));
        }
        Ok(Box::new(PreparedLog { apply: self.apply.clone(), section: change.new.log.clone() }))
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use oxrtc_api::config::Config;

    use super::*;

    fn change(level: &str, module: Option<(&str, &str)>) -> Change {
        let mut log = LogSection { level: level.to_owned(), ..LogSection::default() };
        if let Some((name, text)) = module {
            log.modules.insert(name.to_owned(), text.to_owned());
        }
        let new = Config { log, ..Config::default() };
        Change { keys: vec!["log.level".into()], old: Arc::default(), new: Arc::new(new) }
    }

    #[test]
    fn a_known_section_is_applied_at_commit_and_not_before() {
        let seen = Arc::new(Mutex::new(Vec::<LogSection>::new()));
        let record = seen.clone();
        let component = LogComponent::new(Arc::new(move |s| record.lock().expect("lock").push(s.clone())));
        let prepared = component.prepare(&change("debug", Some(("rtsp", "trace")))).expect("known");
        assert!(seen.lock().expect("lock").is_empty(), "nothing is visible before the commit");
        assert!(prepared.commit().refused.is_empty());
        let seen = seen.lock().expect("lock");
        assert_eq!((seen[0].level.as_str(), seen[0].modules["rtsp"].as_str()), ("debug", "trace"));
    }

    #[test]
    fn an_unknown_level_or_module_is_refused_and_never_applied() {
        let component = LogComponent::new(Arc::new(|_| panic!("never called")));
        let error = component.prepare(&change("verbose", None)).err().expect("refused");
        assert!(error.contains("log.level") && error.contains("verbose"), "{error}");
        let error = component.prepare(&change("info", Some(("nope", "info")))).err().expect("refused");
        assert!(error.contains("log.nope"), "{error}");
    }
}
