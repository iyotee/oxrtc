//! What a confined FFmpeg needs to open an engine's device (Linux only:
//! nothing else confines). Without it `oxrtc-exec`'s Landlock rules refuse
//! `/dev/dri`, `/dev/nvidia*` and `/dev/video*`, and every engine fails on
//! Linux, in the probe as in a source (go2rtc confines nothing).
//!
//! Only a probe of an engine and a source that runs on one get these; every
//! other FFmpeg keeps the sandbox it had. A path that does not exist is
//! skipped by the wrapper, and the kernel's own permissions still apply (the
//! `video` and `render` groups).

use std::path::{Path, PathBuf};

use super::Engine;

/// Paths added to one FFmpeg's sandbox.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Access {
    /// Read and execute beneath.
    pub(crate) read: Vec<PathBuf>,
    /// Directories whose entries may be listed, nothing in them opened.
    pub(crate) list: Vec<PathBuf>,
    /// Device nodes, or directories of them, opened, written and `ioctl`ed.
    pub(crate) devices: Vec<PathBuf>,
}

/// What `engine` needs on this machine.
pub(crate) fn of(engine: Engine) -> Access {
    of_in(engine, Path::new("/dev"))
}

/// [`of`] with the device nodes looked for in `dev`.
pub(crate) fn of_in(engine: Engine, dev: &Path) -> Access {
    // The driver libraries of each engine ask the kernel about the GPU here.
    const SYS: &str = "/sys";
    let under = |names: &[&str]| -> Vec<PathBuf> { names.iter().map(|name| dev.join(name)).collect() };
    match engine {
        Engine::Software | Engine::VideoToolbox | Engine::Mf => Access::default(),
        // `/dev/dxg` is the GPU of a Windows Subsystem for Linux.
        Engine::Cuda => Access {
            read: [SYS, "/proc/driver/nvidia", "/proc/modules", "/proc/devices", "/etc/nvidia"]
                .map(PathBuf::from)
                .into(),
            list: Vec::new(),
            devices: [under(&["dxg"]), starting(dev, "nvidia")].concat(),
        },
        Engine::Vaapi | Engine::Qsv | Engine::Dxva2 | Engine::Amf => {
            Access { read: vec![SYS.into()], list: Vec::new(), devices: under(&["dri", "dxg"]) }
        }
        // FFmpeg finds the encoder by listing `/dev` for `video*`.
        Engine::V4l2m2m => Access {
            read: vec![SYS.into()],
            list: vec![dev.to_owned()],
            devices: [starting(dev, "video"), starting(dev, "media")].concat(),
        },
        Engine::Rkmpp => Access {
            read: [SYS, "/proc/device-tree"].map(PathBuf::from).into(),
            list: vec![dev.to_owned()],
            devices: [under(&["dri", "dma_heap", "mpp_service", "rga", "vpu_service"]), starting(dev, "video")]
                .concat(),
        },
    }
}

/// The entries of `dir` whose name starts with `prefix`, in order.
fn starting(dir: &Path, prefix: &str) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut found: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .filter(|entry| entry.file_name().to_str().is_some_and(|name| name.starts_with(prefix)))
        .map(|entry| entry.path())
        .collect();
    found.sort();
    found
}

#[cfg(test)]
#[path = "access_tests.rs"]
mod tests;
