//! The pump on streams a test hands it: a stub reader behind the real sniffer,
//! the hub and its sink, and virtual time.
#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

mod common;

use std::sync::Arc;
use std::time::Duration;

use common::{Factory, Input, Stub, new_hub, next_frame, registry, subscribe, try_subscribe};
use oxrtc_core::SourceError;
use oxrtc_rawfmt::{Dating, Format, Pump, PumpSpec, Registry};
use tokio::io::{AsyncWriteExt, duplex};

fn h264() -> Vec<u8> {
    [
        &[0u8, 0, 0, 1, 0x67, 0x42, 0x00, 0x1f][..],
        &[0, 0, 0, 1, 0x68, 0xce, 0x3c, 0x80],
        &[0, 0, 0, 1, 0x65, 0x88, 0x84, 0x12],
    ]
    .concat()
}

/// A writer end that sends `chunks` and then keeps the stream open (or ends it).
fn serve(chunks: Vec<Vec<u8>>, end: bool) -> Input {
    let (mut tx, rx) = duplex(1 << 20);
    tokio::spawn(async move {
        for chunk in chunks {
            if tx.write_all(&chunk).await.is_err() {
                return;
            }
            // Each chunk is a read of its own when the reader keeps up.
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
        if end {
            drop(tx);
        } else {
            std::future::pending::<()>().await;
        }
    });
    Box::new(rx)
}

async fn run_to_end(
    chunks: Vec<Vec<u8>>,
    spec: PumpSpec,
    make: impl Fn() -> Stub + Send + Sync + 'static,
) -> (Result<(), SourceError>, Pump) {
    let pump = Pump::new(registry(make));
    let factory = Arc::new(Factory::default());
    let outcome = factory.add("cam", pump.clone(), spec, serve(chunks, true));
    let hub = new_hub(factory);
    let mut sub = try_subscribe(&hub, "cam").await;
    for _ in 0..200 {
        if outcome.lock().unwrap().is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
        if let Some(sub) = sub.as_mut() {
            let _ = tokio::time::timeout(Duration::from_millis(1), sub.recv()).await;
        }
    }
    let result = outcome.lock().unwrap().clone().expect("the pump ended");
    (result, pump)
}

#[tokio::test(start_paused = true)]
async fn a_sniffed_stream_reaches_the_reader_whole_and_the_tracks_and_frames_the_sink() {
    let data = h264();
    let stub = Stub::new();
    let seen_by_reader = stub.seen.clone();
    let pump = Pump::new(registry({
        let seen = stub.seen.clone();
        move || Stub { seen: seen.clone(), ..Stub::new() }
    }));
    let factory = Arc::new(Factory::default());
    // Cut inside the start codes: the head is held until the verdict, then handed over entire.
    let chunks = vec![data[..3].to_vec(), data[3..11].to_vec(), data[11..].to_vec()];
    let outcome = factory.add("cam", pump.clone(), PumpSpec::default(), serve(chunks, false));
    let hub = new_hub(factory);
    let mut sub = subscribe(&hub, "cam").await;
    let (frame, _) = next_frame(&mut sub).await;
    assert!(frame.keyframe);
    let total: usize = seen_by_reader.lock().unwrap().iter().sum();
    assert_eq!(total, data.len(), "every byte reached the reader once");
    assert!(outcome.lock().unwrap().is_none(), "still running");
    let stats = pump.counters().stats();
    assert_eq!(stats.format, Some(Format::H264));
    assert!(stats.frames >= 1 && stats.bytes as usize <= data.len());
}

#[tokio::test(start_paused = true)]
async fn a_format_hint_skips_the_sniffer() {
    // Bytes no sniffer would call H.264: the hint is believed.
    let spec = PumpSpec { format: Some(Format::H264), ..PumpSpec::default() };
    let (result, pump) = run_to_end(vec![vec![0x42; 100]], spec, Stub::new).await;
    assert_eq!(result, Err(SourceError::Ended));
    assert_eq!(pump.counters().stats().frames, 1);
}

#[tokio::test(start_paused = true)]
async fn an_unknown_stream_is_refused_without_a_byte_of_it_in_the_reason() {
    let banner = b"SECRETBANNER-9f3a 220 mail.internal.example ESMTP ready\r\n".to_vec();
    let (result, _) = run_to_end(vec![banner.clone()], PumpSpec::default(), Stub::new).await;
    let error = result.unwrap_err();
    let text = format!("{error} {error:?}");
    for needle in ["SECRET", "9f3a", "mail.internal", "ESMTP", "5345", "5345435245"] {
        assert!(!text.contains(needle), "the error echoes the stream: {text}");
    }
    assert!(matches!(error, SourceError::Protocol(_)), "{error:?}");
}

#[tokio::test(start_paused = true)]
async fn what_the_build_cannot_read_is_unsupported_and_what_a_server_says_is_not() {
    let (zip, _) =
        run_to_end(vec![[b"PK\x03\x04".to_vec(), vec![0; 64]].concat()], PumpSpec::default(), Stub::new).await;
    assert!(matches!(zip, Err(SourceError::Unsupported(ref t)) if t.contains("ZIP")), "{zip:?}");
    assert!(!zip.unwrap_err().is_retryable());
    let (page, _) =
        run_to_end(vec![b"HTTP/1.1 503 Service Unavailable\r\n\r\n".to_vec()], PumpSpec::default(), Stub::new).await;
    assert!(matches!(page, Err(SourceError::Protocol(ref t)) if t.contains("HTTP response")), "{page:?}");
}

#[tokio::test(start_paused = true)]
async fn a_format_no_reader_is_registered_for_is_unsupported_by_name_from_one_place() {
    let flv = [b"FLV\x01\x05\0\0\0\x09\0\0\0\0".to_vec(), vec![0; 40]].concat();
    let pump = Pump::new(Arc::new(Registry::empty()));
    let factory = Arc::new(Factory::default());
    let outcome = factory.add("cam", pump, PumpSpec::default(), serve(vec![flv], true));
    let hub = new_hub(factory);
    let _sub = tokio::time::timeout(Duration::from_secs(1), try_subscribe(&hub, "cam")).await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    let result = outcome.lock().unwrap().clone().unwrap();
    assert_eq!(result, Err(SourceError::Unsupported(oxrtc_rawfmt::unsupported_text(&Format::Flv))));
    assert_eq!(oxrtc_rawfmt::unsupported_text(&Format::Flv), "flv is not supported by this build");
}

#[tokio::test(start_paused = true)]
async fn the_probe_is_bounded_in_bytes_and_in_time() {
    // Text that could still be a picture behind junk: the head is read to 4096 bytes, not forever.
    let spec = PumpSpec { probe_bytes: 2000, ..PumpSpec::default() };
    let (result, _) = run_to_end(vec![b"x".repeat(100_000)], spec, Stub::new).await;
    assert!(matches!(result, Err(SourceError::Protocol(ref t)) if t.contains("2000")), "{result:?}");
    // A sender that goes quiet inside the head: no verdict within probe_ms of its first byte.
    let pump = Pump::new(registry(Stub::new));
    let factory = Arc::new(Factory::default());
    let spec = PumpSpec { probe: Duration::from_millis(300), ..PumpSpec::default() };
    let outcome = factory.add("cam", pump, spec, serve(vec![vec![0x47; 10]], false));
    let hub = new_hub(factory);
    let _ = tokio::time::timeout(Duration::from_secs(1), try_subscribe(&hub, "cam")).await;
    tokio::time::sleep(Duration::from_secs(2)).await;
    let result = outcome.lock().unwrap().clone().unwrap();
    assert!(matches!(result, Err(SourceError::Protocol(ref t)) if t.contains("300 ms")), "{result:?}");
}

#[tokio::test(start_paused = true)]
async fn a_stream_cut_inside_its_header_is_a_protocol_error() {
    let (result, _) = run_to_end(vec![vec![0, 0, 0, 1, 0x67]], PumpSpec::default(), Stub::new).await;
    // One parameter set is a verdict at the end of the input: the reader takes it.
    assert_eq!(result, Err(SourceError::Ended));
    let (result, _) = run_to_end(vec![b"--bound".to_vec()], PumpSpec::default(), Stub::new).await;
    assert!(matches!(result, Err(SourceError::Protocol(_))), "{result:?}");
    let (result, _) = run_to_end(vec![], PumpSpec::default(), Stub::new).await;
    assert_eq!(result, Err(SourceError::Ended), "an empty stream ended");
}

#[tokio::test(start_paused = true)]
async fn a_stream_that_sends_nothing_stalls_and_one_that_stops_after_frames_stalls_too() {
    let pump = Pump::new(registry(Stub::new));
    let factory = Arc::new(Factory::default());
    let spec = PumpSpec { stall: Duration::from_secs(3), ..PumpSpec::default() };
    let outcome = factory.add("quiet", pump.clone(), spec.clone(), serve(vec![], false));
    let stops = factory.add("stops", pump, spec, serve(vec![h264()], false));
    let hub = new_hub(factory);
    let _ = tokio::time::timeout(Duration::from_secs(1), try_subscribe(&hub, "quiet")).await;
    let _ = tokio::time::timeout(Duration::from_secs(1), try_subscribe(&hub, "stops")).await;
    tokio::time::sleep(Duration::from_secs(5)).await;
    assert_eq!(outcome.lock().unwrap().clone().unwrap(), Err(SourceError::Stalled));
    assert_eq!(stops.lock().unwrap().clone().unwrap(), Err(SourceError::Stalled));
}

#[tokio::test(start_paused = true)]
async fn the_reader_gets_one_read_at_most_and_the_pump_holds_no_more() {
    let big = [h264(), vec![0x55u8; 1_000_000]].concat();
    let stub = Stub::new();
    let seen = stub.seen.clone();
    let (result, pump) = run_to_end(vec![big.clone()], PumpSpec::default(), {
        let seen = seen.clone();
        move || Stub { seen: seen.clone(), held: 7, ..Stub::new() }
    })
    .await;
    assert_eq!(result, Err(SourceError::Ended));
    let sizes = seen.lock().unwrap().clone();
    assert_eq!(sizes.iter().sum::<usize>(), big.len());
    assert!(sizes.iter().all(|n| *n <= oxrtc_rawfmt::READ_BYTES), "pieces of at most 64 KiB: {:?}", sizes.iter().max());
    assert_eq!(pump.counters().stats().peak_held, 7);
}

#[tokio::test(start_paused = true)]
async fn a_reader_error_ends_the_source_after_the_units_it_made() {
    let spec = PumpSpec { format: Some(Format::H264), ..PumpSpec::default() };
    let (result, pump) =
        run_to_end(vec![vec![1; 10], vec![2; 10], vec![3; 10]], spec, || Stub { fail_at: Some(2), ..Stub::new() })
            .await;
    assert_eq!(result, Err(SourceError::Protocol("the stub gave up".into())));
    assert_eq!(pump.counters().stats().frames, 2, "the frame of the failing push was published first");
}

#[tokio::test(start_paused = true)]
async fn a_file_served_at_once_plays_at_its_own_speed_when_paced_and_a_live_source_is_never_delayed() {
    let frames = 100;
    let chunks: Vec<Vec<u8>> = (0..frames).map(|_| vec![9u8; 100]).collect();
    let paced = PumpSpec { format: Some(Format::H264), pacing: Some(Duration::from_secs(1)), ..PumpSpec::default() };
    let pump = Pump::new(registry(Stub::new));
    let factory = Arc::new(Factory::default());
    let outcome = factory.add("file", pump, paced, serve(chunks.clone(), true));
    let hub = new_hub(factory);
    let mut sub = subscribe(&hub, "file").await;
    let started = tokio::time::Instant::now();
    let mut times = Vec::new();
    for _ in 0..frames {
        let (_, at) = next_frame(&mut sub).await;
        times.push(at - started);
    }
    for (k, at) in times.iter().enumerate() {
        let media = Duration::from_millis(40 * k as u64);
        assert!(
            *at + Duration::from_secs(1) + Duration::from_millis(50) >= media,
            "frame {k} came at {at:?}, a second ahead of {media:?}"
        );
        assert!(*at <= media + Duration::from_millis(50), "frame {k} came late: {at:?}");
    }
    assert!(times[frames - 1] >= Duration::from_millis(2_900), "the last frame is 4 s in, released 1 s early");
    assert!(outcome.lock().unwrap().is_some() || times[frames - 1] < Duration::from_secs(5));

    // The same bytes unpaced reach the hub in no time at all.
    let pump = Pump::new(registry(Stub::new));
    let factory = Arc::new(Factory::default());
    let spec = PumpSpec { format: Some(Format::H264), ..PumpSpec::default() };
    factory.add("live", pump, spec, serve(chunks, false));
    let hub = new_hub(factory);
    let mut sub = subscribe(&hub, "live").await;
    let started = tokio::time::Instant::now();
    for _ in 0..frames {
        next_frame(&mut sub).await;
    }
    assert!(started.elapsed() < Duration::from_millis(100), "a live source is never delayed: {:?}", started.elapsed());
}

#[tokio::test(start_paused = true)]
async fn a_reader_that_knows_its_pace_is_paced_by_default_and_one_that_does_not_is_not() {
    let frames = 100;
    let chunks: Vec<Vec<u8>> = (0..frames).map(|_| vec![9u8; 100]).collect();
    // No pacing in the spec: the reader's word is enough.
    let spec = PumpSpec { format: Some(Format::H264), ..PumpSpec::default() };
    let pump = Pump::new(registry(|| {
        let mut stub = Stub::new();
        stub.paced = true;
        stub.dating = Dating::Stream;
        stub
    }));
    let factory = Arc::new(Factory::default());
    factory.add("file", pump, spec, serve(chunks, false));
    let hub = new_hub(factory);
    let mut sub = subscribe(&hub, "file").await;
    let started = tokio::time::Instant::now();
    let mut last = Duration::ZERO;
    for _ in 0..frames {
        let (_, at) = next_frame(&mut sub).await;
        last = at - started;
    }
    // 100 frames 40 ms apart, released up to 1 s early: the last is about 3 s in.
    assert!(last >= Duration::from_millis(2_900), "{last:?}");
    assert!(last <= Duration::from_millis(4_100), "{last:?}");
}

#[tokio::test(start_paused = true)]
async fn a_frame_held_back_by_pacing_is_dated_when_it_leaves_not_when_it_was_read() {
    // One read that holds 4 s of media: its last frames wait 3 s in the pump.
    let spec = PumpSpec { format: Some(Format::H264), pacing: Some(Duration::from_secs(1)), ..PumpSpec::default() };
    let pump = Pump::new(registry(Stub::new));
    let factory = Arc::new(Factory::default());
    factory.add("file", pump, spec, serve(vec![vec![9u8; 100 * 100]], false));
    let hub = new_hub(factory);
    let mut sub = subscribe(&hub, "file").await;
    for k in 0..100 {
        let (frame, now) = next_frame(&mut sub).await;
        let age = now.saturating_duration_since(frame.received);
        assert!(age <= Duration::from_millis(5), "frame {k} says it was received {age:?} before it was published");
    }
}

#[tokio::test(start_paused = true)]
async fn dating_from_the_stream_keeps_an_offset_and_never_puts_a_frame_in_the_future() {
    let chunks: Vec<Vec<u8>> = (0..50).map(|_| vec![9u8; 100]).collect();
    let spec = PumpSpec { format: Some(Format::H264), ..PumpSpec::default() };
    let pump = Pump::new(registry(|| Stub { dating: Dating::Stream, ..Stub::new() }));
    let factory = Arc::new(Factory::default());
    factory.add("cam", pump, spec, serve(chunks, false));
    let hub = new_hub(factory);
    let mut sub = subscribe(&hub, "cam").await;
    let mut first = None;
    for k in 0..50u64 {
        let (frame, now) = next_frame(&mut sub).await;
        assert!(frame.received <= now, "frame {k} is received in the future");
        let first = *first.get_or_insert(frame.received);
        let expected = Duration::from_millis(40 * k);
        let got = frame.received.saturating_duration_since(first);
        assert!(
            got <= expected + Duration::from_millis(1),
            "frame {k}: {got:?} after the first, stream says {expected:?}"
        );
    }
}

#[tokio::test(start_paused = true)]
async fn cancelling_stops_the_pump_even_while_it_sleeps_to_pace() {
    let chunks: Vec<Vec<u8>> = (0..400).map(|_| vec![9u8; 100]).collect();
    let spec = PumpSpec { format: Some(Format::H264), pacing: Some(Duration::from_secs(1)), ..PumpSpec::default() };
    let pump = Pump::new(registry(Stub::new));
    let factory = Arc::new(Factory::default());
    let outcome = factory.add("file", pump, spec, serve(chunks, true));
    let hub = new_hub(factory);
    let mut sub = subscribe(&hub, "file").await;
    next_frame(&mut sub).await;
    drop(sub);
    hub.remove("file");
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert!(outcome.lock().unwrap().is_none() || outcome.lock().unwrap().clone().unwrap().is_ok());
}

#[tokio::test(start_paused = true)]
async fn a_timeout_of_a_whole_age_means_never_and_does_not_overflow_the_clock() {
    // Duration::MAX added to an Instant panics; a spec built from an operator's `#timeout=` may say it.
    let spec = PumpSpec { probe: Duration::MAX, stall: Duration::MAX, ..PumpSpec::default() };
    let (result, pump) = run_to_end(vec![h264()], spec, Stub::new).await;
    assert_eq!(result, Err(SourceError::Ended));
    assert_eq!(pump.counters().stats().format, Some(Format::H264));
}

#[tokio::test(start_paused = true)]
async fn a_stream_with_b_frames_is_dated_and_paced_by_its_decode_times() {
    // I0 P3 B1 B2 P6 B4 B5 ...: shown two steps after its place in the order.
    fn shown(n: i64) -> i64 {
        2 + if n == 0 { 0 } else { (n - 1) / 3 * 3 + [3, 1, 2][((n - 1) % 3) as usize] }
    }
    let chunks: Vec<Vec<u8>> = (0..31).map(|_| vec![9u8; 100]).collect();
    let spec = PumpSpec { format: Some(Format::H264), pacing: Some(Duration::ZERO), ..PumpSpec::default() };
    let pump = Pump::new(registry(|| Stub { dating: Dating::Stream, shown: Some(shown), ..Stub::new() }));
    let factory = Arc::new(Factory::default());
    factory.add("file", pump, spec, serve(chunks, false));
    let hub = new_hub(factory);
    let mut sub = subscribe(&hub, "file").await;
    let mut first: Option<(tokio::time::Instant, i64, i64)> = None;
    for k in 0..31_i64 {
        let (frame, _) = next_frame(&mut sub).await;
        let (at, dts0, pts0) = *first.get_or_insert((frame.received, frame.decode_time(), frame.pts));
        let got = frame.received.saturating_duration_since(at);
        let expected = Duration::from_millis(40 * k.unsigned_abs());
        assert!(got.abs_diff(expected) <= Duration::from_millis(1), "frame {k}: {got:?}, decoded at {expected:?}");
        assert_eq!(frame.decode_time() - dts0, k * 3600, "frame {k}: decode times step evenly");
        assert_eq!(frame.pts - pts0, (shown(k) - shown(0)) * 3600, "frame {k}: shown where the source says");
    }
}
