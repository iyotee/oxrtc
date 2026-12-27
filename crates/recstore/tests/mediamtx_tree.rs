//! MediaMTX 1.21.3's own recordings (`fixtures/`, see their README), read.
#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

use std::path::{Path, PathBuf};
use std::time::{Duration, UNIX_EPOCH};

use oxrtc_recstore::{Container, Found, MTXI_LEN, Mtxi, PathTemplate, TimeZone, WalkLimits};

/// The fixtures were recorded one hour east of UTC.
fn zone() -> TimeZone {
    TimeZone::posix("CET-1").unwrap()
}

fn tree(container: Container) -> (PathTemplate, Vec<Found>) {
    let text = format!("{}/tests/fixtures/rec/%path/%Y-%m-%d_%H-%M-%S-%f_%z", env!("CARGO_MANIFEST_DIR"));
    let template = PathTemplate::parse(&text, container).unwrap();
    let (found, stats) = template.segments(None, &zone(), WalkLimits::default()).unwrap();
    assert_eq!((stats.errors, stats.links), (0, 0));
    (template, found)
}

fn of<'a>(found: &'a [Found], stream: &str) -> Vec<&'a Found> {
    found.iter().filter(|f| f.name.stream == stream).collect()
}

fn names(dir: &Path) -> Vec<PathBuf> {
    let mut names: Vec<PathBuf> = std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().path()).collect();
    names.sort();
    names
}

/// Every file of the tree is decoded, and encoding what was read gives
/// MediaMTX's own name back, byte for byte.
#[test]
fn every_name_is_read_and_written_back_as_mediamtx_wrote_it() {
    for (container, streams) in [(Container::Fmp4, &["h264aac", "mjpegg711"][..]), (Container::MpegTs, &["tsavc"][..])]
    {
        let (template, found) = tree(container);
        assert_eq!(found.len(), streams.len() * 2);
        for stream in streams {
            let segments = of(&found, stream);
            let on_disk = names(&template.root().join(stream));
            assert_eq!(segments.iter().map(|f| f.path.clone()).collect::<Vec<_>>(), on_disk, "{stream}");
            for segment in segments {
                let written = template.encode(stream, segment.name.start, &zone()).unwrap();
                assert_eq!(written, segment.path);
            }
        }
    }
}

/// The `mtxi` box of each fMP4 segment: one run a stream, numbered from 0, the
/// wall time the name's, the decode time moving with it (the first segment's is
/// not 0: it counts from before the first sample kept), and written back as the
/// same 52 bytes.
#[test]
fn the_mtxi_box_of_each_segment() {
    let (_, found) = tree(Container::Fmp4);
    let mut runs = Vec::new();
    for stream in ["h264aac", "mjpegg711"] {
        let mut previous: Option<(Mtxi, &Found)> = None;
        for (number, segment) in of(&found, stream).into_iter().enumerate() {
            let file = std::fs::read(&segment.path).unwrap();
            let mtxi = Mtxi::find(&file).unwrap();
            assert_eq!(mtxi.segment_number, number as u64, "{stream}");
            let at = file.windows(4).position(|w| w == b"mtxi").unwrap() - 4;
            assert_eq!(mtxi.to_box(), file[at..at + MTXI_LEN]);
            // The name holds the wall time to the microsecond, cut.
            let wall = UNIX_EPOCH + Duration::from_nanos(u64::try_from(mtxi.wall_ns).unwrap());
            let apart = wall.duration_since(segment.name.start).unwrap();
            assert!(apart < Duration::from_micros(1), "{stream}: {apart:?}");
            if let Some((first, started)) = previous {
                assert_eq!(mtxi.stream_id, first.stream_id, "{stream}: one run");
                // The two clocks move together.
                let media = Duration::from_nanos(u64::try_from(mtxi.dts_ns - first.dts_ns).unwrap());
                let walled = segment.name.start.duration_since(started.name.start).unwrap();
                assert!(media.abs_diff(walled) < Duration::from_millis(500), "{stream}: {media:?} {walled:?}");
            } else {
                runs.push(mtxi.stream_id);
            }
            previous = Some((mtxi, segment));
        }
    }
    assert_ne!(runs[0], runs[1], "two streams, two runs");
}
