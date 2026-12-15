//! Patches of a finished init segment, in place: the turn of the picture
//! (`tkhd`'s matrix) and its pixel aspect ratio (`pasp`), which
//! `stream.mp4?rotate=` and `scale=` ask for as go2rtc 1.9.15 serves them
//! (D69). The segment is walked as the box tree it is - `moov`, each
//! `trak`, its `hdlr` for the handler, its `tkhd`, its first sample entry -
//! never searched for a four-letter word, so that a name that happens to be in
//! a parameter set or a track name cannot be patched in its place. Everything
//! is bounded and nothing indexes a slice: a segment that is not what the
//! writer makes is left as it is and the call says so.

/// Most boxes read in one level, and most levels followed: a segment of the
/// writer has a handful of each.
const MAX_BOXES: usize = 256;

/// The bytes of a VisualSampleEntry before its child boxes, after the
/// entry's own header (ISO/IEC 14496-12, 12.1.3).
const VISUAL_ENTRY_FIELDS: usize = 78;

/// Where `tkhd`'s matrix starts in the box's body: after the version and
/// flags, the times, the track and its duration, the reserved words, the layer,
/// the group, the volume and its reserved half; version 1 times are 64 bits.
const fn matrix_at(version: u8) -> usize {
    if version == 1 { 52 } else { 40 }
}

/// A box found in a buffer: where it starts, where its body starts and where
/// it ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Found {
    start: usize,
    body: usize,
    end: usize,
    kind: [u8; 4],
}

fn be32(buf: &[u8], at: usize) -> Option<u32> {
    let end = at.checked_add(4)?;
    Some(u32::from_be_bytes(buf.get(at..end)?.try_into().ok()?))
}

fn be64(buf: &[u8], at: usize) -> Option<u64> {
    let end = at.checked_add(8)?;
    Some(u64::from_be_bytes(buf.get(at..end)?.try_into().ok()?))
}

/// The boxes laid one after the other in `buf[from..to]`, at most
/// [`MAX_BOXES`]; reading stops at the first that does not fit.
fn boxes(buf: &[u8], from: usize, to: usize) -> Vec<Found> {
    let to = to.min(buf.len());
    let mut out = Vec::new();
    let mut at = from;
    while out.len() < MAX_BOXES && at < to {
        let Some(size) = be32(buf, at) else { break };
        let Some(kind) = at.checked_add(4).and_then(|k| buf.get(k..k.checked_add(4)?)).and_then(|k| k.try_into().ok())
        else {
            break;
        };
        let (header, size) = match size {
            0 => (8, to - at),
            1 => match be64(buf, at + 8).and_then(|large| usize::try_from(large).ok()) {
                Some(large) => (16, large),
                None => break,
            },
            small => (8, small as usize),
        };
        let Some(end) = at.checked_add(size).filter(|end| size >= header && *end <= to) else { break };
        out.push(Found { start: at, body: at + header, end, kind });
        at = end;
    }
    out
}

fn child(buf: &[u8], parent: Found, kind: &[u8; 4]) -> Option<Found> {
    boxes(buf, parent.body, parent.end).into_iter().find(|b| &b.kind == kind)
}

/// The `trak` boxes of the segment's `moov` whose handler is `vide`, each
/// with the boxes down to its first sample entry, parent first.
fn video_tracks(init: &[u8]) -> Vec<Vec<Found>> {
    let Some(moov) = boxes(init, 0, init.len()).into_iter().find(|b| &b.kind == b"moov") else { return Vec::new() };
    let mut out = Vec::new();
    for trak in boxes(init, moov.body, moov.end).into_iter().filter(|b| &b.kind == b"trak") {
        let path = (|| {
            let mdia = child(init, trak, b"mdia")?;
            let hdlr = child(init, mdia, b"hdlr")?;
            // version and flags, pre_defined, then the handler type.
            (init.get(hdlr.body.checked_add(8)?..hdlr.body.checked_add(12)?)? == b"vide").then_some(())?;
            let minf = child(init, mdia, b"minf")?;
            let stbl = child(init, minf, b"stbl")?;
            let stsd = child(init, stbl, b"stsd")?;
            // version and flags, the entry count, then the entries.
            let entry = *boxes(init, stsd.body.checked_add(8)?, stsd.end).first()?;
            Some(vec![moov, trak, mdia, minf, stbl, stsd, entry])
        })();
        out.extend(path);
    }
    out
}

