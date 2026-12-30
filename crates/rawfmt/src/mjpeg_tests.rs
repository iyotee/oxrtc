use super::*;
use crate::registry::Registry;
use crate::samples;

/// The sample picture with `tag` in its entropy data, so pictures differ.
fn picture(tag: u8) -> Vec<u8> {
    let mut data = samples::jpeg();
    data.insert(data.len() - 2, tag);
    data
}

fn part(picture: &[u8], length: bool) -> Vec<u8> {
    let length = if length { format!("Content-Length: {}\r\n", picture.len()) } else { String::new() };
    let head = format!("--ff\r\nContent-Type: image/jpeg\r\n{length}\r\n");
    [head.as_bytes(), picture, b"\r\n"].concat()
}

fn options(fps: Option<(u32, u32)>, max_frame_bytes: usize) -> ReaderOptions {
    ReaderOptions { fps, max_frame_bytes, ..ReaderOptions::default() }
}

fn read(format: Format, chunk: usize, options: &ReaderOptions, bytes: &[u8]) -> Result<Vec<Unit>, RawError> {
    let mut reader = Registry::builtin().build(&format, options)?;
    let mut out = Vec::new();
    for piece in bytes.chunks(chunk.max(1)) {
        reader.push(piece, &mut out)?;
    }
    reader.finish(&mut out);
    Ok(out)
}

fn pictures(units: &[Unit]) -> Vec<Vec<u8>> {
    units.iter().filter_map(|u| if let Unit::Frame(f) = u { Some(f.data.to_vec()) } else { None }).collect()
}

fn notes(units: &[Unit]) -> usize {
    units.iter().filter(|u| matches!(u, Unit::Note(_))).count()
}

const CHUNKS: [usize; 5] = [1, 3, 64, 1000, usize::MAX];

#[test]
fn a_sequence_gives_its_pictures_as_they_came_keyframes_under_one_track() {
    let bytes = [picture(1), picture(2), picture(3)].concat();
    for chunk in CHUNKS {
        let units = read(Format::Mjpeg, chunk, &options(None, 0), &bytes).unwrap();
        let [Unit::Tracks(tracks), rest @ ..] = units.as_slice() else { panic!("{units:?}") };
        assert_eq!((tracks.len(), tracks[0].codec, tracks[0].clock_rate), (1, Codec::Jpeg, 90_000));
        assert!(rest.iter().all(|u| matches!(u, Unit::Frame(f) if f.keyframe && f.track == 0)), "chunk {chunk}");
        assert_eq!(pictures(&units), [picture(1), picture(2), picture(3)], "chunk {chunk}");
    }
}

#[test]
fn junk_in_front_and_a_picture_cut_short_lose_exactly_that_picture() {
    let mut cut = picture(2);
    cut.truncate(cut.len() - 3);
    let bytes = [vec![0x5a; 1024], picture(1), cut, picture(3), picture(4)].concat();
    for chunk in CHUNKS {
        let units = read(Format::Mjpeg, chunk, &options(None, 0), &bytes).unwrap();
        assert_eq!(pictures(&units), [picture(1), picture(3), picture(4)], "chunk {chunk}");
    }
}

#[test]
fn a_picture_over_the_bound_is_dropped_and_counted() {
    let mut big = samples::jpeg();
    let at = big.len() - 2;
    big.splice(at..at, [0x22; 4000]);
    let bytes = [picture(1), big, picture(3)].concat();
    for chunk in CHUNKS {
        let units = read(Format::Mjpeg, chunk, &options(None, 2000), &bytes).unwrap();
        assert_eq!(pictures(&units), [picture(1), picture(3)], "chunk {chunk}");
        assert_eq!(notes(&units), 1, "chunk {chunk}");
    }
}

#[test]
fn a_stream_with_no_picture_within_the_bound_is_refused_whatever_the_cut() {
    let junk = [vec![0x5a; 3000], picture(1)].concat();
    for chunk in CHUNKS {
        let error = read(Format::Mjpeg, chunk, &options(None, 2000), &junk).unwrap_err();
        assert_eq!(error, RawError::Protocol("no JPEG picture within 2000 bytes".to_owned()), "chunk {chunk}");
        let near = [vec![0x5a; 1900], picture(1)].concat();
        let units = read(Format::Mjpeg, chunk, &options(None, 2000), &near).unwrap();
        assert_eq!(pictures(&units).len(), 1, "chunk {chunk}");
    }
}

