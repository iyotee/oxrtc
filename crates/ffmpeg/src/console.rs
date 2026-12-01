//! Which console an FFmpeg is started with on Windows (W4, D36).
//!
//! FFmpeg is a console program. Started with `CREATE_NO_WINDOW` it is given a
//! console of its own with no window, and each such console is a `conhost.exe`
//! of about 7 MiB beside it: eight transcodes were eight hosts, 56 MiB of the
//! process tree that go2rtc's tree does not have (its FFmpegs share go2rtc's
//! console). Started with `DETACHED_PROCESS` it has no console at all, which
//! it does not need: its input and output are pipes and sockets, its error
//! output a pipe.
//!
//! A launcher is the exception. Chocolatey's `ffmpeg.exe` shim (what a bare
//! `ffmpeg` resolves to on such a machine) and Scoop's start the real FFmpeg
//! as their own child; detached, the launcher has no console to hand down and
//! the system opens a new one, window included, for every run. So a binary is
//! detached only when its path says it is FFmpeg itself: absolute, and not in
//! a launcher's directory. A bare name (`ffmpeg`, the default) is looked up
//! in FFmpeg's `PATH` first, where the process start looks first too
//! ([`program`]): found there and not a launcher, that file is started,
//! detached; anything else keeps its hidden console. The console's host costs
//! each start about 20 ms besides its memory (D60: a still of 720p H.264 in
//! 90 ms with it, 67 ms without, go2rtc's FFmpeg 68 ms).

use std::path::{Path, PathBuf};

/// `CREATE_NO_WINDOW`: a console of its own, with no window.
pub(crate) const CREATE_NO_WINDOW: u32 = 0x0800_0000;
/// `DETACHED_PROCESS`: no console.
pub(crate) const DETACHED_PROCESS: u32 = 0x0000_0008;

/// The process creation flags for `bin`.
pub(crate) fn creation_flags(bin: &Path) -> u32 {
    if bin.is_absolute() && !is_launcher(bin) { DETACHED_PROCESS } else { CREATE_NO_WINDOW }
}

/// The program to start for `bin`, and its creation flags. A bare name is
/// looked up in `path` (FFmpeg's `PATH`, which the process start searches
/// first when it is set, as it always is here), with `.exe` when it has no
/// extension: the first file found is started by its path, detached unless
/// it is a launcher. Not found there (the system may still find it in its own
/// directories), a launcher, or a path of any other form: `bin` itself, with
/// the flags of [`creation_flags`].
pub(crate) fn program(bin: &Path, path: Option<&str>) -> (PathBuf, u32) {
    let bare = bin.is_relative() && bin.components().count() == 1;
    let found = bare.then(|| found_in(bin, path?)).flatten();
    match found {
        Some(found) if !is_launcher(&found) => (found, DETACHED_PROCESS),
        _ => (bin.to_owned(), creation_flags(bin)),
    }
}

/// The first file named `bin` (with `.exe` when it has no extension) in the
/// directories of `path`, absolute ones only.
fn found_in(bin: &Path, path: &str) -> Option<PathBuf> {
    let name = if bin.extension().is_some() { bin.to_owned() } else { bin.with_extension("exe") };
    path.split(';')
        .map(|dir| Path::new(dir.trim().trim_matches('"')))
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join(&name))
        .find(|candidate| candidate.is_file())
}

