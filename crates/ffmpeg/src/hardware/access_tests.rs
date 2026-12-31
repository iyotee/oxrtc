use std::path::PathBuf;

use super::*;
#[cfg(unix)]
use crate::process::{Launch, command};
#[cfg(unix)]
use crate::{Confinement, FfmpegConfig};
#[cfg(unix)]
use std::path::Path;

/// A `/dev` with the nodes of an NVIDIA card, a webcam and a render node.
fn dev(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("oxrtc-hw-dev-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    for node in ["nvidia0", "nvidiactl", "nvidia-uvm", "video11", "media0", "sda", "null"] {
        std::fs::write(dir.join(node), b"").unwrap();
    }
    dir
}

fn names(paths: &[PathBuf]) -> Vec<String> {
    paths.iter().map(|p| p.file_name().unwrap().to_string_lossy().into_owned()).collect()
}

#[test]
fn each_engine_gets_its_own_nodes_and_no_others() {
    let dev = dev("nodes");
    let of = |engine| of_in(engine, &dev);
    assert_eq!(names(&of(Engine::Cuda).devices), ["dxg", "nvidia-uvm", "nvidia0", "nvidiactl"]);
    for engine in [Engine::Vaapi, Engine::Qsv, Engine::Amf, Engine::Dxva2] {
        assert_eq!(names(&of(engine).devices), ["dri", "dxg"], "{engine}");
    }
    assert_eq!(names(&of(Engine::V4l2m2m).devices), ["video11", "media0"]);
    assert_eq!(of(Engine::V4l2m2m).list, std::slice::from_ref(&dev));
    assert!(names(&of(Engine::Rkmpp).devices).contains(&"mpp_service".to_owned()));
    for engine in Engine::ALL {
        let access = of(engine);
        assert!(!names(&access.devices).iter().any(|n| n == "sda" || n == "null"), "{engine}");
        assert!(!access.read.contains(&dev), "{engine}: listing /dev, never reading what is in it");
    }
    assert_eq!(of(Engine::Software), Access::default());
    let _ = std::fs::remove_dir_all(dev);
}

/// The wrapper's command line of a launch.
#[cfg(unix)]
fn argv(launch: &Launch) -> Vec<String> {
    let command = command(launch, &[], std::process::Stdio::null(), std::process::Stdio::null());
    command.as_std().get_args().map(|a| a.to_string_lossy().into_owned()).collect()
}

/// Unix only: the wrapper is given absolute paths, and `/dev` is none on Windows.
#[cfg(unix)]
#[test]
fn a_confined_launch_for_an_engine_opens_its_device_and_a_plain_one_does_not() {
    let confine = Some(Confinement::new(PathBuf::from("/opt/oxrtc-exec")));
    let config = FfmpegConfig { confine, ..FfmpegConfig::default() };
    let launch = Launch::new(&config);
    let option =
        |argv: &[String], name: &str, value: &Path| argv.windows(2).any(|w| w[0] == name && Path::new(&w[1]) == value);
    let cuda = argv(&launch.for_engine(Engine::Cuda));
    assert!(option(&cuda, "--device", Path::new("/dev/dxg")), "{cuda:?}");
    assert!(option(&cuda, "--read", Path::new("/sys")), "{cuda:?}");
    let v4l2 = argv(&launch.for_engine(Engine::V4l2m2m));
    assert!(option(&v4l2, "--list", Path::new("/dev")), "{v4l2:?}");
    for plain in [argv(&launch), argv(&launch.for_engine(Engine::Software))] {
        assert!(!plain.iter().any(|a| a == "--device" || a == "--list" || a == "/sys"), "{plain:?}");
    }
}
