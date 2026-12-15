//! HSPL2: multivariant playlists, attribute lists, codec strings and the
//! selector.

use proptest::prelude::*;

use crate::{
    Attrs, BandwidthPref, Class, Context, Family, Limits, Master, ParseError, Playlist, RenditionType, SelectError,
    Support, VideoPref, codec_support, family_of, parse, parse_codecs, parse_in, select,
};
use crate::{Overrides, backups_of};
use oxrtc_core::Codec;

pub(crate) fn master(text: &str) -> Master {
    match parse(text.as_bytes(), &Limits::default()) {
        Ok(Playlist::Master(m)) => m,
        other => panic!("not a master playlist: {other:?}"),
    }
}

/// What `ffmpeg -var_stream_map "v:0,a:0,agroup:aud v:1,a:1,agroup:aud ..."` writes, plus an H.265 and an audio-only variant.
const FFMPEG_MASTER: &str = "#EXTM3U\n#EXT-X-VERSION:7\n#EXT-X-STREAM-INF:BANDWIDTH=2400000,AVERAGE-BANDWIDTH=2000000,RESOLUTION=1280x720,CODECS=\"avc1.64001f,mp4a.40.2\",FRAME-RATE=25.000\nv720/index.m3u8\n#EXT-X-STREAM-INF:BANDWIDTH=900000,AVERAGE-BANDWIDTH=800000,RESOLUTION=640x360,CODECS=\"avc1.4d401e,mp4a.40.2\"\nv360/index.m3u8\n#EXT-X-STREAM-INF:BANDWIDTH=3000000,AVERAGE-BANDWIDTH=2500000,RESOLUTION=1920x1080,CODECS=\"hvc1.1.6.L120.90,mp4a.40.2\"\nh265/index.m3u8\n#EXT-X-STREAM-INF:BANDWIDTH=140000,CODECS=\"mp4a.40.2\"\naudio/index.m3u8\n";

fn pick(m: &Master, ov: &Overrides) -> usize {
    select(m, ov).unwrap().variant
}

fn uri(m: &Master, i: usize) -> &str {
    m.variants.get(i).map_or("", |v| v.uri.as_str())
}

