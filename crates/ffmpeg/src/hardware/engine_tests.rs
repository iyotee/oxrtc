use super::*;

const PLATFORMS: [Platform; 4] = [Platform::Windows, Platform::LinuxX86, Platform::LinuxArm, Platform::MacOs];

fn rows(platform: Platform) -> Vec<(Engine, Codec)> {
    platform.probes().iter().map(|probe| (probe.engine, probe.codec)).collect()
}

#[test]
fn names_read_back_as_written() {
    for engine in Engine::ALL {
        assert_eq!(Engine::parse(engine.name()), Some(engine));
        assert_eq!(engine.to_string(), engine.name());
    }
    for codec in Codec::ALL {
        assert_eq!(Codec::parse(codec.name()), Some(codec));
    }
    // go2rtc's seven names, as its README and hardware.go write them.
    let seven = ["software", "vaapi", "v4l2m2m", "cuda", "dxva2", "videotoolbox", "rkmpp"];
    assert!(seven.iter().all(|name| Engine::parse(name).is_some()));
    for wrong in ["", "CUDA", "nvenc", "cuda ", "vaapi,cuda", "h264", "hevc"] {
        assert_eq!(Engine::parse(wrong), None, "{wrong:?}");
    }
    assert_eq!(Codec::parse("hevc"), None);
    assert_eq!(Codec::parse("h265"), Some(Codec::H265));
}

/// go2rtc 1.9.15's rows come first and in its order; oxrtc's follow.
#[test]
fn go2rtcs_rows_come_first_in_its_order() {
    use Codec::{H264, H265, Mjpeg};
    use Engine::{Cuda, Dxva2, Rkmpp, V4l2m2m, Vaapi, VideoToolbox};
    let first = |platform: Platform, expected: &[(Engine, Codec)]| {
        assert_eq!(rows(platform).get(..expected.len()), Some(expected), "{platform:?}");
    };
    first(Platform::Windows, &[(Dxva2, H264), (Dxva2, H265), (Dxva2, Mjpeg), (Cuda, H264), (Cuda, H265)]);
    first(Platform::LinuxX86, &[(Vaapi, H264), (Vaapi, H265), (Vaapi, Mjpeg), (Cuda, H264), (Cuda, H265)]);
    first(Platform::LinuxArm, &[(V4l2m2m, H264), (V4l2m2m, H265), (Rkmpp, H264), (Rkmpp, H265), (Rkmpp, Mjpeg)]);
    first(Platform::MacOs, &[(VideoToolbox, H264), (VideoToolbox, H265)]);
}

/// The lines go2rtc 1.9.15 runs, word for word (its `Probe*` constants).
#[test]
fn go2rtcs_lines_are_kept_word_for_word() {
    let line = |platform: Platform, engine: Engine, codec: Codec| {
        platform.probes().iter().find(|p| p.engine == engine && p.codec == codec).map(|p| p.line)
    };
    let (w, l, a, m) = (Platform::Windows, Platform::LinuxX86, Platform::LinuxArm, Platform::MacOs);
    assert_eq!(
        line(w, Engine::Dxva2, Codec::H264),
        Some("-init_hw_device dxva2 -f lavfi -i testsrc2 -t 1 -c h264_qsv -f null -")
    );
    assert_eq!(
        line(w, Engine::Cuda, Codec::H265),
        Some("-init_hw_device cuda -f lavfi -i testsrc2 -t 1 -c hevc_nvenc -f null -")
    );
    assert_eq!(
        line(l, Engine::Vaapi, Codec::Mjpeg),
        Some("-init_hw_device vaapi -f lavfi -i testsrc2 -t 1 -vf format=nv12,hwupload -c mjpeg_vaapi -f null -")
    );
    assert_eq!(
        line(l, Engine::Cuda, Codec::H264),
        Some("-init_hw_device cuda -f lavfi -i testsrc2 -t 1 -c h264_nvenc -f null -")
    );
    assert_eq!(line(a, Engine::V4l2m2m, Codec::H264), Some("-f lavfi -i testsrc2 -t 1 -c h264_v4l2m2m -f null -"));
    assert_eq!(line(a, Engine::Rkmpp, Codec::Mjpeg), Some("-f lavfi -i testsrc2 -t 1 -c mjpeg_rkmpp -f null -"));
    assert_eq!(
        line(m, Engine::VideoToolbox, Codec::H265),
        Some("-f lavfi -i testsrc2=size=svga -t 1 -c hevc_videotoolbox -f null -")
    );
}

#[test]
fn a_line_names_its_encoder_and_ends_in_the_null_muxer() {
    for platform in PLATFORMS {
        let mut seen = std::collections::BTreeSet::new();
        for probe in platform.probes() {
            assert!(seen.insert((probe.engine, probe.codec)), "{platform:?}: {probe:?} twice");
            assert_ne!(probe.engine, Engine::Software, "software is never probed");
            assert!(probe.line.contains(&format!(" -c {} ", probe.encoder)), "{probe:?}");
            assert!(probe.line.ends_with(" -f null -"), "{probe:?}");
            assert!(!probe.line.contains("  "), "an empty argument: {probe:?}");
            let args = probe.args();
            assert_eq!(args.get(..4), Some(&["-hide_banner", "-nostdin", "-v", "error"].map(String::from)[..]));
            assert!(args.iter().all(|arg| !arg.is_empty()), "{probe:?}");
        }
    }
}

/// An engine `#hardware` may choose has a probe for at least one codec, and
/// the order names no engine twice.
#[test]
fn the_auto_order_names_engines_that_are_probed() {
    for platform in PLATFORMS {
        let order = platform.auto_order();
        let probed: Vec<Engine> = platform.probes().iter().map(|p| p.engine).collect();
        for engine in order {
            assert!(probed.contains(engine), "{platform:?}: {engine} is in the order and not probed");
        }
        for engine in &probed {
            assert!(order.contains(engine), "{platform:?}: {engine} is probed and never chosen");
        }
        let unique: std::collections::BTreeSet<_> = order.iter().collect();
        assert_eq!(unique.len(), order.len(), "{platform:?}");
    }
    assert!(Platform::Other.probes().is_empty() && Platform::Other.auto_order().is_empty());
}

/// go2rtc's order, which oxrtc keeps for its own engines to follow.
#[test]
fn the_auto_order_is_go2rtcs() {
    assert_eq!(&Platform::Windows.auto_order()[..2], [Engine::Cuda, Engine::Dxva2]);
    assert_eq!(&Platform::LinuxX86.auto_order()[..2], [Engine::Cuda, Engine::Vaapi]);
    assert_eq!(Platform::LinuxArm.auto_order(), [Engine::V4l2m2m, Engine::Rkmpp]);
    assert_eq!(Platform::MacOs.auto_order(), [Engine::VideoToolbox]);
}

#[test]
fn this_machine_is_one_of_the_platforms() {
    let here = Platform::current();
    if cfg!(windows) {
        assert_eq!(here, Platform::Windows);
    } else if cfg!(target_os = "linux") {
        assert!(matches!(here, Platform::LinuxX86 | Platform::LinuxArm));
    }
}