/// The quarter turns `rotate=` reads, as go2rtc does: 0, 90, 180 or 270
/// degrees, and nothing else.
pub fn turn_is_supported(degrees: i64) -> bool {
    matches!(degrees, 0 | 90 | 180 | 270)
}

/// Sets the matrix of every video track's `tkhd` to a turn of `degrees`
/// (0, 90, 180, 270: the matrix of [`turn_is_supported`], which go2rtc writes
/// as [cos sin 0; -sin cos 0; 0 0 1]). Returns whether a video track was
/// patched; any other angle, or a segment with no video, changes nothing.
pub fn rotate(init: &mut [u8], degrees: i64) -> bool {
    if !turn_is_supported(degrees) {
        return false;
    }
    // 16.16 fixed point: 1.0 is 0x00010000, -1.0 is 0xFFFF0000.
    let (cos, sin): (u32, u32) = match degrees {
        90 => (0, 0x0001_0000),
        180 => (0xFFFF_0000, 0),
        270 => (0, 0xFFFF_0000),
        _ => (0x0001_0000, 0),
    };
    let tracks: Vec<Found> = video_tracks(init)
        .into_iter()
        .filter_map(|path| path.get(1).copied())
        .filter_map(|trak| child(init, trak, b"tkhd"))
        .collect();
    let mut patched = false;
    for tkhd in tracks {
        let Some(version) = init.get(tkhd.body).copied() else { continue };
        let at = tkhd.body + matrix_at(version);
        if at + 36 > tkhd.end {
            continue;
        }
        // a, b, u, c, d, v, x, y, w.
        let values: [u32; 9] = [cos, sin, 0, sin.wrapping_neg(), cos, 0, 0, 0, 0x4000_0000];
        for (i, value) in values.iter().enumerate() {
            if let Some(field) = init.get_mut(at + 4 * i..at + 4 * i + 4) {
                field.copy_from_slice(&value.to_be_bytes());
            }
        }
        patched = true;
    }
    patched
}