#[test]
fn a_stream_joined_inside_a_large_picture_starts_at_the_next_one() {
    // The rest of a picture of 200 KB: more than the sniffer's window.
    let bytes = [vec![0x11; 200_000], vec![0xff, 0xd9], picture(1)].concat();
    let units = read(Format::Mjpeg, 65_536, &options(None, 0), &bytes).unwrap();
    assert_eq!(pictures(&units), [picture(1)]);
}

#[test]
fn parts_with_and_without_a_length_are_read_the_last_one_at_the_end() {
    for length in [true, false] {
        let bytes = [part(&picture(1), length), part(&picture(2), length), part(&picture(3), length)].concat();
        for chunk in CHUNKS {
            let units = read(Format::MultipartJpeg, chunk, &options(None, 0), &bytes).unwrap();
            assert_eq!(pictures(&units), [picture(1), picture(2), picture(3)], "length {length}, chunk {chunk}");
        }
    }
}

#[test]
fn a_part_cut_short_is_dropped_and_padding_after_the_end_goes() {
    let mut cut = picture(2);
    cut.truncate(cut.len() - 3);
    let padded = [picture(3), vec![0; 5]].concat();
    let text = b"--ff\r\nContent-Type: text/plain\r\nContent-Length: 2\r\n\r\nhi\r\n";
    let bytes = [part(&picture(1), true), part(&cut, true), text.to_vec(), part(&padded, true)].concat();
    for chunk in CHUNKS {
        let units = read(Format::MultipartJpeg, chunk, &options(None, 0), &bytes).unwrap();
        assert_eq!(pictures(&units), [picture(1), picture(3)], "chunk {chunk}");
        assert_eq!(notes(&units), 1, "chunk {chunk}");
    }
}

#[test]
fn nothing_after_the_closing_delimiter_is_read() {
    let bytes = [part(&picture(1), true), b"--ff--\r\n".to_vec(), vec![0x33; 100_000]].concat();
    let mut reader = Registry::builtin().build(&Format::MultipartJpeg, &options(None, 2000)).unwrap();
    let mut out = Vec::new();
    for piece in bytes.chunks(4096) {
        reader.push(piece, &mut out).unwrap();
    }
    reader.finish(&mut out);
    assert_eq!(pictures(&out), [picture(1)]);
    assert!(reader.held() < 5000);
}

#[tokio::test(start_paused = true)]
async fn a_rate_dates_and_paces_and_without_one_the_arrival_does() {
    let bytes = [picture(1), picture(2), picture(3)].concat();
    let mut reader = Registry::builtin().build(&Format::Mjpeg, &options(Some((25, 1)), 0)).unwrap();
    let mut out = Vec::new();
    reader.push(&bytes, &mut out).unwrap();
    let times: Vec<i64> = out.iter().filter_map(|u| if let Unit::Frame(f) = u { Some(f.pts) } else { None }).collect();
    assert_eq!(times, [0, 3600, 7200]);
    assert_eq!((reader.dating(), reader.paced()), (Dating::Stream, true));

    let mut reader = Registry::builtin().build(&Format::MultipartJpeg, &options(None, 0)).unwrap();
    let mut out = Vec::new();
    reader.push(&part(&picture(1), true), &mut out).unwrap();
    tokio::time::advance(std::time::Duration::from_millis(100)).await;
    reader.push(&part(&picture(2), true), &mut out).unwrap();
    let times: Vec<i64> = out.iter().filter_map(|u| if let Unit::Frame(f) = u { Some(f.pts) } else { None }).collect();
    assert_eq!(times, [0, 9000]);
    assert_eq!((reader.dating(), reader.paced()), (Dating::Arrival, false));
}

#[test]
fn a_rate_out_of_range_is_refused() {
    let error = read(Format::Mjpeg, 1, &options(Some((0, 1)), 0), &[]).unwrap_err();
    assert!(matches!(error, RawError::Protocol(text) if text.contains("#fps=")));
}