#[test]
fn a_master_is_read_with_every_attribute() {
    let m = master(
        "#EXTM3U\n#EXT-X-VERSION:6\n#EXT-X-INDEPENDENT-SEGMENTS\n#EXT-X-DEFINE:NAME=\"cdn\",VALUE=\"https://c\"\n#EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID=\"aud\",NAME=\"English, stereo\",LANGUAGE=\"en\",ASSOC-LANGUAGE=\"fr\",DEFAULT=YES,AUTOSELECT=YES,FORCED=NO,CHANNELS=\"6/JOC\",URI=\"{$cdn}/en.m3u8\",CHARACTERISTICS=\"public.accessibility\"\n#EXT-X-MEDIA:TYPE=CLOSED-CAPTIONS,GROUP-ID=\"cc\",NAME=\"CC1\",INSTREAM-ID=\"CC1\"\n#EXT-X-STREAM-INF:PROGRAM-ID=1,BANDWIDTH=1000,AVERAGE-BANDWIDTH=900,CODECS=\"avc1.64001F,mp4a.40.2\",SUPPLEMENTAL-CODECS=\"dvh1.08.07/db4h\",RESOLUTION=1920x1080,FRAME-RATE=59.94,VIDEO-RANGE=PQ,HDCP-LEVEL=TYPE-1,AUDIO=\"aud\",VIDEO=\"v\",SUBTITLES=\"s\",CLOSED-CAPTIONS=\"cc\"\n\n{$cdn}/v.m3u8\n#EXT-X-I-FRAME-STREAM-INF:BANDWIDTH=50,URI=\"i.m3u8\",RESOLUTION=640x360\n#EXT-X-SESSION-DATA:DATA-ID=\"com.x\",VALUE=\"v\",LANGUAGE=\"en\"\n#EXT-X-SESSION-KEY:METHOD=SAMPLE-AES,URI=\"skd://k\"\n#EXT-X-CONTENT-STEERING:SERVER-URI=\"https://s\",PATHWAY-ID=\"a\"\n",
    );
    assert_eq!((m.version, m.independent_segments), (Some(6), true));
    let v = m.variants.first().unwrap();
    assert_eq!(
        (v.uri.as_str(), v.bandwidth, v.average_bandwidth, v.resolution, v.frame_rate_milli),
        ("https://c/v.m3u8", 1000, Some(900), Some((1920, 1080)), Some(59_940))
    );
    assert_eq!(
        (v.video_range.as_deref(), v.hdcp_level.as_deref(), v.audio.as_deref(), v.video.as_deref()),
        (Some("PQ"), Some("TYPE-1"), Some("aud"), Some("v"))
    );
    assert_eq!(
        (v.subtitles.as_deref(), v.closed_captions.clone(), v.supplemental_codecs.as_deref()),
        (Some("s"), Some(Some("cc".to_owned())), Some("dvh1.08.07/db4h"))
    );
    let r = m.renditions.first().unwrap();
    assert_eq!(
        (r.kind, r.name.as_str(), r.language.as_deref(), r.assoc_language.as_deref()),
        (RenditionType::Audio, "English, stereo", Some("en"), Some("fr"))
    );
    assert_eq!(
        (r.default, r.autoselect, r.forced, r.channels.as_deref(), r.uri.as_deref()),
        (true, true, false, Some("6/JOC"), Some("https://c/en.m3u8"))
    );
    assert_eq!(
        m.renditions.get(1).map(|r| (r.kind, r.instream_id.as_deref(), r.uri.is_none())),
        Some((RenditionType::ClosedCaptions, Some("CC1"), true))
    );
    assert_eq!(m.iframe_variants.first().map(|i| (i.uri.as_str(), i.resolution)), Some(("i.m3u8", Some((640, 360)))));
    assert_eq!(
        (m.session_data.len(), m.session_keys.len(), m.content_steering.as_ref().map(|c| c.server_uri.as_str())),
        (1, 1, Some("https://s"))
    );
    assert_eq!(m.variables, [("cdn".to_owned(), "https://c".to_owned())]);
}

#[test]
fn a_variant_without_its_uri_is_dropped_and_counted() {
    let m = master(
        "#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=1\n#EXT-X-STREAM-INF:BANDWIDTH=2\nb.m3u8\n#EXT-X-STREAM-INF:BANDWIDTH=3\n",
    );
    assert_eq!((m.variants.len(), m.variants_without_uri), (1, 2));
    assert_eq!(m.variants.first().map(|v| v.bandwidth), Some(2));
}

#[test]
fn master_limits_and_errors() {
    let l = Limits { max_variants: 3, ..Limits::default() };
    let text = "#EXTM3U\n".to_owned() + &"#EXT-X-STREAM-INF:BANDWIDTH=1\nv.m3u8\n".repeat(4);
    assert_eq!(parse(text.as_bytes(), &l).unwrap_err(), ParseError::Limit { what: "variants", limit: 3 });
    let media = "#EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID=\"a\",NAME=\"n\"\n".repeat(4);
    assert_eq!(
        parse(format!("#EXTM3U\n{media}").as_bytes(), &l).unwrap_err(),
        ParseError::Limit { what: "renditions", limit: 3 }
    );
    assert!(matches!(
        parse(b"#EXTM3U\n#EXT-X-STREAM-INF:CODECS=\"avc1\nv.m3u8\n", &Limits::default()),
        Err(ParseError::Line { line: 2, .. })
    ));
    assert_eq!(
        parse(b"#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=1\n{$x}.m3u8\n", &Limits::default()).unwrap_err(),
        ParseError::UndefinedVariable { line: 3 }
    );
    // A media playlist's variables reach a master only through IMPORT.
    let imports = vec![("t".to_owned(), "1".to_owned())];
    let ctx = Context { imports: &imports, query: None };
    let text = "#EXTM3U\n#EXT-X-DEFINE:IMPORT=\"t\"\n#EXT-X-STREAM-INF:BANDWIDTH=1\nv{$t}.m3u8\n";
    assert!(
        matches!(parse_in(text.as_bytes(), &Limits::default(), &ctx), Ok(Playlist::Master(m)) if uri(&m, 0) == "v1.m3u8")
    );
}

