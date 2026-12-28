//! `MakeHardware` on a chain: go2rtc's `ffmpeg_test.go` cases for `drawtext`
//! and for the engines it leaves the plain filters of, plus oxrtc's own for a
//! filter that needs pictures in system memory.

use super::*;

fn chain(filters: &[&str]) -> FilterChain {
    let mut chain = FilterChain::new();
    for filter in filters {
        chain.add(*filter);
    }
    chain
}

fn run(engine: Engine, codec: Codec, filters: &[&str]) -> (String, String) {
    let mut chain = chain(filters);
    let prefix = apply(engine, codec, &mut chain).join(" ");
    (prefix, chain.join())
}

/// go2rtc's `TestDrawText`, third case: `#width=640#drawtext=fontsize=12#hardware=vaapi`.
#[test]
fn vaapi_with_drawtext_takes_software_pixels_and_uploads_last() {
    let mut filters = chain(&["scale=640:-1"]);
    filters.add("drawtext=fontsize=12:text='%{localtime\\:%Y-%m-%d %X}'");
    let prefix = apply(Engine::Vaapi, Codec::H264, &mut filters).join(" ");
    assert_eq!(prefix, "-hwaccel vaapi -hwaccel_output_format nv12 -hwaccel_flags allow_profile_mismatch");
    assert_eq!(filters.join(), "scale=640:-1,drawtext=fontsize=12:text='%{localtime\\:%Y-%m-%d %X}',hwupload");
}

#[test]
fn vaapi_h264_fixes_the_pixel_format_on_the_first_scale_or_adds_one() {
    let (prefix, vf) = run(Engine::Vaapi, Codec::H264, &["scale=1280:720"]);
    assert_eq!(prefix, "-hwaccel vaapi -hwaccel_output_format vaapi -hwaccel_flags allow_profile_mismatch");
    assert_eq!(vf, "format=vaapi|nv12,hwupload,scale_vaapi=1280:720:out_color_matrix=bt709:out_range=tv:format=nv12");
    let (_, vf) = run(Engine::Vaapi, Codec::H264, &[]);
    assert_eq!(vf, "format=vaapi|nv12,hwupload,scale_vaapi=out_color_matrix=bt709:out_range=tv:format=nv12");
    // The fix goes after a transpose, where go2rtc's own test has it.
    let (_, vf) = run(Engine::Vaapi, Codec::H264, &["transpose=1,transpose=1"]);
    assert_eq!(
        vf,
        "format=vaapi|nv12,hwupload,transpose_vaapi=4,scale_vaapi=out_color_matrix=bt709:out_range=tv:format=nv12"
    );
    // H.265 and Motion JPEG have none.
    assert_eq!(
        run(Engine::Vaapi, Codec::H265, &["scale=1280:720"]).1,
        "format=vaapi|nv12,hwupload,scale_vaapi=1280:720"
    );
    assert_eq!(run(Engine::Vaapi, Codec::Mjpeg, &[]).1, "format=vaapi|nv12,hwupload");
}

#[test]
fn vaapi_transposes_in_hardware_with_its_own_numbers() {
    assert_eq!(run(Engine::Vaapi, Codec::H265, &["transpose=1"]).1, "format=vaapi|nv12,hwupload,transpose_vaapi=1");
    assert_eq!(run(Engine::Vaapi, Codec::H265, &["transpose=2"]).1, "format=vaapi|nv12,hwupload,transpose_vaapi=2");
}

#[test]
fn rkmpp_scales_and_transposes_on_the_rga_and_uploads_only_when_there_is_a_filter() {
    let (prefix, vf) = run(Engine::Rkmpp, Codec::H264, &[]);
    assert_eq!(prefix, "-hwaccel rkmpp -hwaccel_output_format drm_prime -afbc rga");
    assert_eq!(vf, "");
    assert_eq!(
        run(Engine::Rkmpp, Codec::H264, &["transpose=1,transpose=1"]).1,
        "format=drm_prime|nv12,hwupload,vpp_rkrga=transpose=4"
    );
    assert_eq!(
        run(Engine::Rkmpp, Codec::H264, &["scale=-1:320"]).1,
        "format=drm_prime|nv12,hwupload,scale_rkrga=-1:320:force_original_aspect_ratio=0"
    );
    let mut with_text = chain(&[]);
    with_text.add("drawtext=fontsize=12");
    let prefix = apply(Engine::Rkmpp, Codec::H264, &mut with_text).join(" ");
    assert_eq!(prefix, "-hwaccel rkmpp -hwaccel_output_format nv12 -afbc rga");
    assert_eq!(with_text.join(), "drawtext=fontsize=12,hwupload");
}

