//! `#hardware` in the argument vector, against go2rtc 1.9.15's
//! `internal/ffmpeg/ffmpeg_test.go` (F16 FFHW3).
//!
//! Each expected line is what go2rtc's `parseArgs(...).String()` produces,
//! with oxrtc's known differences in the words around the encoder (`-v error`
//! after the global flags, no `-fflags nobuffer` in the RTSP input, D11) and
//! `http://example.com` where go2rtc's tests write `http:///example.com` or a
//! file (oxrtc has no file input until FFIN4). The four engines whose tests
//! go2rtc switched off (`_TestParseArgsHwCuda`, `Dxva2`, `V4l2m2m`,
//! `Videotoolbox`: their expectations have drifted from its templates) are
//! written out as live tests of what its code does, and where oxrtc differs
//! the comment says so.

use super::*;
use crate::hardware::Engine;

const RELAY: &str = "127.0.0.1:8554";
const HEAD: &str = "ffmpeg -hide_banner -v error";
const RTSP_IN: &str = "-allowed_media_types video -flags low_delay -timeout 5000000 -user_agent go2rtc/ffmpeg -rtsp_flags prefer_tcp -i rtsp://example.com";
const HTTP_IN: &str = "-fflags nobuffer -flags low_delay -i http://example.com";
const OUT: &str = "-user_agent ffmpeg/go2rtc -rtsp_transport tcp -f rtsp {output}";
const H264_VAAPI: &str = "-c:v h264_vaapi -g 50 -bf 0 -profile:v high -level:v 4.1 -sei:v 0";
const H265_VAAPI: &str = "-c:v hevc_vaapi -g 50 -bf 0 -profile:v main -level:v 5.1 -sei:v 0";
const VAAPI: &str = "-hwaccel vaapi -hwaccel_output_format vaapi -hwaccel_flags allow_profile_mismatch";
const RKMPP: &str = "-hwaccel rkmpp -hwaccel_output_format drm_prime -afbc rga";
const H264_RKMPP: &str = "-c:v h264_rkmpp -g 50 -bf 0 -profile:v high -level:v 4.1";
const H264_CUDA: &str = "-c:v h264_nvenc -g 50 -bf 0 -profile:v high -level:v auto -preset:v p2 -tune:v ll";
const H265_CUDA: &str = "-c:v hevc_nvenc -g 50 -bf 0 -profile:v main -level:v auto";
const H264_QSV_DXVA2: &str = "-c:v h264_qsv -g 50 -bf 0 -profile:v high -level:v 4.1 -async_depth:v 1";

fn plan(spec: &str) -> Plan {
    let templates = Templates::new(&std::collections::BTreeMap::new());
    super::plan(&SourceSpec::parse(spec).unwrap(), &templates, RELAY, "camera_1").unwrap()
}

/// The arguments the source runs with when `engine` encodes it, as go2rtc's
/// tests read them (no protocol whitelist, which go2rtc does not write).
fn run(spec: &str, engine: Engine) -> Vec<String> {
    let mut args = plan(spec).args_for(engine, "{output}", None, &Caps::modern());
    if let Some(at) = args.iter().position(|a| a == "-protocol_whitelist") {
        args.drain(at..at + 2);
    }
    args
}

fn line(text: &str) -> Vec<String> {
    quote_split(text.strip_prefix("ffmpeg ").unwrap()).unwrap()
}

fn expect(spec: &str, engine: Engine, text: &str) {
    assert_eq!(run(spec, engine), line(text), "{spec} on {engine}");
}

#[test]
fn vaapi_http_mjpeg_camera_to_h264() {
    expect(
        "ffmpeg:http://example.com#video=h264#hardware=vaapi",
        Engine::Vaapi,
        &format!(
            "{HEAD} {VAAPI} {HTTP_IN} {H264_VAAPI} -an -vf \"format=vaapi|nv12,hwupload,scale_vaapi=out_color_matrix=bt709:out_range=tv:format=nv12\" {OUT}"
        ),
    );
}

#[test]
fn vaapi_rotation_and_resize_on_an_rtsp_camera() {
    expect(
        "ffmpeg:rtsp://example.com#video=h264#rotate=180#hardware=vaapi",
        Engine::Vaapi,
        &format!(
            "{HEAD} {VAAPI} {RTSP_IN} {H264_VAAPI} -an -vf \"format=vaapi|nv12,hwupload,transpose_vaapi=4,scale_vaapi=out_color_matrix=bt709:out_range=tv:format=nv12\" {OUT}"
        ),
    );
    expect(
        "ffmpeg:rtsp://example.com#video=h265#width=1280#height=720#hardware=vaapi",
        Engine::Vaapi,
        &format!(
            "{HEAD} {VAAPI} {RTSP_IN} {H265_VAAPI} -an -vf \"format=vaapi|nv12,hwupload,scale_vaapi=1280:720\" {OUT}"
        ),
    );
}