/// Whether `bin` is a launcher that starts the real program as its child:
/// in Chocolatey's `chocolatey\bin`, or with Scoop's `<name>.shim` beside it.
fn is_launcher(bin: &Path) -> bool {
    let named = |path: Option<&Path>, name: &str| {
        path.and_then(Path::file_name).is_some_and(|n| n.to_string_lossy().eq_ignore_ascii_case(name))
    };
    let dir = bin.parent();
    if named(dir, "bin") && named(dir.and_then(Path::parent), "chocolatey") {
        return true;
    }
    named(dir, "shims") || bin.with_extension("shim").is_file()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_real_binary_by_its_path_is_detached() {
        let real = Path::new("C:/ProgramData/chocolatey/lib/ffmpeg/tools/ffmpeg/bin/ffmpeg.exe");
        assert_eq!(creation_flags(real), DETACHED_PROCESS);
    }

    #[test]
    fn a_launcher_or_a_bare_name_keeps_a_hidden_console() {
        for launcher in [
            "C:/ProgramData/chocolatey/bin/ffmpeg.exe",
            "C:/ProgramData/Chocolatey/BIN/ffmpeg.exe",
            "C:/Users/someone/scoop/shims/ffmpeg.exe",
        ] {
            assert_eq!(creation_flags(Path::new(launcher)), CREATE_NO_WINDOW, "{launcher}");
        }
        assert_eq!(creation_flags(Path::new("ffmpeg")), CREATE_NO_WINDOW);
        assert_eq!(creation_flags(Path::new("tools/ffmpeg.exe")), CREATE_NO_WINDOW);
    }

    /// The processes whose parent is `pid`, by name, as the system lists them.
    fn children_of(pid: u32) -> Vec<String> {
        let filter = format!("Get-CimInstance Win32_Process -Filter 'ParentProcessId={pid}' | ForEach-Object Name");
        let out = std::process::Command::new("powershell")
            .args(["-NoProfile", "-NonInteractive", "-Command", &filter])
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stdout)
            .lines()
            .map(|l| l.trim().to_ascii_lowercase())
            .filter(|l| !l.is_empty())
            .collect()
    }

    /// On the real path: FFmpeg started as a transcode is, with nothing beside
    /// it. With `CREATE_NO_WINDOW` it had a `conhost.exe` child.
    #[tokio::test]
    async fn ffmpeg_runs_with_no_console_host_beside_it() {
        let default = "C:/ProgramData/chocolatey/lib/ffmpeg/tools/ffmpeg/bin/ffmpeg.exe";
        let bin = std::path::PathBuf::from(std::env::var("OXRTC_FFMPEG").unwrap_or_else(|_| default.to_owned()));
        if !bin.is_file() {
            crate::skip(&format!("{} not found (set OXRTC_FFMPEG)", bin.display()));
            return;
        }
        let bin = std::path::absolute(&bin).unwrap();
        // By its path, and by its bare name found in FFmpeg's PATH (D60: it
        // had a console host then).
        let dir = bin.parent().unwrap().display().to_string();
        let name = PathBuf::from(bin.file_stem().unwrap());
        let inherited = std::env::var("PATH").unwrap_or_default();
        for (bin, path) in [(bin.clone(), inherited), (name, dir)] {
            no_console_host(bin, path).await;
        }
    }

    async fn no_console_host(bin: PathBuf, path: String) {
        use std::process::Stdio;
        let args: Vec<String> = [
            "-hide_banner",
            "-v",
            "error",
            "-re",
            "-f",
            "lavfi",
            "-i",
            "nullsrc=s=16x16:r=5",
            "-t",
            "20",
            "-f",
            "null",
            "-",
        ]
        .map(String::from)
        .to_vec();
        let config = crate::FfmpegConfig { bin: bin.clone(), ..crate::FfmpegConfig::default() };
        let launch = crate::process::Launch::new(&config);
        let vars =
            std::env::vars().filter(|(key, _)| !key.eq_ignore_ascii_case("PATH")).chain([("PATH".to_owned(), path)]);
        let command = crate::process::command_with(&launch, &args, Stdio::null(), Stdio::null(), vars);
        let mut process = crate::process::spawn(command, &bin).await.unwrap();
        let pid = process.child.id().unwrap();
        // The host, when there is one, is started with the process.
        tokio::time::sleep(std::time::Duration::from_secs(2)).await;
        let children = children_of(pid);
        process.kill();
        assert!(!children.iter().any(|name| name == "conhost.exe"), "{}: a console host: {children:?}", bin.display());
    }

    #[test]
    fn a_bare_name_found_first_in_the_path_is_started_by_its_path_with_no_console() {
        let root = std::env::temp_dir().join(format!("oxrtc-console-path-{}", std::process::id()));
        let (first, second, shims, empty) = (root.join("a"), root.join("b"), root.join("shims"), root.join("e"));
        for dir in [&first, &second, &shims, &empty] {
            std::fs::create_dir_all(dir).unwrap();
        }
        std::fs::write(second.join("ffmpeg.exe"), b"").unwrap();
        std::fs::write(first.join("ffmpeg.exe"), b"").unwrap();
        std::fs::write(shims.join("ffmpeg.exe"), b"").unwrap();
        let path = |dirs: &[&Path]| dirs.iter().map(|d| d.display().to_string()).collect::<Vec<_>>().join(";");
        let bare = Path::new("ffmpeg");
        // The first directory that has it, quoted or not; an empty or relative entry skipped.
        let quoted = format!(";relative;\"{}\";{}", empty.display(), path(&[&first, &second]));
        assert_eq!(program(bare, Some(&quoted)), (first.join("ffmpeg.exe"), DETACHED_PROCESS));
        assert_eq!(
            program(Path::new("ffmpeg.exe"), Some(&path(&[&second]))),
            (second.join("ffmpeg.exe"), DETACHED_PROCESS)
        );
        // A launcher first (Scoop's shims): as before, by its name, with a hidden console.
        assert_eq!(program(bare, Some(&path(&[&shims, &first]))), (bare.to_owned(), CREATE_NO_WINDOW));
        // Not in the PATH, or no PATH: the name, as before.
        assert_eq!(program(bare, Some(&path(&[&empty]))), (bare.to_owned(), CREATE_NO_WINDOW));
        assert_eq!(program(bare, None), (bare.to_owned(), CREATE_NO_WINDOW));
        // A path of any other form is not looked up.
        let relative = Path::new("tools/ffmpeg.exe");
        assert_eq!(program(relative, Some(&path(&[&first]))), (relative.to_owned(), CREATE_NO_WINDOW));
        let absolute = second.join("ffmpeg.exe");
        assert_eq!(program(&absolute, Some(&path(&[&first]))), (absolute.clone(), DETACHED_PROCESS));
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn a_shim_file_beside_the_binary_marks_a_launcher() {
        let dir = std::env::temp_dir().join(format!("oxrtc-console-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let bin = dir.join("ffmpeg.exe");
        assert_eq!(creation_flags(&bin), DETACHED_PROCESS);
        std::fs::write(dir.join("ffmpeg.shim"), "path = elsewhere").unwrap();
        assert_eq!(creation_flags(&bin), CREATE_NO_WINDOW);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