#[test]
fn a_media_playlist_given_for_a_master_is_one_variant() {
    let Ok(playlist) = parse(b"#EXTM3U\n#EXT-X-TARGETDURATION:4\n#EXTINF:4,\na.ts\n", &Limits::default()) else {
        panic!()
    };
    let m = playlist.master_or_single("https://h/live.m3u8");
    assert_eq!(m.variants.len(), 1);
    assert_eq!(uri(&m, 0), "https://h/live.m3u8");
    assert_eq!(pick(&m, &Overrides::default()), 0);
    let Ok(Playlist::Master(real)) = parse(FFMPEG_MASTER.as_bytes(), &Limits::default()) else { panic!() };
    assert_eq!(Playlist::Master(real.clone()).master_or_single("x"), real);
}

#[test]
fn attribute_lists() {
    let a = Attrs::parse("A=1, B=\"x,y=z\",C=0xAB12 ,D=640x360,e=lower,BARE,F=\"q\"junk,G=", 64).unwrap();
    assert_eq!(a.u64("A"), Some(1));
    assert_eq!(a.str("B"), Some("x,y=z"));
    assert!(a.get("B").unwrap().quoted);
    assert_eq!(a.get("C").and_then(crate::Attr::as_hex), Some(vec![0xAB, 0x12]));
    assert_eq!(a.get("D").and_then(crate::Attr::as_resolution), Some((640, 360)));
    assert_eq!(a.str("E"), Some("lower"), "names are case-insensitive");
    assert_eq!(a.str("F"), Some("q"));
    assert_eq!(a.str("G"), Some(""));
    assert!(a.get("BARE").is_none());
    assert_eq!(Attrs::parse("A=\"open", 8).unwrap_err().reason(), "a quoted attribute is not closed");
    assert_eq!(Attrs::parse("A=1,B=2,C=3", 2).unwrap_err().reason(), "too many attributes in one tag");
    assert!(Attrs::parse("", 8).unwrap().is_empty());
    assert_eq!(Attrs::parse("A=1", 1).map(|a| a.len()), Ok(1));
    let n = Attrs::parse("F=23.976,T=-1,H=0x1,R=0X", 8).unwrap();
    assert_eq!(n.get("F").and_then(crate::Attr::as_milli), Some(23_976));
    assert_eq!(n.get("T").and_then(crate::Attr::as_u64), None);
    assert_eq!(n.get("H").and_then(crate::Attr::as_hex), Some(vec![1]));
    assert_eq!(n.get("R").and_then(crate::Attr::as_hex), None);
}

