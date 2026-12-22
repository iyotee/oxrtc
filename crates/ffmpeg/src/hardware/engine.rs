//! The engines FFmpeg can encode with and the probe line of each, per
//! platform (FFHW1, D-hardware).
//!
//! go2rtc 1.9.15 names seven engines and decides which exist by running one
//! real second of encoding per engine and codec
//! (`internal/ffmpeg/hardware/hardware_{windows,unix,darwin}.go`); its lines
//! are kept here word for word. oxrtc adds three engines go2rtc has no row for
//! but a build of FFmpeg 8 carries: `qsv` (Intel's oneVPL, on Windows and on
//! Linux), `amf` (AMD, Windows) and `mf` (Media Foundation, Windows).

use std::fmt;

/// A way of encoding video.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Engine {
    /// The CPU: `libx264`, `libx265`, `mjpeg`. Never probed, always there.
    Software,
    /// VA-API: Intel and AMD on Linux.
    Vaapi,
    /// Video4Linux2 memory-to-memory: Raspberry Pi 3 and 4.
    V4l2m2m,
    /// NVENC: NVIDIA on Windows and Linux.
    Cuda,
    /// Windows' DXVA2 with Intel's encoders (go2rtc's name for them).
    Dxva2,
    /// VideoToolbox: macOS.
    VideoToolbox,
    /// Rockchip's MPP.
    Rkmpp,
    /// Intel Quick Sync through oneVPL (oxrtc's, Windows and Linux).
    Qsv,
    /// AMD's AMF (oxrtc's, Windows).
    Amf,
    /// Windows Media Foundation (oxrtc's).
    Mf,
}

impl Engine {
    /// Every engine, go2rtc's seven first.
    pub const ALL: [Engine; 10] = [
        Engine::Software,
        Engine::Vaapi,
        Engine::V4l2m2m,
        Engine::Cuda,
        Engine::Dxva2,
        Engine::VideoToolbox,
        Engine::Rkmpp,
        Engine::Qsv,
        Engine::Amf,
        Engine::Mf,
    ];

    /// The name a source writes (`#hardware=cuda`), go2rtc's for its seven.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Engine::Software => "software",
            Engine::Vaapi => "vaapi",
            Engine::V4l2m2m => "v4l2m2m",
            Engine::Cuda => "cuda",
            Engine::Dxva2 => "dxva2",
            Engine::VideoToolbox => "videotoolbox",
            Engine::Rkmpp => "rkmpp",
            Engine::Qsv => "qsv",
            Engine::Amf => "amf",
            Engine::Mf => "mf",
        }
    }

    /// The engine of a name, as written (lower case, as go2rtc reads it).
    #[must_use]
    pub fn parse(name: &str) -> Option<Engine> {
        Engine::ALL.into_iter().find(|engine| engine.name() == name)
    }
}

impl fmt::Display for Engine {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// A video codec an engine encodes: the three go2rtc's `#video=` can ask of
/// hardware.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Codec {
    /// `#video=h264`.
    H264,
    /// `#video=h265`.
    H265,
    /// `#video=mjpeg`.
    Mjpeg,
}

impl Codec {
    /// Every codec.
    pub const ALL: [Codec; 3] = [Codec::H264, Codec::H265, Codec::Mjpeg];

    /// The name a source writes (`#video=h265`).
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Codec::H264 => "h264",
            Codec::H265 => "h265",
            Codec::Mjpeg => "mjpeg",
        }
    }

    /// The codec of a `#video=` name.
    #[must_use]
    pub fn parse(name: &str) -> Option<Codec> {
        Codec::ALL.into_iter().find(|codec| codec.name() == name)
    }
}

impl fmt::Display for Codec {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// The kind of machine the probe lines are chosen for: go2rtc's build tags.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Platform {
    /// Windows.
    Windows,
    /// Linux and the other Unix systems that are not macOS or a BSD, on
    /// x86-64 and anything that is not ARM.
    LinuxX86,
    /// The same on 32 and 64-bit ARM (go2rtc tests `GOARCH` for both).
    LinuxArm,
    /// macOS.
    MacOs,
    /// A BSD or anything else: no probe (the plan leaves the BSDs out).
    Other,
}

