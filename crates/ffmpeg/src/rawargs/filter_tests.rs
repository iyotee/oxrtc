//! The filter table: typed options, and the filters that read files stay out.

use super::filter::{Media, chain};

fn video(text: &str) -> Result<String, String> {
    chain(text, Media::Video, None)
}

fn audio(text: &str) -> Result<String, String> {
    chain(text, Media::Audio, None)
}

#[test]
fn a_chain_comes_back_as_it_was_written() {
    for text in [
        "scale=1280:720",
        "scale=w=-2:h=720:flags=lanczos",
        "transpose=1",
        "hflip,vflip",
        "fps=30000/1001",
        "crop=w=iw/2:h=ih:x=0:y=0",
        "format=yuv420p|nv12",
        "eq=brightness=0.06:saturation=2",
        "yadif",
        "yadif=1:0:1",
        "null",
        "setsar=1",
        "scale=trunc(iw/2)*2:trunc(ih/2)*2,format=yuv420p",
    ] {
        assert_eq!(video(text).as_deref(), Ok(text), "{text}");
    }
    for text in [
        "volume=0.5",
        "volume=-3dB",
        "atempo=2",
        "aresample=16000",
        "aformat=sample_fmts=s16|s32:sample_rates=16000|8000:channel_layouts=mono",
        "anull",
        "atrim=start=1:end=3",
    ] {
        assert_eq!(audio(text).as_deref(), Ok(text), "{text}");
    }
}

#[test]
fn filters_that_read_or_connect_are_refused_by_name() {
    for name in
        ["movie", "amovie", "subtitles", "ass", "sendcmd", "asendcmd", "lut3d", "haldclut", "zmq", "curves", "geq"]
    {
        let said = video(&format!("{name}=x")).unwrap_err();
        assert!(said.contains(name) && said.contains("refused"), "{said}");
    }
    assert!(video("hflip,movie=/etc/passwd").is_err());
    assert!(video("volume=2").is_err(), "an audio filter is no video filter");
    assert!(audio("scale=1:1").is_err(), "a video filter is no audio filter");
}

#[test]
fn options_are_typed_and_named_or_positional_in_order() {
    assert!(video("scale=w=1:2").is_err(), "a value without its name after a named one");
    assert!(video("scale=1:2:3").is_err(), "too many positional");
    assert!(video("scale=1:2:flags=bicubic").is_ok());
    assert!(video("scale=1:2:flags=bogus").is_err());
    assert!(video("scale=w=1:w=2").is_err());
    assert!(video("scale=").is_err());
    assert!(video("scale=file=/x").is_err());
    assert!(video("transpose=9").is_err());
    assert!(video("eq=contrast=nan").is_err());
    assert!(video("eq=brightness=2").is_err());
    assert!(video("fps=0").is_err());
    assert!(video("unsharp=24").is_err());
    assert!(video("hflip=1").is_err());
    assert!(audio("volume=2dB").is_ok());
    assert!(audio("volume=-200dB").is_err());
    assert!(audio("aresample=1").is_err());
}

#[test]
fn length_and_count_are_bounded() {
    let nine = ["hflip"; 9].join(",");
    assert!(video(&nine).is_err());
    assert!(video(&["hflip"; 8].join(",")).is_ok());
    assert!(video(&format!("scale={}:1", "1".repeat(130))).is_err());
}

#[test]
fn pan_is_a_layout_and_formulas_of_channels() {
    assert_eq!(audio("pan=mono|c0=0.5*c0+0.5*c1").as_deref(), Ok("pan=mono|c0=0.5*c0+0.5*c1"));
    assert!(audio("pan=stereo|c0=c0|c1=c0").is_ok());
    for bad in ["pan", "pan=", "pan=mono", "pan=|c0=c0", "pan=mono|x0=c0", "pan=mono|c0=file(c0)", "pan=mono|c0"] {
        assert!(audio(bad).is_err(), "{bad}");
    }
}

#[test]
fn quotes_and_escapes_only_belong_to_drawtext() {
    assert!(video("scale=1:1\\,2").is_err());
    assert!(video("scale='1:1'").is_err());
    assert!(video("scale=1:1;hflip").is_err());
    assert!(video("[in]scale=1:1[out]").is_err());
    assert!(video("scale=1:1,'hflip").is_err());
}