#[test]
fn codec_families() {
    let f = |s: &str| family_of(s);
    assert_eq!(f("avc1.64001F"), Family::Avc { profile_level: Some((0x64, 0, 0x1F)) });
    assert_eq!(f("avc3.42E01E"), Family::Avc { profile_level: Some((0x42, 0xE0, 0x1E)) });
    assert_eq!(f("avc1"), Family::Avc { profile_level: None });
    assert_eq!(f("hvc1.1.6.L93.B0"), Family::Hevc { in_band: false });
    assert_eq!(f("hev1.2.4.L120.B0"), Family::Hevc { in_band: true });
    assert_eq!(f("dvh1.05.06"), Family::DolbyVision { in_band: false });
    assert_eq!(f("dvhe.05.06"), Family::DolbyVision { in_band: true });
    assert_eq!((f("av01.0.08M.10"), f("vp09.00.10.08"), f("vp9")), (Family::Av1, Family::Vp9, Family::Vp9));
    assert_eq!(
        (f("mp4a.40.2"), f("mp4a.40.5"), f("mp4a.40.29")),
        (Family::Aac { object_type: 2 }, Family::Aac { object_type: 5 }, Family::Aac { object_type: 29 })
    );
    assert_eq!(
        (f("mp4a.40.34"), f("mp4a.6B"), f("mp4a.69"), f("mp3")),
        (Family::MpegAudio, Family::MpegAudio, Family::MpegAudio, Family::MpegAudio)
    );
    assert_eq!(
        (f("ac-3"), f("ec-3"), f("mp4a.A5"), f("mp4a.a6")),
        (Family::Ac3, Family::Eac3, Family::Ac3, Family::Eac3)
    );
    assert_eq!(
        (f("Opus"), f("fLaC"), f("wvtt"), f("stpp.ttml.im1t"), f("id3")),
        (Family::Opus, Family::Flac, Family::WebVtt, Family::Stpp, Family::Id3)
    );
    assert_eq!(f("mp4a"), Family::Aac { object_type: 2 });
    assert_eq!(f("mhm1.0x0D"), Family::Unknown("mhm1".to_owned()));
    assert_eq!(f("avc1.64001F").class(), Class::Video);
    assert_eq!(f("ac-3").class(), Class::Audio);
    assert_eq!(f("wvtt").class(), Class::Text);
    assert_eq!(f("id3").class(), Class::Data);
    let many = (0..40).map(|i| format!("avc1.{i:06X}")).collect::<Vec<_>>().join(",");
    assert_eq!(parse_codecs(&many).len(), crate::MAX_CODEC_ENTRIES);
    assert_eq!(
        parse_codecs(&format!("{},{}", "x".repeat(300), "avc1")).first().map(|c| c.text.len()),
        Some(crate::MAX_CODEC_TEXT)
    );
}

#[test]
fn the_support_table_is_one_place() {
    let s = |c: &str| codec_support(&family_of(c));
    assert_eq!(s("avc1.64001F"), Support::Supported(Codec::H264));
    assert_eq!(
        (s("hvc1.1.6.L93.B0"), s("hev1.1.6.L93.B0"), s("dvh1.08.07")),
        (Support::Supported(Codec::H265), Support::Supported(Codec::H265), Support::Supported(Codec::H265))
    );
    assert_eq!(
        (s("mp4a.40.2"), s("mp4a.40.5"), s("mp4a.40.29")),
        (Support::Supported(Codec::Aac), Support::Supported(Codec::Aac), Support::Supported(Codec::Aac))
    );
    assert_eq!((s("opus"), s("flac")), (Support::Supported(Codec::Opus), Support::Supported(Codec::Flac)));
    for unsupported in
        ["av01.0.08M.10", "vp09.00.10.08", "mp4a.40.34", "ac-3", "ec-3", "mp4a.40.42", "mhm1.0x0D", "wvtt"]
    {
        assert!(
            matches!(s(unsupported), Support::Unsupported(why) if why.contains("unsupported") || why.contains("not carried")),
            "{unsupported}"
        );
    }
}

#[test]
fn the_default_is_the_best_playable_variant_not_the_first_listed() {
    let m = master(FFMPEG_MASTER);
    // 1080p H.265 has the highest average bandwidth and oxrtc carries H.265.
    assert_eq!(uri(&m, pick(&m, &Overrides::default())), "h265/index.m3u8");
    let s = select(&m, &Overrides::default()).unwrap();
    assert_eq!(
        s.failover.iter().map(|&i| uri(&m, i)).collect::<Vec<_>>(),
        ["v720/index.m3u8", "v360/index.m3u8", "audio/index.m3u8"]
    );
    assert!(s.backups.is_empty() && s.audio.is_none());
}

