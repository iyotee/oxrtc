//! The `-vf` chain of an `ffmpeg:` source, as a list of filters the engines of
//! `#hardware` rewrite (F16 FFHW3).
//!
//! go2rtc keeps the chain as a list of strings (`Args.Filters` in
//! `pkg/ffmpeg/ffmpeg.go`) with `AddFilter`, `InsertFilter` and `HasFilters`;
//! `MakeHardware` then renames `scale=` to the engine's own and puts an upload
//! in front. An element may hold a comma (`transpose=1,transpose=1` is one
//! element, the half turn), which is how `MakeHardware` recognises it.
//!
//! oxrtc marks one more thing: a filter that only runs on pictures in system
//! memory (an operator's inline `-vf`, a built-in layout, `drawtext`). go2rtc's
//! hardware path hands such a filter a picture that lives on the GPU and
//! FFmpeg refuses the graph; here the engine sees the mark and takes the path
//! that decodes to system memory instead.

/// One filter of the chain.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Filter {
    text: String,
    /// It reads pictures in system memory only.
    software: bool,
}

/// The filters of one source, in the order they run.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FilterChain(Vec<Filter>);

impl FilterChain {
    /// An empty chain.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// `AddFilter`: at the end, a filter an engine may rename (`scale=`,
    /// `transpose=`).
    pub fn add(&mut self, filter: impl Into<String>) {
        self.0.push(Filter { text: filter.into(), software: false });
    }

    /// At the end, a filter that needs pictures in system memory.
    pub fn add_software(&mut self, filter: impl Into<String>) {
        self.0.push(Filter { text: filter.into(), software: true });
    }

    /// `InsertFilter`: in front of the others (an upload or a map).
    pub fn insert_first(&mut self, filter: impl Into<String>) {
        self.0.insert(0, Filter { text: filter.into(), software: false });
    }

    /// `HasFilters`: whether a filter starts with one of `prefixes`.
    #[must_use]
    pub fn has_prefix(&self, prefixes: &[&str]) -> bool {
        self.0.iter().any(|f| prefixes.iter().any(|p| f.text.starts_with(p)))
    }

    /// Whether a filter needs pictures in system memory.
    #[must_use]
    pub fn has_software(&self) -> bool {
        self.0.iter().any(|f| f.software)
    }

    /// Rewrites the filters that start with `prefix` with `rename`, which gets
    /// the whole filter and answers the new one. A software filter is left as
    /// it is.
    pub fn rename(&mut self, prefix: &str, rename: impl Fn(&str) -> String) {
        for filter in self.0.iter_mut().filter(|f| !f.software && f.text.starts_with(prefix)) {
            filter.text = rename(&filter.text);
        }
    }

    /// Like [`rename`](Self::rename) for the first filter that matches only;
    /// whether there was one.
    pub fn rename_first(&mut self, prefix: &str, rename: impl Fn(&str) -> String) -> bool {
        let found = self.0.iter_mut().find(|f| !f.software && f.text.starts_with(prefix));
        found.map(|filter| filter.text = rename(&filter.text)).is_some()
    }

    /// Whether there is no filter.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// The `-vf` value: the filters joined with commas.
    #[must_use]
    pub fn join(&self) -> String {
        self.0.iter().map(|f| f.text.as_str()).collect::<Vec<_>>().join(",")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The operations `internal/ffmpeg/hardware/hardware.go` uses on `Args`.
    #[test]
    fn go2rtcs_operations_on_the_chain() {
        let mut chain = FilterChain::new();
        assert!(chain.is_empty());
        assert_eq!(chain.join(), "");
        chain.add("scale=1280:720");
        chain.add("transpose=1,transpose=1");
        chain.insert_first("format=vaapi|nv12,hwupload");
        assert_eq!(chain.join(), "format=vaapi|nv12,hwupload,scale=1280:720,transpose=1,transpose=1");
        assert!(chain.has_prefix(&["scale="]));
        assert!(chain.has_prefix(&["drawtext=", "transpose="]));
        assert!(!chain.has_prefix(&["drawtext="]));
        // The prefix is the start of a filter, not a word inside one.
        assert!(!chain.has_prefix(&["nv12"]));
    }

    #[test]
    fn rename_leaves_a_software_filter_alone() {
        let mut chain = FilterChain::new();
        chain.add("scale=640:-1");
        chain.add_software("scale=iw/2:-1");
        chain.rename("scale=", |f| format!("scale_cuda={}", &f["scale=".len()..]));
        assert_eq!(chain.join(), "scale_cuda=640:-1,scale=iw/2:-1");
        assert!(chain.has_software());
    }
}