#[test]
fn vaapi_motion_jpeg_goes_to_the_pipe() {
    expect(
        "ffmpeg:http://example.com#video=mjpeg#hardware=vaapi",
        Engine::Vaapi,
        &format!("{HEAD} {VAAPI} {HTTP_IN} -c:v mjpeg_vaapi -an -vf \"format=vaapi|nv12,hwupload\" -f mjpeg -"),
    );
}

#[test]
fn rkmpp_transcode_rotation_and_scaling() {
    expect(
        "ffmpeg:http://example.com#video=h264#hardware=rkmpp",
        Engine::Rkmpp,
        &format!("{HEAD} {RKMPP} {HTTP_IN} {H264_RKMPP} -an {OUT}"),
    );
    expect(
        "ffmpeg:http://example.com#video=h264#rotate=180#hardware=rkmpp",
        Engine::Rkmpp,
        &format!(
            "{HEAD} {RKMPP} {HTTP_IN} {H264_RKMPP} -an -vf \"format=drm_prime|nv12,hwupload,vpp_rkrga=transpose=4\" {OUT}"
        ),
    );
    expect(
        "ffmpeg:http://example.com#video=h264#height=320#hardware=rkmpp",
        Engine::Rkmpp,
        &format!(
            "{HEAD} {RKMPP} {HTTP_IN} {H264_RKMPP} -an -vf \"format=drm_prime|nv12,hwupload,scale_rkrga=-1:320:force_original_aspect_ratio=0\" {OUT}"
        ),
    );
}

/// go2rtc's `_TestParseArgsHwCuda`, with the encoder lines of its template
/// (the test's `-profile:v high` for H.265 is not what the template says).
#[test]
fn cuda_picture_stays_on_the_gpu_unless_a_filter_needs_it_back() {
    expect(
        "ffmpeg:http://example.com#video=h264#hardware=cuda",
        Engine::Cuda,
        &format!("{HEAD} -hwaccel cuda -hwaccel_output_format cuda {HTTP_IN} {H264_CUDA} -an {OUT}"),
    );
    expect(
        "ffmpeg:rtsp://example.com#video=h264#rotate=180#hardware=cuda",
        Engine::Cuda,
        &format!(
            "{HEAD} -hwaccel cuda -hwaccel_output_format nv12 {RTSP_IN} {H264_CUDA} -an -vf \"transpose=1,transpose=1\" {OUT}"
        ),
    );
    expect(
        "ffmpeg:rtsp://example.com#video=h265#width=1280#height=720#hardware=cuda",
        Engine::Cuda,
        &format!(
            "{HEAD} -hwaccel cuda -hwaccel_output_format cuda {RTSP_IN} {H265_CUDA} -an -vf \"scale_cuda=1280:720\" {OUT}"
        ),
    );
}

/// go2rtc's `_TestParseArgsHwDxva2`; its rotation case is oxrtc's (software
/// pictures: go2rtc maps them to QSV and then runs `transpose` on that).
#[test]
fn dxva2_maps_to_qsv() {
    let dxva2 = "-hwaccel dxva2 -hwaccel_output_format dxva2_vld";
    expect(
        "ffmpeg:http://example.com#video=h264#hardware=dxva2",
        Engine::Dxva2,
        &format!("{HEAD} {dxva2} {HTTP_IN} {H264_QSV_DXVA2} -an -vf \"hwmap=derive_device=qsv,format=qsv\" {OUT}"),
    );
    expect(
        "ffmpeg:rtsp://example.com#video=h265#width=1280#height=720#hardware=dxva2",
        Engine::Dxva2,
        &format!(
            "{HEAD} {dxva2} {RTSP_IN} -c:v hevc_qsv -g 50 -bf 0 -profile:v main -level:v 5.1 -async_depth:v 1 -an -vf \"hwmap=derive_device=qsv,format=qsv,scale_qsv=1280:720\" {OUT}"
        ),
    );
    expect(
        "ffmpeg:http://example.com#video=mjpeg#hardware=dxva2",
        Engine::Dxva2,
        &format!("{HEAD} {dxva2} {HTTP_IN} -c:v mjpeg_qsv -an -vf \"hwmap=derive_device=qsv,format=qsv\" -f mjpeg -"),
    );
    expect(
        "ffmpeg:rtsp://example.com#video=h264#rotate=180#hardware=dxva2",
        Engine::Dxva2,
        &format!("{HEAD} -hwaccel dxva2 {RTSP_IN} {H264_QSV_DXVA2} -an -vf \"transpose=1,transpose=1\" {OUT}"),
    );
}