#[test]
fn variants_oxrtc_cannot_carry_are_skipped_and_a_list_of_them_says_so() {
    let m = master(
        "#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=9000,CODECS=\"av01.0.08M.10,opus\"\na.m3u8\n#EXT-X-STREAM-INF:BANDWIDTH=3000,CODECS=\"avc1.64001F,ac-3\"\nb.m3u8\n#EXT-X-STREAM-INF:BANDWIDTH=1000,CODECS=\"avc1.64001F,mp4a.40.2\"\nc.m3u8\n",
    );
    // c carries everything; b carries the picture only; a carries the sound only.
    let s = select(&m, &Overrides::default()).unwrap();
    assert_eq!(
        (uri(&m, s.variant), s.failover.iter().map(|&i| uri(&m, i)).collect::<Vec<_>>()),
        ("c.m3u8", vec!["b.m3u8", "a.m3u8"])
    );
    let none = master(
        "#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=9,CODECS=\"av01.0.08M.10,ac-3\"\na.m3u8\n#EXT-X-STREAM-INF:BANDWIDTH=9,CODECS=\"wvtt\"\nb.m3u8\n",
    );
    assert_eq!(select(&none, &Overrides::default()).unwrap_err(), SelectError::NoSupportedCodec);
    assert_eq!(SelectError::NoSupportedCodec.to_string(), "the stream doesn't contain any supported codec");
    assert_eq!(select(&Master::default(), &Overrides::default()).unwrap_err(), SelectError::NoVariants);
}

#[test]
fn a_variant_without_codecs_is_kept_and_a_picture_beats_sound_only() {
    let m = master(
        "#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=9000,CODECS=\"mp4a.40.2\"\naudio.m3u8\n#EXT-X-STREAM-INF:BANDWIDTH=500\nplain.m3u8\n",
    );
    assert_eq!(uri(&m, pick(&m, &Overrides::default())), "plain.m3u8");
}

#[test]
fn ties_go_to_the_first_listed_and_equal_streams_are_backups() {
    let m = master(
        "#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=800,CODECS=\"avc1.64001F\"\nlow.m3u8\n#EXT-X-STREAM-INF:BANDWIDTH=2000,RESOLUTION=1280x720,CODECS=\"avc1.64001F\"\nmain-a.m3u8\n#EXT-X-STREAM-INF:BANDWIDTH=2000,RESOLUTION=1280x720,CODECS=\"avc1.64001F\"\nmain-b.m3u8\n",
    );
    let s = select(&m, &Overrides::default()).unwrap();
    assert_eq!((uri(&m, s.variant), s.backups.clone(), s.failover.clone()), ("main-a.m3u8", vec![2], vec![0]));
    assert_eq!(backups_of(&m, 2), [1]);
    assert_eq!(backups_of(&m, 9), Vec::<usize>::new());
}

#[test]
fn overrides_steer_the_choice() {
    let m = master(FFMPEG_MASTER);
    let u = |ov: Overrides| uri(&m, pick(&m, &ov)).to_owned();
    assert_eq!(u(Overrides { variant: Some(1), ..Default::default() }), "v360/index.m3u8");
    assert_eq!(u(Overrides { bandwidth: Some(BandwidthPref::Min), ..Default::default() }), "audio/index.m3u8");
    assert_eq!(u(Overrides { bandwidth: Some(BandwidthPref::Max), ..Default::default() }), "h265/index.m3u8");
    assert_eq!(
        u(Overrides { bandwidth: Some(BandwidthPref::AtMost(1_000_000)), ..Default::default() }),
        "v360/index.m3u8"
    );
    assert_eq!(u(Overrides { bandwidth: Some(BandwidthPref::AtMost(10)), ..Default::default() }), "audio/index.m3u8");
    assert_eq!(u(Overrides { resolution: Some((1280, 720)), ..Default::default() }), "v720/index.m3u8");
    assert_eq!(u(Overrides { resolution: Some((1000, 1000)), ..Default::default() }), "v360/index.m3u8");
    assert_eq!(u(Overrides { resolution: Some((100, 100)), ..Default::default() }), "v360/index.m3u8");
    assert_eq!(u(Overrides { video: Some(VideoPref::H264), ..Default::default() }), "v720/index.m3u8");
    assert_eq!(
        u(Overrides { video: Some(VideoPref::H265), bandwidth: Some(BandwidthPref::Min), ..Default::default() }),
        "h265/index.m3u8"
    );
    assert_eq!(
        select(&m, &Overrides { variant: Some(4), ..Default::default() }).unwrap_err(),
        SelectError::VariantOutOfRange { index: 4, count: 4 }
    );
    let opts = Overrides::from_options([
        ("variant", "2"),
        ("bandwidth", "max"),
        ("timeout", "5s"),
        ("resolution", "640x360"),
        ("audio", "fr"),
        ("video", "H265"),
    ])
    .unwrap();
    assert_eq!(
        opts,
        Overrides {
            variant: Some(2),
            bandwidth: Some(BandwidthPref::Max),
            resolution: Some((640, 360)),
            audio: Some("fr".into()),
            video: Some(VideoPref::H265)
        }
    );
    for bad in [("variant", "x"), ("bandwidth", "lots"), ("resolution", "big"), ("video", "av1"), ("audio", "")] {
        assert_eq!(Overrides::from_options([bad]).unwrap_err().0, bad.0);
    }
}

