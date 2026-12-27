//! The `log:` section, the first keys that take effect at once (PLAN-F22-CONFIG.md
//! F22RL1 (7)): the level of the logger and of each module, its layout and
//! its sinks change and nothing running is touched. A sink that cannot be
//! opened (a file in a directory that is not writable) fails the prepare, so
//! the sinks that run stay (MediaMTX's `Reload` restores its previous
//! instance; here nothing was ever changed).

use std::sync::Arc;

use oxrtc_api::config::LogSection;

use super::{Applied, Change, Component, Prepared};

/// What puts a prepared section in force at the commit.
pub type CommitLog = Box<dyn FnOnce() + Send>;

/// What prepares the section: [`crate::logging::LogApplier::prepare`] in the
/// server (it opens the files and fails naming one it cannot), a recorder in
/// a test.
pub type PrepareLog = Arc<dyn Fn(&LogSection) -> Result<CommitLog, String> + Send + Sync>;

/// Applies `log:` live.
pub struct LogComponent {
    prepare: PrepareLog,
}

impl LogComponent {
    /// A component that prepares the new section with `prepare`.
    pub fn new(prepare: PrepareLog) -> Self {
        Self { prepare }
    }
}

struct PreparedLog {
    commit: CommitLog,
    section: LogSection,
}

impl Prepared for PreparedLog {
    fn commit(self: Box<Self>) -> Applied {
        (self.commit)();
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

    /// Refuses a level, a module, a layout or a destination the logger does
    /// not know, where a start would warn and use the default, and a file it
    /// cannot open: a reload that keeps what runs and says why is better than
    /// one that silently picks others.
    fn prepare(&self, change: &Change) -> Result<Box<dyn Prepared>, String> {
        let said = crate::logging::check(&change.new.log);
        if !said.is_empty() {
            return Err(said.join("; "));
        }
        let commit = (self.prepare)(&change.new.log)?;
        Ok(Box::new(PreparedLog { commit, section: change.new.log.clone() }))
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
        let component = LogComponent::new(Arc::new(move |s| {
            let (record, s) = (record.clone(), s.clone());
            Ok(Box::new(move || record.lock().expect("lock").push(s)) as CommitLog)
        }));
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

    #[test]
    fn a_sink_that_cannot_be_opened_fails_the_prepare_and_nothing_is_committed() {
        let committed = Arc::new(Mutex::new(false));
        let flag = committed.clone();
        let component = LogComponent::new(Arc::new(move |_| {
            let _ = &flag;
            Err("cannot open the log file /ro/oxrtc.log: denied".to_owned())
        }));
        let error = component.prepare(&change("info", None)).err().expect("refused");
        assert!(error.contains("/ro/oxrtc.log"), "{error}");
        assert!(!*committed.lock().expect("lock"));
    }
}
