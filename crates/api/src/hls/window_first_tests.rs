use std::time::{Duration, SystemTime};

use bytes::Bytes;

use super::super::{Settings, Window};

fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}

fn picture(window: &mut Window, n: u64, gop: u64, end: Option<Duration>) {
    let at = ms(n * 40);
    window.push(
        vec![Bytes::from(vec![n as u8; 10])],
        true,
        n.is_multiple_of(gop),
        at,
        end,
        SystemTime::UNIX_EPOCH + at,
    );
}

fn sound(window: &mut Window, at: Duration) {
    window.push(vec![Bytes::from_static(b"snd")], false, true, at, None, SystemTime::UNIX_EPOCH + at);
}

#[test]
fn the_first_keyframe_is_a_segment_of_its_own_and_the_next_starts_at_it_again() {
    let mut window = Window::new(Settings::hls());
    window.new_init(true, None);
    // The owner's cameras: a keyframe every 6.4 s.
    picture(&mut window, 0, 160, None);
    // Complete at once: a first playlist has a segment to list.
    let first = window.segments().next().expect("a complete segment at the first keyframe");
    assert_eq!((first.msn, first.start, first.duration), (0, ms(0), ms(40)), "its own length");
    assert!(first.independent && first.parts.len() == 1 && first.parts[0].independent);
    assert_eq!(first.parts[0].bytes, Bytes::from(vec![0u8; 10]), "the keyframe alone");
    assert!(window.first_playlist_ready(false, false));
    let open = window.open().expect("the next one being written");
    assert_eq!((open.msn, open.start, open.independent), (1, ms(0), true), "from the same keyframe");
    for n in 1..200 {
        picture(&mut window, n, 160, None);
    }
    let segments: Vec<_> = window.segments().map(|s| (s.msn, s.start, s.duration)).collect();
    assert_eq!(segments, [(0, ms(0), ms(40)), (1, ms(0), ms(6400))]);
    let second = window.segment(1).unwrap();
    assert_eq!(second[0].slice(..10), Bytes::from(vec![0u8; 10]), "segment 1 starts with that keyframe");
    assert!(window.segments().chain(window.open()).all(|s| s.independent), "every segment starts at a keyframe");
    assert_eq!(window.longest(), ms(6400), "the group's length, not the keyframe's");
}

#[test]
fn the_container_s_end_gives_the_keyframe_s_own_length() {
    let mut window = Window::new(Settings::hls());
    window.new_init(true, None);
    picture(&mut window, 0, 25, Some(ms(33)));
    assert_eq!(window.segments().next().unwrap().duration, ms(33));
}

#[test]
fn a_part_target_is_still_read_from_the_camera_s_own_frames() {
    // Five pictures a second: parts of one picture, 200 ms, as without it.
    let mut window = Window::new(Settings::hls());
    window.new_init(true, None);
    for n in 0..30u64 {
        let at = ms(n * 200);
        window.push(vec![Bytes::from_static(b"p")], true, n % 5 == 0, at, None, SystemTime::UNIX_EPOCH + at);
    }
    assert_eq!(window.part_target(), ms(200));
}

#[test]
fn with_sound_first_it_waits_for_a_sound_frame_and_holds_it() {
    let mut window = Window::new(Settings::hls());
    window.new_init(true, None);
    window.set_form(true, true);
    picture(&mut window, 0, 160, None);
    assert!(window.segments().next().is_none(), "not listed before the sound");
    assert_eq!(window.size(), 10 + 10, "the copy waiting for its sound counts too");
    picture(&mut window, 1, 160, None);
    sound(&mut window, ms(10));
    let first = window.segments().next().expect("listed with its sound");
    assert_eq!(first.msn, 0);
    let part = &first.parts[0];
    assert_eq!(part.bytes.len(), 13, "the keyframe and the sound frame, not the next picture");
    assert_eq!(part.of(false), [Bytes::from_static(b"snd")]);
    assert_eq!(part.of(true), [Bytes::from(vec![0u8; 10])]);
    assert_eq!(window.size(), 10 + 10 + 13, "the window counts the keyframe's two copies");
    // The sound frame is in the first segment alone: a reader of both gets it once.
    picture(&mut window, 2, 160, None);
    picture(&mut window, 3, 160, None);
    picture(&mut window, 4, 160, None);
    let open = window.open().unwrap();
    assert_eq!(open.msn, 1);
    assert!(open.parts.iter().all(|p| p.other.is_empty()), "{:?}", open.parts);
}