#[test]
fn the_audio_rendition_follows_the_request_then_the_flags() {
    let m = master(
        "#EXTM3U\n#EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID=\"aud\",NAME=\"Deutsch\",LANGUAGE=\"de\",AUTOSELECT=YES,URI=\"de.m3u8\"\n#EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID=\"aud\",NAME=\"English\",LANGUAGE=\"en\",DEFAULT=YES,AUTOSELECT=YES,URI=\"en.m3u8\"\n#EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID=\"aud\",NAME=\"Muxed\",LANGUAGE=\"it\"\n#EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID=\"alt\",NAME=\"Commentary\",LANGUAGE=\"en\",URI=\"c.m3u8\"\n#EXT-X-STREAM-INF:BANDWIDTH=1000,CODECS=\"avc1.64001F,mp4a.40.2\",AUDIO=\"aud\"\nv.m3u8\n",
    );
    let name = |ov: Overrides| {
        select(&m, &ov).map(|s| s.audio.map(|i| m.renditions.get(i).map_or("?", |r| r.name.as_str()).to_owned()))
    };
    let with = |a: &str| Overrides { audio: Some(a.to_owned()), ..Default::default() };
    assert_eq!(name(Overrides::default()), Ok(Some("English".to_owned())), "DEFAULT=YES first");
    assert_eq!(name(with("de")), Ok(Some("Deutsch".to_owned())));
    assert_eq!(name(with("Deutsch")), Ok(Some("Deutsch".to_owned())));
    assert_eq!(name(with("EN")), Ok(Some("English".to_owned())), "the variant's own group before another");
    assert_eq!(name(with("alt")), Ok(Some("Commentary".to_owned())), "a group id picks its default");
    assert_eq!(name(with("zz")), Err(SelectError::NoSuchAudio));
    let no_default = master(
        "#EXTM3U\n#EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID=\"a\",NAME=\"one\",URI=\"1.m3u8\"\n#EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID=\"a\",NAME=\"two\",AUTOSELECT=YES,URI=\"2.m3u8\"\n#EXT-X-STREAM-INF:BANDWIDTH=1,AUDIO=\"a\"\nv.m3u8\n#EXT-X-STREAM-INF:BANDWIDTH=1,AUDIO=\"gone\"\nw.m3u8\n",
    );
    assert_eq!(
        select(&no_default, &Overrides::default()).unwrap().audio,
        Some(1),
        "AUTOSELECT before the first listed"
    );
    assert_eq!(
        select(&no_default, &Overrides { variant: Some(1), ..Default::default() }).unwrap().audio,
        None,
        "a group that is not there"
    );
    let muxed = master("#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=1,CODECS=\"avc1.64001F,mp4a.40.2\"\nv.m3u8\n");
    assert_eq!(select(&muxed, &with("fr")).unwrap().audio, None, "a variant with its own sound has nothing to match");
}