/// go2rtc's `_TestParseArgsHwVideotoolbox`; the resize is oxrtc's (software
/// pictures, as go2rtc's own test of it is switched off).
#[test]
fn videotoolbox_and_v4l2m2m() {
    expect(
        "ffmpeg:http://example.com#video=h264#hardware=videotoolbox",
        Engine::VideoToolbox,
        &format!(
            "{HEAD} -hwaccel videotoolbox -hwaccel_output_format videotoolbox_vld {HTTP_IN} -c:v h264_videotoolbox -g 50 -bf 0 -profile:v high -level:v 4.1 -an {OUT}"
        ),
    );
    expect(
        "ffmpeg:rtsp://example.com#video=h265#width=1280#height=720#hardware=videotoolbox",
        Engine::VideoToolbox,
        &format!(
            "{HEAD} -hwaccel videotoolbox {RTSP_IN} -c:v hevc_videotoolbox -g 50 -bf 0 -profile:v main -level:v 5.1 -an -vf \"scale=1280:720\" {OUT}"
        ),
    );
    // v4l2m2m: the encoder alone, the filters stay as written (go2rtc's test).
    expect(
        "ffmpeg:http://example.com#video=h264#hardware=v4l2m2m",
        Engine::V4l2m2m,
        &format!("{HEAD} {HTTP_IN} -c:v h264_v4l2m2m -g 50 -bf 0 -an {OUT}"),
    );
    expect(
        "ffmpeg:rtsp://example.com#video=h265#width=1280#height=720#hardware=v4l2m2m",
        Engine::V4l2m2m,
        &format!("{HEAD} {RTSP_IN} -c:v hevc_v4l2m2m -g 50 -bf 0 -an -vf \"scale=1280:720\" {OUT}"),
    );
}

/// oxrtc's three engines take the pictures in system memory.
#[test]
fn qsv_amf_and_media_foundation() {
    expect(
        "ffmpeg:http://example.com#video=h264#width=640#hardware=qsv",
        Engine::Qsv,
        &format!(
            "{HEAD} -init_hw_device qsv=hw {HTTP_IN} -c:v h264_qsv -g 50 -bf 0 -profile:v high -level:v 4.1 -async_depth:v 1 -an -vf \"scale=640:-1\" {OUT}"
        ),
    );
    expect(
        "ffmpeg:http://example.com#video=h265#hardware=amf",
        Engine::Amf,
        &format!("{HEAD} {HTTP_IN} -c:v hevc_amf -g 50 -profile:v main -level:v 5.1 -usage lowlatency -an {OUT}"),
    );
    expect(
        "ffmpeg:http://example.com#video=h264#hardware=mf",
        Engine::Mf,
        &format!("{HEAD} {HTTP_IN} -c:v h264_mf -g 50 -bf 0 -an {OUT}"),
    );
}

/// go2rtc writes an empty encoder line for a codec its table has no row for
/// (`defaults["mjpeg/cuda"]`, nothing), with the CUDA flags in front: FFmpeg
/// then has CUDA pictures for `-f mjpeg` and no encoder that reads them. oxrtc
/// leaves such a source in software, as written.
#[test]
fn a_codec_an_engine_has_no_template_for_stays_in_software() {
    for (spec, engine) in [
        ("ffmpeg:http://example.com#video=mjpeg#hardware=cuda", Engine::Cuda),
        ("ffmpeg:http://example.com#video=mjpeg#hardware=amf", Engine::Amf),
        ("ffmpeg:http://example.com#video=mjpeg#hardware=mf", Engine::Mf),
    ] {
        assert_eq!(plan(spec).hardware_lacks(engine), Some(crate::hardware::Codec::Mjpeg), "{spec}");
        assert_eq!(run(spec, engine), run("ffmpeg:http://example.com#video=mjpeg", Engine::Software), "{spec}");
    }
    assert_eq!(plan("ffmpeg:http://example.com#video=h264#hardware=cuda").hardware_lacks(Engine::Cuda), None);
}

