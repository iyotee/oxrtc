//! What the configuration file lets an `ffmpeg:` source touch (F16 FFIN3):
//! files under some roots, the machine's cameras and microphones, the screen,
//! and listening sockets. All four are off until the file says otherwise, and
//! none can be changed through the API (`ffmpeg:` is file only): the same
//! check answers a source from the file and one from `PUT /api/streams`, so no
//! "where did this source come from" is carried about.

use std::path::PathBuf;

use crate::paths::{PathError, ReadFile, check_file};

/// The access policy of `ffmpeg:` sources (`ffmpeg.allow_*`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AccessPolicy {
    /// `ffmpeg.allow_files`: the absolute directories and files that may be
    /// read; none is no file input.
    pub files: Vec<PathBuf>,
    /// `ffmpeg.allow_devices`: cameras and microphones.
    pub devices: bool,
    /// `ffmpeg.allow_screen`: the screen.
    pub screen: bool,
    /// `ffmpeg.allow_listen`: inputs that open a listening socket.
    pub listen: bool,
}

impl AccessPolicy {
    /// `text` as a file of the roots, ready to hand to FFmpeg.
    ///
    /// Reaches the file system: call it from a thread that may block.
    ///
    /// # Errors
    ///
    /// Why the path is refused ([`PathError`] names `ffmpeg.allow_files`).
    pub fn file(&self, text: &str) -> Result<ReadFile, PathError> {
        check_file(text, &self.files)
    }
}