/// Sets the pixel aspect ratio of every video track to `x:y`: the `pasp` of
/// its sample entry, written when it is not there (go2rtc's writer always has
/// one; oxrtc's does not, so the box is added and every box around the entry
/// grows by its 16 bytes). Returns whether one was set; a zero side, or a
/// segment that is not the writer's, changes nothing.
pub fn pixel_aspect(init: &mut Vec<u8>, x: u32, y: u32) -> bool {
    if x == 0 || y == 0 {
        return false;
    }
    let mut set = false;
    // Each insertion moves what follows it, so the tracks are found again
    // after each; a track that already has the box is set in place.
    let mut done = 0;
    while let Some(path) = video_tracks(init).into_iter().nth(done) {
        let Some(entry) = path.last().copied() else { break };
        let Some(fields_end) = entry.body.checked_add(VISUAL_ENTRY_FIELDS).filter(|end| *end <= entry.end) else {
            done += 1;
            continue;
        };
        let children = boxes(init, fields_end, entry.end);
        // A walk that stops short of the entry's end met a box it could not
        // read: a `pasp` may lie beyond it, and one added here would be a
        // second. Such an entry is not the writer's: left as it is.
        if children.last().map_or(fields_end, |b| b.end) != entry.end {
            done += 1;
            continue;
        }
        let existing = children.into_iter().find(|b| &b.kind == b"pasp");
        match existing {
            Some(pasp) if pasp.end - pasp.start == 16 => {
                if let Some(field) = init.get_mut(pasp.body..pasp.body + 8) {
                    let (left, right) = field.split_at_mut(4);
                    left.copy_from_slice(&x.to_be_bytes());
                    right.copy_from_slice(&y.to_be_bytes());
                    set = true;
                }
            }
            Some(_) => {}
            None => {
                // Every enclosing box must carry its size in 32 bits.
                let sizes: Option<Vec<(usize, u32)>> = path
                    .iter()
                    .map(|b| {
                        let size = be32(init, b.start).filter(|s| *s >= 8)?;
                        Some((b.start, size.checked_add(16)?))
                    })
                    .collect();
                let Some(sizes) = sizes else {
                    done += 1;
                    continue;
                };
                let mut pasp = Vec::with_capacity(16);
                pasp.extend_from_slice(&16u32.to_be_bytes());
                pasp.extend_from_slice(b"pasp");
                pasp.extend_from_slice(&x.to_be_bytes());
                pasp.extend_from_slice(&y.to_be_bytes());
                init.splice(entry.end..entry.end, pasp);
                for (start, size) in sizes {
                    if let Some(field) = init.get_mut(start..start + 4) {
                        field.copy_from_slice(&size.to_be_bytes());
                    }
                }
                set = true;
            }
        }
        done += 1;
    }
    set
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::reader::read_init;
    use crate::track::tests::{aac, h264, h265};
    use crate::{Options, Writer};

    fn init_of(tracks: &[oxrtc_core::TrackInfo]) -> Vec<u8> {
        Writer::new(tracks, Options::default()).unwrap().init_segment().to_vec()
    }

    /// The matrix of the first video track's tkhd, read from the bytes.
    fn matrix(init: &[u8], handler: &[u8; 4]) -> [u32; 9] {
        let moov = boxes(init, 0, init.len()).into_iter().find(|b| &b.kind == b"moov").unwrap();
        for trak in boxes(init, moov.body, moov.end).into_iter().filter(|b| &b.kind == b"trak") {
            let hdlr = child(init, child(init, trak, b"mdia").unwrap(), b"hdlr").unwrap();
            if &init[hdlr.body + 8..hdlr.body + 12] != handler {
                continue;
            }
            let tkhd = child(init, trak, b"tkhd").unwrap();
            let at = tkhd.body + matrix_at(init[tkhd.body]);
            return std::array::from_fn(|i| be32(init, at + 4 * i).unwrap());
        }
        panic!("no {handler:?} track");
    }

    const IDENTITY: [u32; 9] = [0x0001_0000, 0, 0, 0, 0x0001_0000, 0, 0, 0, 0x4000_0000];

    #[test]
    fn a_quarter_turn_writes_go2rtcs_matrix_in_the_video_track_alone() {
        for (degrees, a, b, c, d) in [
            (0, 0x0001_0000, 0, 0, 0x0001_0000),
            (90, 0, 0x0001_0000, 0xFFFF_0000, 0),
            (180, 0xFFFF_0000, 0, 0, 0xFFFF_0000),
            (270, 0, 0xFFFF_0000, 0x0001_0000, 0),
        ] {
            let mut init = init_of(&[h264(), aac()]);
            let before = init.len();
            assert!(rotate(&mut init, degrees), "{degrees}");
            assert_eq!(init.len(), before, "the size does not change");
            assert_eq!(matrix(&init, b"vide"), [a, b, 0, c, d, 0, 0, 0, 0x4000_0000], "{degrees}");
            assert_eq!(matrix(&init, b"soun"), IDENTITY, "the sound track is not turned");
            // The segment still reads as one.
            assert_eq!(read_init(&init).unwrap().tracks.len(), 2);
        }
    }

    #[test]
    fn any_other_angle_changes_nothing() {
        let init = init_of(&[h264()]);
        for degrees in [-90, 1, 45, 91, 360, 450, i64::MAX, i64::MIN] {
            let mut copy = init.clone();
            assert!(!rotate(&mut copy, degrees), "{degrees}");
            assert_eq!(copy, init, "{degrees}");
        }
        let mut sound = init_of(&[aac()]);
        let before = sound.clone();
        assert!(!rotate(&mut sound, 90), "no video track");
        assert_eq!(sound, before);
    }

    #[test]
    fn the_pixel_aspect_is_added_to_the_sample_entry_and_every_box_around_it_grows() {
        for tracks in [vec![h264()], vec![h264(), aac()], vec![h265(), aac()], vec![aac(), h264()]] {
            let mut init = init_of(&tracks);
            let before = init.len();
            assert!(pixel_aspect(&mut init, 4, 3));
            assert_eq!(init.len(), before + 16);
            // Every box still ends where its parent says: the whole thing reads.
            let read = read_init(&init).unwrap();
            assert_eq!(read.tracks.len(), tracks.len());
            let at = init.windows(4).position(|w| w == b"pasp").unwrap();
            assert_eq!(&init[at - 4..at + 12], &[0, 0, 0, 16, b'p', b'a', b's', b'p', 0, 0, 0, 4, 0, 0, 0, 3][..]);
            // The configuration box that came before it is where it was.
            assert!(read.tracks.iter().any(|t| &t.handler == b"vide" && !t.config.is_empty()));
        }
    }

    #[test]
    fn a_pixel_aspect_already_there_is_set_in_place() {
        let mut init = init_of(&[h264()]);
        assert!(pixel_aspect(&mut init, 4, 3));
        let size = init.len();
        assert!(pixel_aspect(&mut init, 16, 9));
        assert_eq!(init.len(), size, "the second call adds nothing");
        let at = init.windows(4).position(|w| w == b"pasp").unwrap();
        assert_eq!(&init[at + 4..at + 12], &[0, 0, 0, 16, 0, 0, 0, 9][..]);
        assert_eq!(init.windows(4).filter(|w| *w == b"pasp").count(), 1);
    }

    #[test]
    fn a_zero_side_or_no_picture_adds_nothing() {
        let mut init = init_of(&[h264()]);
        let before = init.clone();
        assert!(!pixel_aspect(&mut init, 0, 3));
        assert!(!pixel_aspect(&mut init, 3, 0));
        assert_eq!(init, before);
        let mut sound = init_of(&[aac()]);
        let before = sound.clone();
        assert!(!pixel_aspect(&mut sound, 4, 3));
        assert_eq!(sound, before);
    }

    #[test]
    fn a_four_letter_word_in_the_media_is_not_a_box() {
        // go2rtc finds "vide" and "pasp" by searching the bytes; here a track
        // whose handler name holds them is not mistaken for the video one.
        let mut init = init_of(&[aac()]);
        let at = init.windows(12).position(|w| w == b"SoundHandler").unwrap();
        init.splice(at..at + 12, *b"vide-pasp-ab");
        let before = init.clone();
        assert!(!rotate(&mut init, 90));
        assert!(!pixel_aspect(&mut init.clone(), 4, 3));
        assert_eq!(init, before);
    }

    proptest::proptest! {
        /// Whatever the bytes, nothing panics and the length changes by 16 at most.
        #[test]
        fn any_bytes_are_survived(bytes in proptest::collection::vec(proptest::prelude::any::<u8>(), 0..400), x in 0u32.., y in 0u32..) {
            let mut turned = bytes.clone();
            let _ = rotate(&mut turned, 90);
            proptest::prop_assert_eq!(turned.len(), bytes.len());
            let mut stretched = bytes.clone();
            let _ = pixel_aspect(&mut stretched, x, y);
            proptest::prop_assert!(stretched.len() == bytes.len() || stretched.len() == bytes.len() + 16);
        }

        /// A real segment with a random byte flipped: still no panic, still the writer's length.
        #[test]
        fn a_flipped_byte_of_a_real_segment_is_survived(at in 0usize..2000, with in 0u8.., degrees in -400i64..400) {
            let mut init = init_of(&[h264(), aac()]);
            let at = at % init.len();
            init[at] = with;
            let before = init.len();
            let _ = rotate(&mut init, degrees);
            proptest::prop_assert_eq!(init.len(), before);
        }
    }

    #[test]
    fn a_damaged_segment_is_left_alone_and_never_panics() {
        let init = init_of(&[h264(), aac()]);
        for cut in 0..init.len() {
            let mut cutoff = init[..cut].to_vec();
            let _ = rotate(&mut cutoff, 90);
            let _ = pixel_aspect(&mut cutoff, 2, 1);
        }
        for at in 0..init.len() {
            let mut damaged = init.clone();
            damaged[at] ^= 0xff;
            let _ = rotate(&mut damaged, 270);
            let _ = pixel_aspect(&mut damaged, 2, 1);
        }
    }
}