#[test]
fn with_sound_first_and_no_sound_it_is_given_up_at_the_next_segment() {
    let mut window = Window::new(Settings::hls());
    window.new_init(true, None);
    window.set_form(true, true);
    for n in 0..40 {
        picture(&mut window, n, 25, None);
    }
    let numbers: Vec<u64> = window.segments().map(|s| s.msn).collect();
    assert_eq!(numbers, [1], "the camera's own first segment, as without it");
    // The copy given up is no longer counted: 40 pictures of 10 bytes.
    assert_eq!(window.size(), 40 * 10);
}

#[test]
fn only_the_first_segment_and_never_for_dash() {
    let mut window = Window::new(Settings::hls());
    window.new_init(true, None);
    for n in 0..50 {
        picture(&mut window, n, 25, None);
    }
    window.new_init(true, None);
    for n in 50..100 {
        picture(&mut window, n, 25, None);
    }
    let segments: Vec<_> = window.segments().map(|s| (s.msn, s.duration)).collect();
    assert_eq!(segments, [(0, ms(40)), (1, ms(1000)), (2, ms(1000)), (3, ms(1000))], "a new track list: none");
    let mut dash = Window::new(Settings::default());
    dash.new_init(true, None);
    for n in 0..50 {
        picture(&mut dash, n, 25, None);
    }
    let segments: Vec<_> = dash.segments().map(|s| (s.msn, s.start)).collect();
    assert_eq!(segments, [(0, ms(0))], "two segments of one start would be one `$Time$`");
}

#[test]
fn a_stream_with_no_video_or_a_first_frame_that_is_no_keyframe_has_none() {
    let mut sound_only = Window::new(Settings::hls());
    sound_only.new_init(false, None);
    sound_only.push(vec![Bytes::from_static(b"a")], true, true, ms(0), None, SystemTime::UNIX_EPOCH);
    assert!(sound_only.segments().next().is_none());
    let mut late = Window::new(Settings::hls());
    late.new_init(true, None);
    late.push(vec![Bytes::from_static(b"p")], true, false, ms(0), None, SystemTime::UNIX_EPOCH);
    late.push(vec![Bytes::from_static(b"k")], true, true, ms(40), None, SystemTime::UNIX_EPOCH);
    assert!(late.segments().next().is_none(), "armed once, at the first segment");
}

#[test]
fn mpeg_ts_with_sound_starts_hls_js_in_a_group_of_its_own_or_at_a_keyframe_part_with_sound() {
    // The keyframe's part without sound (FFmpeg's camera sends its sound five
    // frames a packet): hls.js must start in a complete segment of the
    // camera's own - after the first keyframe alone it loads no part until
    // the next segment completes.
    let mut window = Window::new(Settings::hls());
    window.new_init(true, None);
    window.set_form(true, true);
    picture(&mut window, 0, 25, None);
    sound(&mut window, ms(10));
    for n in 1..4 {
        picture(&mut window, n, 25, None);
    }
    assert!(window.only_first_alone());
    assert!(window.open().unwrap().parts.first().is_some_and(|p| p.other.is_empty()));
    assert!(!window.first_playlist_ready(true, true), "not at the first keyframe alone");
    for n in 4..28 {
        picture(&mut window, n, 25, None);
    }
    assert!(!window.only_first_alone());
    assert!(window.first_playlist_ready(true, true), "once a group of its own is complete");
    // The keyframe's part with sound: at the hold back, as without it.
    let mut window = Window::new(Settings::hls());
    window.new_init(true, None);
    window.set_form(true, true);
    picture(&mut window, 0, 25, None);
    sound(&mut window, ms(10));
    sound(&mut window, ms(30));
    for n in 1..4 {
        picture(&mut window, n, 25, None);
    }
    assert!(!window.first_playlist_ready(true, true), "the hold back not reached");
    for n in 4..8 {
        picture(&mut window, n, 25, None);
    }
    assert!(window.first_playlist_ready(true, true), "started at the keyframe's part, which holds sound");
}