impl Platform {
    /// The machine oxrtc runs on.
    #[must_use]
    pub const fn current() -> Platform {
        if cfg!(windows) {
            Platform::Windows
        } else if cfg!(target_os = "macos") {
            Platform::MacOs
        } else if cfg!(target_os = "linux") {
            if cfg!(any(target_arch = "arm", target_arch = "aarch64")) {
                Platform::LinuxArm
            } else {
                Platform::LinuxX86
            }
        } else {
            Platform::Other
        }
    }

    /// The engines `#hardware` with no value tries, in order, for a codec of
    /// this platform: go2rtc's order (Windows: cuda then dxva2; Linux: cuda
    /// then vaapi; ARM: v4l2m2m then rkmpp; macOS: videotoolbox), then
    /// oxrtc's own.
    #[must_use]
    pub const fn auto_order(self) -> &'static [Engine] {
        match self {
            Platform::Windows => &[Engine::Cuda, Engine::Dxva2, Engine::Qsv, Engine::Amf, Engine::Mf],
            Platform::LinuxX86 => &[Engine::Cuda, Engine::Vaapi, Engine::Qsv],
            Platform::LinuxArm => &[Engine::V4l2m2m, Engine::Rkmpp],
            Platform::MacOs => &[Engine::VideoToolbox],
            Platform::Other => &[],
        }
    }

    /// The probes of this platform, in go2rtc's order (its own rows first,
    /// oxrtc's after).
    #[must_use]
    pub const fn probes(self) -> &'static [Probe] {
        match self {
            Platform::Windows => &WINDOWS,
            Platform::LinuxX86 => &LINUX_X86,
            Platform::LinuxArm => &LINUX_ARM,
            Platform::MacOs => &MACOS,
            Platform::Other => &[],
        }
    }
}

/// One probe: an engine and a codec, the encoder FFmpeg names it by, and
/// FFmpeg's arguments for one second of encoding to the null muxer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Probe {
    /// The engine under test.
    pub engine: Engine,
    /// The codec under test.
    pub codec: Codec,
    /// The encoder's name in `ffmpeg -encoders` (`h264_nvenc`).
    pub encoder: &'static str,
    /// The arguments, split on spaces: go2rtc's constant for its rows.
    pub line: &'static str,
}

impl Probe {
    /// The argument vector: FFmpeg's banner, its input prompt and its logging
    /// are turned off (go2rtc leaves them on and discards the output; here the
    /// last error lines are kept, so only errors are printed), then the line.
    #[must_use]
    pub fn args(&self) -> Vec<String> {
        ["-hide_banner", "-nostdin", "-v", "error"].into_iter().chain(self.line.split(' ')).map(str::to_owned).collect()
    }
}

const fn probe(engine: Engine, codec: Codec, encoder: &'static str, line: &'static str) -> Probe {
    Probe { engine, codec, encoder, line }
}

use Codec::{H264, H265, Mjpeg};
use Engine::{Amf, Cuda, Dxva2, Mf, Qsv, Rkmpp, V4l2m2m, Vaapi, VideoToolbox};

// go2rtc: hardware_windows.go, then oxrtc's qsv, amf and mf.
const WINDOWS: [Probe; 12] = [
    probe(Dxva2, H264, "h264_qsv", "-init_hw_device dxva2 -f lavfi -i testsrc2 -t 1 -c h264_qsv -f null -"),
    probe(Dxva2, H265, "hevc_qsv", "-init_hw_device dxva2 -f lavfi -i testsrc2 -t 1 -c hevc_qsv -f null -"),
    probe(Dxva2, Mjpeg, "mjpeg_qsv", "-init_hw_device dxva2 -f lavfi -i testsrc2 -t 1 -c mjpeg_qsv -f null -"),
    probe(Cuda, H264, "h264_nvenc", "-init_hw_device cuda -f lavfi -i testsrc2 -t 1 -c h264_nvenc -f null -"),
    probe(Cuda, H265, "hevc_nvenc", "-init_hw_device cuda -f lavfi -i testsrc2 -t 1 -c hevc_nvenc -f null -"),
    probe(Qsv, H264, "h264_qsv", "-init_hw_device qsv=hw -f lavfi -i testsrc2 -t 1 -c h264_qsv -f null -"),
    probe(Qsv, H265, "hevc_qsv", "-init_hw_device qsv=hw -f lavfi -i testsrc2 -t 1 -c hevc_qsv -f null -"),
    probe(Qsv, Mjpeg, "mjpeg_qsv", "-init_hw_device qsv=hw -f lavfi -i testsrc2 -t 1 -c mjpeg_qsv -f null -"),
    probe(Amf, H264, "h264_amf", "-f lavfi -i testsrc2 -t 1 -c h264_amf -f null -"),
    probe(Amf, H265, "hevc_amf", "-f lavfi -i testsrc2 -t 1 -c hevc_amf -f null -"),
    probe(Mf, H264, "h264_mf", "-f lavfi -i testsrc2 -t 1 -c h264_mf -f null -"),
    probe(Mf, H265, "hevc_mf", "-f lavfi -i testsrc2 -t 1 -c hevc_mf -f null -"),
];