fn variant_line(bw: u16, avg: Option<u16>, codecs: u8, res: u8) -> String {
    let codecs = [
        "avc1.64001F,mp4a.40.2",
        "hvc1.1.6.L93.B0,mp4a.40.2",
        "av01.0.08M.10,opus",
        "mp4a.40.2",
        "avc1.64001F,ac-3",
        "",
    ][usize::from(codecs) % 6];
    let avg = avg.map_or(String::new(), |a| format!(",AVERAGE-BANDWIDTH={a}"));
    let codecs = if codecs.is_empty() { String::new() } else { format!(",CODECS=\"{codecs}\"") };
    let res = [(640, 360), (1280, 720), (1920, 1080)][usize::from(res) % 3];
    format!("#EXT-X-STREAM-INF:BANDWIDTH={bw}{avg}{codecs},RESOLUTION={}x{}\n", res.0, res.1)
}

proptest! {
    /// The best variant's bandwidth does not depend on the order the
    /// variants are listed in, and swapping the URIs of two identical
    /// streams does not change what is chosen.
    #[test]
    fn the_choice_does_not_depend_on_the_listing(
        specs in prop::collection::vec((1u16..5000, prop::option::of(1u16..5000), 0u8..6, 0u8..3), 1..8),
        rotate in 0usize..8,
    ) {
        let text = |order: &[(u16, Option<u16>, u8, u8)]| {
            let mut t = String::from("#EXTM3U\n");
            for (i, (bw, avg, c, r)) in order.iter().enumerate() {
                t += &variant_line(*bw, *avg, *c, *r);
                t += &format!("v{i}.m3u8\n");
            }
            t
        };
        let a = master(&text(&specs));
        let mut rotated = specs.clone();
        rotated.rotate_left(rotate % specs.len());
        let b = master(&text(&rotated));
        let (sa, sb) = (select(&a, &Overrides::default()), select(&b, &Overrides::default()));
        match (sa, sb) {
            (Ok(x), Ok(y)) => {
                let bw = |m: &Master, s: &crate::Selection| m.variants.get(s.variant).map(crate::Variant::typical_bandwidth);
                prop_assert_eq!(bw(&a, &x), bw(&b, &y));
                prop_assert!(x.variant < a.variants.len() && y.variant < b.variants.len());
            }
            (Err(x), Err(y)) => prop_assert_eq!(x, y),
            (x, y) => prop_assert!(false, "{x:?} against {y:?}"),
        }
    }

    #[test]
    fn identical_streams_are_interchangeable(bw in 1u16..5000, c in 0u8..6, extra in 1usize..4) {
        let mut t = String::from("#EXTM3U\n");
        for i in 0..extra + 1 {
            t += &variant_line(bw, None, c, 1);
            t += &format!("copy{i}.m3u8\n");
        }
        let m = master(&t);
        if let Ok(s) = select(&m, &Overrides::default()) {
            prop_assert_eq!(s.variant, 0, "the first listed");
            prop_assert_eq!(s.backups.len(), extra);
            prop_assert!(s.failover.is_empty());
        }
    }
}

#[test]
fn rendition_kinds_are_not_mixed_up() {
    let m = master(
        "#EXTM3U\n#EXT-X-MEDIA:TYPE=SUBTITLES,GROUP-ID=\"s\",NAME=\"fr\",LANGUAGE=\"fr\",URI=\"s.m3u8\"\n#EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID=\"s\",NAME=\"x\",LANGUAGE=\"fr\",URI=\"a.m3u8\"\n#EXT-X-STREAM-INF:BANDWIDTH=1,AUDIO=\"s\"\nv.m3u8\n",
    );
    assert_eq!(
        select(&m, &Overrides::default()).unwrap().audio,
        Some(1),
        "a subtitle group of the same id is not audio"
    );
    let _ = Family::Av1;
}
