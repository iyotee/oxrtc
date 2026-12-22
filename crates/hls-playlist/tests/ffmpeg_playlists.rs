//! The playlists FFmpeg 8.0.1 writes, read by [`oxrtc_hls_playlist::parse`] and
//! compared with what FFmpeg's own HLS demuxer does with them: the segments it
//! opens, in order, are the segments the parser lists, and the programs it
//! finds in a master are the variants the parser lists.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use oxrtc_hls_playlist::{KeyMethod, Limits, Master, Media, Overrides, Playlist, PlaylistType, parse, select};

#[path = "../../rtsp-server/tests/common/tools.rs"]
mod tools;

fn dir(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("hspl").join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn run(program: &Path, args: &[&str], cwd: &Path) -> std::process::Output {
    Command::new(program).args(args).current_dir(cwd).stdin(Stdio::null()).output().unwrap()
}

/// Four seconds of picture and sound into an HLS playlist in `cwd`.
fn encode(ffmpeg: &Path, cwd: &Path, hls: &[&str], playlist: &str) {
    let mut args = vec![
        "-v",
        "error",
        "-y",
        "-f",
        "lavfi",
        "-i",
        "testsrc=size=160x120:rate=25",
        "-f",
        "lavfi",
        "-i",
        "sine=frequency=440",
        "-t",
        "4",
        "-c:v",
        "libx264",
        "-preset",
        "ultrafast",
        "-g",
        "25",
        "-c:a",
        "aac",
    ];
    args.extend_from_slice(&["-f", "hls", "-hls_time", "1", "-hls_list_size", "0"]);
    args.extend_from_slice(hls);
    args.push(playlist);
    let out = run(ffmpeg, &args, cwd);
    assert!(out.status.success(), "{args:?}: {}", String::from_utf8_lossy(&out.stderr));
}

fn media_of(cwd: &Path, name: &str) -> Media {
    match parse(&std::fs::read(cwd.join(name)).unwrap(), &Limits::default()).unwrap() {
        Playlist::Media(m) => m,
        Playlist::Master(_) => panic!("{name} is a master"),
    }
}

fn master_of(cwd: &Path, name: &str) -> Master {
    match parse(&std::fs::read(cwd.join(name)).unwrap(), &Limits::default()).unwrap() {
        Playlist::Master(m) => m,
        Playlist::Media(_) => panic!("{name} is a media playlist"),
    }
}

/// The last path element of every `Opening '...' for reading` line of FFmpeg's
/// debug log, in order.
fn opened_by_ffmpeg(ffmpeg: &Path, cwd: &Path, playlist: &str) -> Vec<String> {
    let out =
        run(ffmpeg, &["-loglevel", "debug", "-allowed_extensions", "ALL", "-i", playlist, "-f", "null", "-"], cwd);
    let log = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{}", log.lines().rev().take(5).collect::<Vec<_>>().join("\n"));
    log.lines()
        .filter_map(|l| {
            let rest = l.split_once("Opening '")?.1;
            let name = rest.split_once("' for reading")?.0;
            // An encrypted segment is opened through the crypto protocol.
            let name = name.strip_prefix("crypto+").or_else(|| name.strip_prefix("crypto:")).unwrap_or(name);
            let name = name.split(['?', '#']).next()?;
            Some(name.rsplit(['/', '\\']).next()?.to_owned())
        })
        .collect()
}

fn dedup(mut list: Vec<String>) -> Vec<String> {
    list.dedup();
    list
}

/// FFmpeg opens exactly the segments the parser lists, in the same order.
fn assert_same_segments(ffmpeg: &Path, cwd: &Path, playlist: &str, media: &Media) {
    let ours: Vec<String> = dedup(media.segments.iter().map(|s| s.uri.clone()).collect());
    let listed: Vec<String> = media.segments.iter().map(|s| s.uri.clone()).collect();
    let theirs = dedup(opened_by_ffmpeg(ffmpeg, cwd, playlist).into_iter().filter(|n| listed.contains(n)).collect());
    assert_eq!(ours, theirs, "{playlist}");
}

fn tools_or_skip() -> Option<(PathBuf, PathBuf)> {
    Some((tools::ffmpeg()?, tools::ffprobe()?))
}

#[test]
fn a_transport_stream_vod_playlist_lists_what_ffmpeg_opens() {
    let Some((ffmpeg, _)) = tools_or_skip() else { return };
    let cwd = dir("ts_vod");
    encode(&ffmpeg, &cwd, &["-hls_playlist_type", "vod"], "out.m3u8");
    let m = media_of(&cwd, "out.m3u8");
    assert_eq!(m.playlist_type, Some(PlaylistType::Vod));
    assert!(m.endlist && m.target_duration.is_some_and(|t| t >= 1));
    assert!(m.segments.len() >= 3, "{:?}", m.segments.len());
    let seconds = m.duration_us() as f64 / 1e6;
    assert!((3.8..4.3).contains(&seconds), "{seconds}");
    assert_eq!(m.quirks.over_target, 0);
    assert_same_segments(&ffmpeg, &cwd, "out.m3u8", &m);
}

#[test]
fn a_fragmented_mp4_playlist_has_its_map() {
    let Some((ffmpeg, _)) = tools_or_skip() else { return };
    let cwd = dir("fmp4");
    encode(&ffmpeg, &cwd, &["-hls_playlist_type", "vod", "-hls_segment_type", "fmp4"], "out.m3u8");
    let m = media_of(&cwd, "out.m3u8");
    let map = m.segments.first().and_then(|s| s.map.clone()).expect("an EXT-X-MAP");
    assert!(m.segments.iter().all(|s| s.map.as_deref() == Some(&*map)));
    assert!(cwd.join(&map.uri).is_file());
    assert_same_segments(&ffmpeg, &cwd, "out.m3u8", &m);
    assert!(
        opened_by_ffmpeg(&ffmpeg, &cwd, "out.m3u8").contains(&map.uri),
        "FFmpeg reads the init section the map names"
    );
}

#[test]
fn a_single_file_playlist_has_byte_ranges_that_tile_the_file() {
    let Some((ffmpeg, _)) = tools_or_skip() else { return };
    let cwd = dir("single");
    encode(&ffmpeg, &cwd, &["-hls_playlist_type", "vod", "-hls_flags", "single_file"], "out.m3u8");
    let m = media_of(&cwd, "out.m3u8");
    let file = m.segments.first().map(|s| s.uri.clone()).unwrap();
    let size = std::fs::metadata(cwd.join(&file)).unwrap().len();
    let mut next = 0;
    for s in &m.segments {
        let r = s.byte_range.expect("a byte range");
        assert_eq!((s.uri.as_str(), r.offset), (file.as_str(), next), "the ranges follow one another");
        next = r.offset + r.length;
    }
    assert_eq!(next, size, "and cover the whole file");
    assert_same_segments(&ffmpeg, &cwd, "out.m3u8", &m);
}

#[test]
fn an_encrypted_playlist_names_its_key_and_iv() {
    let Some((ffmpeg, _)) = tools_or_skip() else { return };
    let cwd = dir("aes");
    std::fs::write(cwd.join("k.key"), [7u8; 16]).unwrap();
    std::fs::write(cwd.join("key.info"), "k.key\nk.key\n0123456789abcdef0123456789abcdef\n").unwrap();
    encode(&ffmpeg, &cwd, &["-hls_playlist_type", "vod", "-hls_key_info_file", "key.info"], "out.m3u8");
    let m = media_of(&cwd, "out.m3u8");
    for s in &m.segments {
        let key = s.keys.first().expect("a key");
        assert_eq!((&key.method, key.uri.as_deref()), (&KeyMethod::Aes128, Some("k.key")));
        assert_eq!(
            key.iv.map(|iv| iv.iter().map(|b| format!("{b:02x}")).collect::<String>()).as_deref(),
            Some("0123456789abcdef0123456789abcdef")
        );
    }
    assert!(opened_by_ffmpeg(&ffmpeg, &cwd, "out.m3u8").contains(&"k.key".to_owned()));
    assert_same_segments(&ffmpeg, &cwd, "out.m3u8", &m);
}

#[test]
fn dates_and_discontinuities_follow_the_segments() {
    let Some((ffmpeg, _)) = tools_or_skip() else { return };
    let cwd = dir("dates");
    encode(
        &ffmpeg,
        &cwd,
        &["-hls_playlist_type", "event", "-hls_flags", "program_date_time+independent_segments+discont_start"],
        "out.m3u8",
    );
    let m = media_of(&cwd, "out.m3u8");
    assert_eq!(m.playlist_type, Some(PlaylistType::Event));
    assert!(m.independent_segments);
    assert!(m.segments.first().is_some_and(|s| s.discontinuity), "discont_start marks the first segment");
    let dates: Vec<i64> = m.segments.iter().map(|s| s.program_date_time_us.expect("a date on every segment")).collect();
    for (pair, seg) in dates.windows(2).zip(&m.segments) {
        let step = pair[1] - pair[0];
        assert!((step - seg.duration_us as i64).abs() < 100_000, "{step} against {}", seg.duration_us);
    }
    assert_same_segments(&ffmpeg, &cwd, "out.m3u8", &m);
}

/// FFmpeg's variant bitrates (one per program) as it reports them.
fn programs_of(ffprobe: &Path, cwd: &Path, master: &str) -> Vec<u64> {
    let out = run(ffprobe, &["-v", "error", "-show_programs", "-of", "json", master], cwd);
    let json = String::from_utf8_lossy(&out.stdout);
    let mut found: Vec<u64> =
        json.split("\"variant_bitrate\": \"").skip(1).filter_map(|rest| rest.split('"').next()?.parse().ok()).collect();
    found.sort_unstable();
    found.dedup();
    found
}

fn encode_variants(ffmpeg: &Path, cwd: &Path, var_stream_map: &str, maps: &[&str]) {
    let mut args = vec![
        "-v",
        "error",
        "-y",
        "-f",
        "lavfi",
        "-i",
        "testsrc=size=160x120:rate=25",
        "-f",
        "lavfi",
        "-i",
        "sine=frequency=440",
        "-t",
        "3",
        "-filter_complex",
        "[0:v]split=2[v1][v2];[v2]scale=80:60[v2s];[1:a]asplit=2[a1][a2]",
        "-map",
        "[v1]",
        "-map",
        "[v2s]",
        "-map",
        "[a1]",
        "-map",
        "[a2]",
        "-c:v",
        "libx264",
        "-preset",
        "ultrafast",
        "-g",
        "25",
        "-b:v:0",
        "400k",
        "-b:v:1",
        "150k",
        "-c:a",
        "aac",
    ];
    args.extend_from_slice(maps);
    args.extend_from_slice(&[
        "-f",
        "hls",
        "-hls_time",
        "1",
        "-hls_list_size",
        "0",
        "-hls_playlist_type",
        "vod",
        "-master_pl_name",
        "master.m3u8",
        "-var_stream_map",
        var_stream_map,
        "out_%v.m3u8",
    ]);
    let out = run(ffmpeg, &args, cwd);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
}

#[test]
fn a_master_lists_the_programs_ffmpeg_finds_and_the_default_is_the_best() {
    let Some((ffmpeg, ffprobe)) = tools_or_skip() else { return };
    let cwd = dir("master");
    encode_variants(&ffmpeg, &cwd, "v:0,a:0 v:1,a:1", &[]);
    let m = master_of(&cwd, "master.m3u8");
    assert_eq!(m.variants.len(), 2);
    let mut ours: Vec<u64> = m.variants.iter().map(|v| v.bandwidth).collect();
    ours.sort_unstable();
    // FFmpeg repeats a variant's bitrate on every program it makes of it.
    assert_eq!(ours, programs_of(&ffprobe, &cwd, "master.m3u8"), "FFmpeg's programs are the variants");
    for v in &m.variants {
        let codecs = v.codecs.as_deref().unwrap();
        assert!(codecs.contains("avc1.") && codecs.contains("mp4a.40.2"), "{codecs}");
        assert!(v.resolution.is_some());
        assert_eq!(media_of(&cwd, &v.uri).quirks.over_target, 0);
    }
    let s = select(&m, &Overrides::default()).unwrap();
    let best = m.variants.iter().map(|v| v.typical_bandwidth()).max();
    assert_eq!(m.variants.get(s.variant).map(|v| v.typical_bandwidth()), best);
    assert!(s.audio.is_none(), "the sound is in the variant's own media");
    let low = select(&m, &Overrides::from_options([("bandwidth", "min")]).unwrap()).unwrap();
    assert_ne!(low.variant, s.variant);
}

#[test]
fn a_master_with_audio_groups_picks_the_default_language() {
    let Some((ffmpeg, _)) = tools_or_skip() else { return };
    let cwd = dir("groups");
    encode_variants(
        &ffmpeg,
        &cwd,
        "v:0,agroup:aud v:1,agroup:aud a:0,agroup:aud,language:eng,default:yes a:1,agroup:aud,language:fra",
        &[],
    );
    let m = master_of(&cwd, "master.m3u8");
    assert_eq!(m.variants.len(), 2);
    assert!(m.variants.iter().all(|v| v.audio.as_deref() == Some("group_aud")));
    let langs: Vec<_> = m.renditions.iter().map(|r| (r.language.clone().unwrap_or_default(), r.default)).collect();
    assert_eq!(langs, [("eng".to_owned(), true), ("fra".to_owned(), false)]);
    let s = select(&m, &Overrides::default()).unwrap();
    let audio = m.renditions.get(s.audio.expect("a demuxed audio rendition")).unwrap();
    assert_eq!(audio.language.as_deref(), Some("eng"));
    let fra = select(&m, &Overrides::from_options([("audio", "fra")]).unwrap()).unwrap();
    assert_eq!(m.renditions.get(fra.audio.unwrap()).and_then(|r| r.language.as_deref()), Some("fra"));
    let uri = audio.uri.as_deref().unwrap();
    assert!(media_of(&cwd, uri).segments.len() >= 2, "the rendition's own playlist reads");
}
