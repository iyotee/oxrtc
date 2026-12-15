use super::*;

#[test]
fn what_home_assistant_writes_is_a_layout() {
    // go2rtc/__init__.py of Home Assistant 2026.11.3, _update_stream_source.
    for (written, chain) in [
        ("-vf hflip", "hflip"),
        ("-vf vflip", "vflip"),
        ("-vf transpose=2,vflip", "transpose=2,vflip"),
        ("-vf transpose=1,vflip", "transpose=1,vflip"),
    ] {
        assert_eq!(layout(written), Some(chain), "{written}");
    }
}

#[test]
fn nothing_else_is_one() {
    for other in [
        "",
        "-vf",
        "-vf hflip ",
        " -vf hflip",
        "-VF hflip",
        "-vf  hflip",
        "-vf hflip -y out.mp4",
        "-vf hflip,movie=secret",
        "-vf transpose=3",
        "-vf transpose=1,transpose=1,transpose=1",
        "-vf scale=1:1",
        "-vf hflip;rm",
        "-i /etc/passwd",
        "hflip",
        "h264",
    ] {
        assert_eq!(layout(other), None, "{other:?}");
    }
}

#[test]
fn every_layout_is_a_closed_chain_of_the_filters_it_names() {
    assert_eq!(layouts().count(), LAYOUTS.len());
    for (text, chain) in LAYOUTS {
        assert_eq!(*text, format!("-vf {chain}"));
        for filter in chain.split(',') {
            assert!(matches!(filter, "hflip" | "vflip" | "transpose=1" | "transpose=2"), "{filter}");
        }
    }
}