// go2rtc: hardware_unix.go (the non-ARM half), then oxrtc's qsv.
const LINUX_X86: [Probe; 8] = [
    probe(
        Vaapi,
        H264,
        "h264_vaapi",
        "-init_hw_device vaapi -f lavfi -i testsrc2 -t 1 -vf format=nv12,hwupload -c h264_vaapi -f null -",
    ),
    probe(
        Vaapi,
        H265,
        "hevc_vaapi",
        "-init_hw_device vaapi -f lavfi -i testsrc2 -t 1 -vf format=nv12,hwupload -c hevc_vaapi -f null -",
    ),
    probe(
        Vaapi,
        Mjpeg,
        "mjpeg_vaapi",
        "-init_hw_device vaapi -f lavfi -i testsrc2 -t 1 -vf format=nv12,hwupload -c mjpeg_vaapi -f null -",
    ),
    probe(Cuda, H264, "h264_nvenc", "-init_hw_device cuda -f lavfi -i testsrc2 -t 1 -c h264_nvenc -f null -"),
    probe(Cuda, H265, "hevc_nvenc", "-init_hw_device cuda -f lavfi -i testsrc2 -t 1 -c hevc_nvenc -f null -"),
    probe(Qsv, H264, "h264_qsv", "-init_hw_device qsv=hw -f lavfi -i testsrc2 -t 1 -c h264_qsv -f null -"),
    probe(Qsv, H265, "hevc_qsv", "-init_hw_device qsv=hw -f lavfi -i testsrc2 -t 1 -c hevc_qsv -f null -"),
    probe(Qsv, Mjpeg, "mjpeg_qsv", "-init_hw_device qsv=hw -f lavfi -i testsrc2 -t 1 -c mjpeg_qsv -f null -"),
];

// go2rtc: hardware_unix.go (the ARM half).
const LINUX_ARM: [Probe; 5] = [
    probe(V4l2m2m, H264, "h264_v4l2m2m", "-f lavfi -i testsrc2 -t 1 -c h264_v4l2m2m -f null -"),
    probe(V4l2m2m, H265, "hevc_v4l2m2m", "-f lavfi -i testsrc2 -t 1 -c hevc_v4l2m2m -f null -"),
    probe(Rkmpp, H264, "h264_rkmpp", "-f lavfi -i testsrc2 -t 1 -c h264_rkmpp -f null -"),
    probe(Rkmpp, H265, "hevc_rkmpp", "-f lavfi -i testsrc2 -t 1 -c hevc_rkmpp -f null -"),
    probe(Rkmpp, Mjpeg, "mjpeg_rkmpp", "-f lavfi -i testsrc2 -t 1 -c mjpeg_rkmpp -f null -"),
];

// go2rtc: hardware_darwin.go (size=svga: the encoder refuses a small picture).
const MACOS: [Probe; 2] = [
    probe(
        VideoToolbox,
        H264,
        "h264_videotoolbox",
        "-f lavfi -i testsrc2=size=svga -t 1 -c h264_videotoolbox -f null -",
    ),
    probe(
        VideoToolbox,
        H265,
        "hevc_videotoolbox",
        "-f lavfi -i testsrc2=size=svga -t 1 -c hevc_videotoolbox -f null -",
    ),
];

#[cfg(test)]
#[path = "engine_tests.rs"]
mod tests;