#[test]
fn cuda_scales_on_the_gpu_and_has_no_transpose() {
    assert_eq!(
        run(Engine::Cuda, Codec::H264, &["scale=1280:720"]),
        ("-hwaccel cuda -hwaccel_output_format cuda".into(), "scale_cuda=1280:720".into())
    );
    assert_eq!(
        run(Engine::Cuda, Codec::H264, &["scale=1280:720", "transpose=2"]),
        ("-hwaccel cuda -hwaccel_output_format nv12".into(), "scale=1280:720,transpose=2".into())
    );
    assert_eq!(
        run(Engine::Cuda, Codec::H264, &["drawtext=fontsize=12"]),
        ("-hwaccel cuda -hwaccel_output_format nv12".into(), "drawtext=fontsize=12".into())
    );
}

#[test]
fn dxva2_maps_to_qsv_and_leaves_what_qsv_cannot_filter_to_software() {
    assert_eq!(
        run(Engine::Dxva2, Codec::H265, &["scale=1280:720"]),
        (
            "-hwaccel dxva2 -hwaccel_output_format dxva2_vld".into(),
            "hwmap=derive_device=qsv,format=qsv,scale_qsv=1280:720".into()
        )
    );
    assert_eq!(run(Engine::Dxva2, Codec::Mjpeg, &[]).1, "hwmap=derive_device=qsv,format=qsv");
    // oxrtc: go2rtc's own test of this case is switched off (qsv pictures
    // cannot be transposed); the chain stays as written, on software pictures.
    assert_eq!(
        run(Engine::Dxva2, Codec::H264, &["transpose=1,transpose=1"]),
        ("-hwaccel dxva2".into(), "transpose=1,transpose=1".into())
    );
}

#[test]
fn videotoolbox_keeps_the_pictures_on_the_device_only_when_nothing_filters_them() {
    assert_eq!(
        run(Engine::VideoToolbox, Codec::H264, &[]).0,
        "-hwaccel videotoolbox -hwaccel_output_format videotoolbox_vld"
    );
    assert_eq!(
        run(Engine::VideoToolbox, Codec::H264, &["scale=1280:720"]),
        ("-hwaccel videotoolbox".into(), "scale=1280:720".into())
    );
}

#[test]
fn the_encoders_alone_change_nothing_around_them() {
    for engine in [Engine::V4l2m2m, Engine::Amf, Engine::Mf, Engine::Software] {
        assert_eq!(run(engine, Codec::H264, &["scale=1280:720"]), (String::new(), "scale=1280:720".into()), "{engine}");
    }
    assert_eq!(run(Engine::Qsv, Codec::H264, &[]).0, "-init_hw_device qsv=hw");
}

/// oxrtc: an operator's own `-vf`, a built-in layout and (FFHW5) `drawtext`
/// need pictures in system memory, as go2rtc's `drawtext` rule says for its
/// own filter; the same rule, for any filter that is not a rename of ours.
#[test]
fn a_filter_of_the_operators_takes_the_software_pixel_path() {
    let mut filters = chain(&["scale=1280:720"]);
    filters.add_software("eq=brightness=0.1");
    let prefix = apply(Engine::Cuda, Codec::H264, &mut filters).join(" ");
    assert_eq!(prefix, "-hwaccel cuda -hwaccel_output_format nv12");
    assert_eq!(filters.join(), "scale=1280:720,eq=brightness=0.1");

    let mut filters = chain(&[]);
    filters.add_software("hflip");
    let prefix = apply(Engine::Vaapi, Codec::H265, &mut filters).join(" ");
    assert_eq!(prefix, "-hwaccel vaapi -hwaccel_output_format nv12 -hwaccel_flags allow_profile_mismatch");
    assert_eq!(filters.join(), "hflip,hwupload");
}