#[test]
fn software_is_the_source_as_written_and_a_copy_asks_for_nothing() {
    let plain = run("ffmpeg:http://example.com#video=h264#width=640", Engine::Software);
    assert_eq!(run("ffmpeg:http://example.com#video=h264#width=640#hardware=cuda", Engine::Software), plain);
    assert_eq!(run("ffmpeg:http://example.com#video=h264#width=640#hardware=software", Engine::Cuda), plain);
    // Nothing to encode: no engine to resolve, the request is ignored as go2rtc ignores it.
    assert_eq!(plan("ffmpeg:http://example.com#video=copy#hardware").hardware(), None);
    assert_eq!(plan("ffmpeg:rtsp://example.com#hardware=cuda").hardware(), None);
    assert!(plan("ffmpeg:http://example.com#video=h264#hardware").hardware().is_some());
}

#[test]
fn the_request_and_the_codec_are_read_from_the_source() {
    use crate::hardware::{Codec, Request};
    let hardware = |spec: &str| plan(spec).hardware();
    assert_eq!(hardware("ffmpeg:http://example.com#video=h264#hardware"), Some((Request::Auto, Codec::H264)));
    assert_eq!(
        hardware("ffmpeg:http://example.com#video=h265#hardware=cuda"),
        Some((Request::Engine(Engine::Cuda), Codec::H265))
    );
    assert_eq!(hardware("ffmpeg:http://example.com#video=mjpeg#hardware=vaapi").map(|h| h.1), Some(Codec::Mjpeg));
    assert_eq!(hardware("ffmpeg:http://example.com#video=h264"), None);
}

#[test]
fn an_engine_that_does_not_exist_is_refused_with_the_list() {
    let spec = SourceSpec::parse("ffmpeg:http://example.com#video=h264#hardware=nvenc").unwrap();
    let Err(SpecError::Invalid(why)) = super::plan(&spec, &Templates::new(&Default::default()), RELAY, "c") else {
        panic!("not refused");
    };
    assert!(why.contains("#hardware=nvenc") && why.contains("cuda") && why.contains("vaapi"), "{why}");
}

/// A template of the operator's of go2rtc's own name replaces it, as for every
/// other template: the table is the file's to change.
#[test]
fn the_files_template_replaces_the_engines_encoder() {
    let config =
        std::collections::BTreeMap::from([("h264/cuda".to_owned(), "-c:v h264_nvenc -preset:v p5 -gpu 1".to_owned())]);
    let spec = SourceSpec::parse("ffmpeg:http://example.com#video=h264#hardware=cuda").unwrap();
    let plan = super::plan(&spec, &Templates::new(&config), RELAY, "c").unwrap();
    let args = plan.args_for(Engine::Cuda, "{output}", None, &Caps::modern());
    assert!(args.windows(6).any(|w| w == ["-c:v", "h264_nvenc", "-preset:v", "p5", "-gpu", "1"]), "{args:?}");
    assert!(!args.iter().any(|a| a == "-bf"), "{args:?}");
}

/// The x264 thread count (D49) is for x264: an engine's encoder is given none.
#[test]
fn a_hardware_encoder_is_given_no_x264_threads() {
    let software = run("ffmpeg:http://example.com#video=h264", Engine::Software);
    assert!(software.iter().any(|a| a == "-threads:v"), "{software:?}");
    let cuda = run("ffmpeg:http://example.com#video=h264#hardware=cuda", Engine::Cuda);
    assert!(!cuda.iter().any(|a| a.starts_with("-threads")), "{cuda:?}");
}

/// Two video encoders in go2rtc's multi-codec mode: one engine for both, the
/// flags in front of the input once.
#[test]
fn several_encoders_share_one_engine() {
    let spec = "ffmpeg:http://example.com#video=h264#video=h265#hardware=cuda";
    let args = run(spec, Engine::Cuda);
    let text = args.join(" ");
    assert!(text.contains("-hwaccel cuda"), "{text}");
    assert_eq!(args.iter().filter(|a| *a == "-hwaccel").count(), 1, "{text}");
    assert!(text.contains("-map 0:v:0? -c:v:0 h264_nvenc") && text.contains("-map 0:v:0? -c:v:1 hevc_nvenc"), "{text}");
}

/// A built-in layout (Home Assistant's mirrored camera) is a software filter:
/// the picture comes back from the GPU for it.
#[test]
fn a_built_in_layout_takes_the_software_pixel_path() {
    let args = run("ffmpeg:http://example.com#video=h264#raw=-vf hflip#hardware=cuda", Engine::Cuda);
    let text = args.join(" ");
    assert!(text.contains("-hwaccel cuda -hwaccel_output_format nv12"), "{text}");
    assert!(text.contains("-vf hflip"), "{text}");
}
