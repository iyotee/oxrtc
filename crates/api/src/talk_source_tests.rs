use super::*;

fn fields<'a>(pairs: &[(&str, &'a str)]) -> FfmpegFields<'a> {
    let mut f = FfmpegFields::default();
    for (key, value) in pairs {
        let slot = match *key {
            "file" => &mut f.file,
            "live" => &mut f.live,
            "url" => &mut f.url,
            "text" => &mut f.text,
            "voice" => &mut f.voice,
            "lang" => &mut f.lang,
            "volume" => &mut f.volume,
            "loop" => &mut f.looped,
            _ => &mut f.duration,
        };
        *slot = Some(value);
    }
    f
}

fn no_stream(_: &str) -> bool {
    false
}

#[test]
fn a_file_is_played_at_its_own_rate_and_a_live_url_as_it_comes() {
    let file = from_ffmpeg(fields(&[("file", "beep.wav")])).unwrap();
    assert_eq!((file.origin, file.pacing), (Origin::File, PlaybackPacing::Realtime));
    assert_eq!(file.input, Input::Address("beep.wav".into()));
    for key in ["live", "url"] {
        let live = from_ffmpeg(fields(&[(key, "rtsp://x/y")])).unwrap();
        assert_eq!((live.origin, live.pacing), (Origin::Live, PlaybackPacing::Live), "{key}");
    }
}

#[test]
fn go2rtcs_order_is_file_then_live_then_text_and_an_empty_value_is_absent() {
    let all = fields(&[("file", "a.wav"), ("live", "http://b/"), ("text", "hi")]);
    assert_eq!(from_ffmpeg(all).unwrap().origin, Origin::File);
    assert_eq!(
        from_ffmpeg(fields(&[("file", ""), ("live", "http://b/"), ("text", "hi")])).unwrap().origin,
        Origin::Live
    );
    assert_eq!(from_ffmpeg(fields(&[("file", ""), ("text", "hi")])).unwrap().origin, Origin::Text);
    assert!(from_ffmpeg(fields(&[("file", "")])).is_err());
    assert!(from_ffmpeg(FfmpegFields::default()).is_err());
}

fn spoken(wanted: &Wanted) -> (&str, Option<&str>, Option<&str>) {
    let Input::Speech(request) = &wanted.input else { panic!("{wanted:?}") };
    (&request.text, request.voice.as_deref(), request.lang.as_deref())
}

#[test]
fn a_phrase_keeps_the_characters_go2rtc_refuses() {
    for text in ["it's", "say \"x\"", "a&b", "100%", "$HOME"] {
        let wanted = from_ffmpeg(fields(&[("text", text)])).unwrap();
        assert_eq!(spoken(&wanted), (text, None, None));
    }
    let said = from_ffmpeg(fields(&[("text", "the door is open"), ("voice", "fr"), ("lang", "fr-CH")])).unwrap();
    assert_eq!(spoken(&said), ("the door is open", Some("fr"), Some("fr-CH")));
    for bad in
        [[("text", "a\0b"), ("voice", "")], [("text", "hi"), ("voice", "a/b")], [("text", "hi"), ("lang", "e n")]]
    {
        assert!(from_ffmpeg(fields(&bad)).is_err(), "{bad:?}");
    }
    assert!(from_ffmpeg(fields(&[("text", &"a".repeat(1001))])).is_err());
}

#[test]
fn volume_loop_and_duration_are_bounded() {
    let wanted = from_ffmpeg(fields(&[("file", "a"), ("volume", "0.5"), ("loop", "1"), ("duration", "30")])).unwrap();
    assert_eq!((wanted.volume, wanted.looped, wanted.duration), (Some(0.5), true, Some(Duration::from_secs(30))));
    for (key, value) in [
        ("volume", "5"),
        ("volume", "-1"),
        ("volume", "nan"),
        ("volume", "loud"),
        ("loop", "2"),
        ("duration", "0"),
        ("duration", "86401"),
        ("duration", "1.5"),
    ] {
        assert!(from_ffmpeg(fields(&[("file", "a"), (key, value)])).is_err(), "{key}={value}");
    }
}

#[test]
fn a_value_with_a_control_character_or_four_kib_is_refused() {
    assert!(from_ffmpeg(fields(&[("file", "a\nb")])).is_err());
    assert!(from_ffmpeg(fields(&[("live", "http://x/\0")])).is_err());
    let long = "a".repeat(MAX_INPUT_BYTES + 1);
    assert!(from_ffmpeg(fields(&[("file", &long)])).is_err());
    assert!(from_source(&long, no_stream).is_err());
}

#[test]
fn a_source_in_go2rtcs_spelling_is_read() {
    let wanted = from_source("ffmpeg:beep.wav#audio=pcma#input=file", no_stream).unwrap();
    assert_eq!(wanted.input, Input::Address("beep.wav".into()));
    assert_eq!((wanted.origin, wanted.pacing), (Origin::File, PlaybackPacing::Realtime));
    let auto = from_source("ffmpeg:http://nas/doorbell.mp3#audio=auto", no_stream).unwrap();
    assert_eq!((auto.origin, auto.pacing), (Origin::Live, PlaybackPacing::Auto));
    let bare = from_source("http://nas/a.mp3", no_stream).unwrap();
    assert_eq!(bare.input, Input::Address("http://nas/a.mp3".into()));
    assert_eq!(from_source("sounds/a.wav", no_stream).unwrap().origin, Origin::File);
}

#[test]
fn a_stream_name_is_an_intercom_and_an_unknown_name_is_an_address() {
    let known = |name: &str| name == "porch";
    let wanted = from_source("porch", known).unwrap();
    assert_eq!((wanted.input, wanted.origin), (Input::Name("porch".into()), Origin::Stream));
    let wrapped = from_source("ffmpeg:porch#audio=opus", known).unwrap();
    assert_eq!(wrapped.input, Input::Name("porch".into()));
    assert_eq!(from_source("kitchen", known).unwrap().input, Input::Address("kitchen".into()));
}

#[test]
fn tts_in_a_source_is_a_phrase_and_the_same_phrase_rules_hold() {
    let wanted = from_source("ffmpeg:tts?text=hello%20there&voice=en&lang=en-GB#audio=auto", no_stream).unwrap();
    assert_eq!(spoken(&wanted), ("hello there", Some("en"), Some("en-GB")));
    assert!(from_source("ffmpeg:tts?voice=en", no_stream).is_err());
    let wanted = from_source("ffmpeg:tts?text=it%27s%26co", no_stream).unwrap();
    assert_eq!(spoken(&wanted).0, "it's&co");
    assert!(from_source("ffmpeg:tts?text=a&voice=x%3Dy", no_stream).is_err());
}

#[test]
fn an_option_that_is_not_a_sound_option_never_reaches_a_command_line() {
    for src in [
        "ffmpeg:a.wav#input=-f lavfi",
        "ffmpeg:a.wav#input=rtsp/udp",
        "ffmpeg:a.wav#video=h264",
        "ffmpeg:a.wav#raw=-vf x",
        "ffmpeg:a.wav#volume=9",
        "ffmpeg:a.wav#loop=maybe",
        "ffmpeg:#audio=pcma",
        "ffmpeg:",
    ] {
        assert!(from_source(src, no_stream).is_err(), "{src}");
    }
    let tuned = from_source("ffmpeg:a.wav#volume=2#loop=1#duration=9", no_stream).unwrap();
    assert_eq!((tuned.volume, tuned.looped, tuned.duration), (Some(2.0), true, Some(Duration::from_secs(9))));
}
