//! The names a rotation moves, as a pure function (F22LG3).
//!
//! Index 0 is the live file (`oxrtc.log`), index `n` the rotated one
//! (`oxrtc.log.n`, logrotate's names), `.1` the newest. A rotation shifts the
//! files up by one and the oldest beyond `keep` is removed. The plan is
//! computed from what exists, so a rotation that was cut short (a rename a
//! reader refused on Windows) leaves a gap that the next one fills instead of
//! deleting a file that the limit does not yet condemn.

use std::collections::BTreeSet;
use std::ffi::OsString;
use std::path::{Path, PathBuf};

/// Most rotated files a configuration may keep.
pub const MAX_KEEP: u32 = 100;

/// One filesystem operation of a rotation, on file indices.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// Delete the file (the oldest, beyond the limit; index 0 when nothing is kept).
    Remove(u32),
    /// Rename `from` to `to`; the target is free when the step runs.
    Rename {
        /// The file's index now.
        from: u32,
        /// The index it takes.
        to: u32,
    },
}

/// The path of file `index` of the log at `base`.
pub fn name(base: &Path, index: u32) -> PathBuf {
    if index == 0 {
        return base.to_owned();
    }
    let mut text: OsString = base.as_os_str().to_owned();
    text.push(format!(".{index}"));
    PathBuf::from(text)
}

/// The steps that make room for a new live file, given the rotated indices
/// that exist (`1..=keep`; index 0 is always there).
///
/// With a gap at `g` (the first missing index) only files below it move up;
/// with none, the oldest goes first. Every `Rename` finds its target free.
pub fn plan(present: &BTreeSet<u32>, keep: u32) -> Vec<Step> {
    if keep == 0 {
        return vec![Step::Remove(0)];
    }
    let gap = (1..=keep).find(|index| !present.contains(index));
    let mut steps = Vec::new();
    let top = match gap {
        Some(gap) => gap,
        None => {
            steps.push(Step::Remove(keep));
            keep
        }
    };
    steps.extend((0..top).rev().map(|from| Step::Rename { from, to: from + 1 }));
    steps
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    fn set(items: &[u32]) -> BTreeSet<u32> {
        items.iter().copied().collect()
    }

    #[test]
    fn the_names_are_logrotates() {
        let base = Path::new("/var/log/oxrtc.log");
        assert_eq!(name(base, 0), base);
        assert_eq!(name(base, 3), Path::new("/var/log/oxrtc.log.3"));
    }

    #[test]
    fn a_first_rotation_only_renames_the_live_file() {
        assert_eq!(plan(&set(&[]), 7), [Step::Rename { from: 0, to: 1 }]);
    }

    #[test]
    fn a_full_set_loses_its_oldest_and_shifts_the_rest() {
        let steps = plan(&set(&[1, 2, 3]), 3);
        assert_eq!(
            steps,
            [
                Step::Remove(3),
                Step::Rename { from: 2, to: 3 },
                Step::Rename { from: 1, to: 2 },
                Step::Rename { from: 0, to: 1 }
            ]
        );
    }

    #[test]
    fn a_gap_is_filled_before_anything_is_deleted() {
        // `.2` is missing (an earlier rotation was cut short): `.3` stays.
        assert_eq!(plan(&set(&[1, 3]), 3), [Step::Rename { from: 1, to: 2 }, Step::Rename { from: 0, to: 1 }]);
    }

    #[test]
    fn nothing_kept_removes_the_live_file() {
        assert_eq!(plan(&set(&[]), 0), [Step::Remove(0)]);
    }

    /// A directory model: the content (the rotation's number) of each index.
    fn apply(files: &mut std::collections::BTreeMap<u32, u32>, steps: &[Step]) {
        for step in steps {
            match *step {
                Step::Remove(index) => {
                    files.remove(&index);
                }
                Step::Rename { from, to } => {
                    assert!(!files.contains_key(&to), "a rename onto an existing name: {steps:?} {files:?}");
                    if let Some(content) = files.remove(&from) {
                        files.insert(to, content);
                    }
                }
            }
        }
    }

    proptest! {
        /// Any number of rotations keeps exactly `min(n, keep)` rotated files,
        /// contiguous from `.1`, newest first, and never renames onto a name.
        #[test]
        fn any_sequence_of_rotations_keeps_exactly_keep_files_in_order(keep in 0u32..=12, rotations in 0u32..60) {
            let mut files = std::collections::BTreeMap::new();
            for round in 1..=rotations {
                files.insert(0, round);
                let present: BTreeSet<u32> = files.keys().copied().filter(|i| *i > 0).collect();
                apply(&mut files, &plan(&present, keep));
                // The live file now is a new, empty one.
                files.remove(&0);
            }
            let kept = rotations.min(keep);
            let want: Vec<(u32, u32)> = (1..=kept).map(|i| (i, rotations + 1 - i)).collect();
            let got: Vec<(u32, u32)> = files.into_iter().collect();
            prop_assert_eq!(got, want);
        }

        /// With any gaps, a plan never deletes a file that is not the one
        /// beyond the limit and never renames onto an existing name.
        #[test]
        fn a_plan_over_any_present_set_never_collides(keep in 1u32..=12, mask in 0u32..4096) {
            let present: BTreeSet<u32> = (1..=keep).filter(|i| mask & (1 << (i - 1)) != 0).collect();
            let mut files: std::collections::BTreeMap<u32, u32> = present.iter().map(|i| (*i, *i)).collect();
            files.insert(0, 0);
            let before = files.len();
            apply(&mut files, &plan(&present, keep));
            let full = present.len() == keep as usize;
            prop_assert_eq!(files.len(), if full { before - 1 } else { before });
            prop_assert!(files.keys().all(|i| *i <= keep));
        }
    }
}
