//! The feeder end to end on the public API: every input to every speaker
//! format with a 1 kHz tone, then loss, reorder, pauses, pacing and bounds.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

use std::time::Duration;

use bytes::Bytes;
use oxrtc_core::Codec;
use oxrtc_core::talk::{TalkFormat, TalkFrame};
use oxrtc_talk::codec::{Decoder, Encoder, InKind, input_spec, output_spec};
use oxrtc_talk::{Feeder, Settings};
use tokio::time::Instant;

const AMPLITUDE: f64 = 8000.0;

fn formats() -> Vec<TalkFormat> {
    vec![
        TalkFormat::new(Codec::Pcma, 8000, 1),
        TalkFormat::new(Codec::Pcmu, 8000, 1),
        TalkFormat::new(Codec::L16, 16_000, 1),
        TalkFormat::new(Codec::Opus, 48_000, 2),
        TalkFormat::new(Codec::G722, 8000, 1),
        TalkFormat::new(Codec::G726, 8000, 1),
    ]
}

fn sine(rate: u32, from: usize, count: usize, hz: f64) -> Vec<i16> {
    (from..from + count)
        .map(|i| ((i as f64 / f64::from(rate) * hz * std::f64::consts::TAU).sin() * AMPLITUDE) as i16)
        .collect()
}

/// `seconds` of a tone as the frames a sender of `format` makes, 20 ms each.
fn tone_frames(format: &TalkFormat, seconds: usize, hz: f64) -> Vec<TalkFrame> {
    let spec = output_spec(format).unwrap();
    let mut encoder = Encoder::new(&spec).unwrap();
    let frame = spec.rate as usize / 50;
    let step = i64::from(spec.clock) / 50;
    (0..seconds * 50)
        .map(|k| {
            let payload = encoder.encode(&sine(spec.rate, k * frame, frame, hz)).unwrap();
            TalkFrame::new(k as i64 * step, payload)
        })
        .collect()
}

/// What a speaker of `format` plays of `frames`, at the rate it decodes to.
fn play(format: &TalkFormat, frames: &[TalkFrame]) -> Vec<i16> {
    let mut spec = input_spec(format).unwrap();
    if spec.kind == InKind::Opus {
        spec.rate = 16_000;
    }
    let mut decoder = Decoder::new(&spec).unwrap();
    let mut out = Vec::new();
    for frame in frames {
        decoder.decode(&spec, &frame.payload, &mut out).unwrap();
    }
    out
}

fn rms(samples: &[i16]) -> f64 {
    (samples.iter().map(|&s| f64::from(s).powi(2)).sum::<f64>() / samples.len().max(1) as f64).sqrt()
}

/// The frames a line gives for `frames` sent at their own pace, and the
/// feeder, for its counters. Time is the caller's: `Instant` plus offsets.
fn run(
    input: &TalkFormat,
    speaker: &TalkFormat,
    frames: &[TalkFrame],
    settings: &Settings,
) -> (Vec<TalkFrame>, Feeder) {
    let mut feeder = Feeder::new(input, speaker, settings).unwrap();
    let start = Instant::now();
    let mut out = Vec::new();
    for (k, frame) in frames.iter().enumerate() {
        let now = start + Duration::from_millis(20) * k as u32;
        feeder.push(frame.clone(), now).unwrap();
        while let Some(frame) = feeder.pop(now).unwrap() {
            out.push(frame);
        }
    }
    let end = start + Duration::from_millis(20) * frames.len() as u32 + Duration::from_secs(1);
    feeder.poll(end).unwrap();
    while let Some(frame) = feeder.pop(end).unwrap() {
        out.push(frame);
    }
    (out, feeder)
}

#[test]
fn every_input_reaches_every_speaker_with_its_tone_intact() {
    let settings = Settings::default();
    let reference = AMPLITUDE / 2f64.sqrt();
    for input in formats() {
        let frames = tone_frames(&input, 2, 1000.0);
        for speaker in formats() {
            let (out, feeder) = run(&input, &speaker, &frames, &settings);
            let name = format!("{input} to {speaker}");
            let played = play(&speaker, &out);
            let rate = output_spec(&speaker).unwrap().rate as usize;
            // Whole 20 ms packets, at least what the sound is, less the filter's own delay.
            assert!((97..=100).contains(&out.len()), "{name}: {} packets", out.len());
            assert!(played.len() >= rate * 19 / 10, "{name}: {} samples", played.len());
            // 1 kHz within 1 dB of the source, away from the first and the last 100 ms.
            let middle = played.get(rate / 10..played.len() - rate / 10).unwrap();
            let db = 20.0 * (rms(middle) / reference).log10();
            assert!(db.abs() < 1.0, "{name}: {db:.2} dB");
            // No click at a packet join: no step bigger than the tone itself makes.
            let step = middle.windows(2).map(|w| (i32::from(w[1]) - i32::from(w[0])).abs()).max().unwrap();
            let ceiling = (AMPLITUDE * std::f64::consts::TAU * 1000.0 / rate as f64 * 1.5) as i32 + 600;
            assert!(step <= ceiling, "{name}: a step of {step} past {ceiling}");
            // The speaker's clock advances by exactly a packet each time.
            let spec = output_spec(&speaker).unwrap();
            for pair in out.windows(2) {
                assert_eq!(pair[1].pts - pair[0].pts, i64::from(spec.clock) / 50, "{name}");
            }
            assert_eq!(feeder.stats().concealed, 0, "{name}");
            assert!(feeder.stats().peak > 6000, "{name}: peak {}", feeder.stats().peak);
        }
    }
}

#[test]
fn a_live_line_adds_no_delay_beyond_a_packet() {
    // The packet leaves in the call that brings its sound, or the next one.
    let input = TalkFormat::new(Codec::Opus, 48_000, 2);
    let speaker = TalkFormat::new(Codec::Pcma, 8000, 1);
    let frames = tone_frames(&input, 1, 1000.0);
    let mut feeder = Feeder::new(&input, &speaker, &Settings::default()).unwrap();
    let start = Instant::now();
    let mut late = 0;
    for (k, frame) in frames.iter().enumerate() {
        let now = start + Duration::from_millis(20) * k as u32;
        feeder.push(frame.clone(), now).unwrap();
        if feeder.pop(now).unwrap().is_none() {
            late += 1;
        }
    }
    assert!(late <= 1, "{late} pushes gave no packet");
}

#[test]
fn a_lost_packet_is_made_up_and_the_clock_keeps_going() {
    for input in formats() {
        let mut frames = tone_frames(&input, 2, 440.0);
        frames.remove(40);
        let speaker = TalkFormat::new(Codec::Pcma, 8000, 1);
        let (out, feeder) = run(&input, &speaker, &frames, &Settings::default());
        assert_eq!(feeder.stats().concealed, 1, "{input}");
        assert!((98..=100).contains(&out.len()), "{input}: {}", out.len());
        for pair in out.windows(2) {
            assert_eq!(pair[1].pts - pair[0].pts, 160, "{input}: the speaker's clock has a hole");
        }
        assert_eq!(feeder.converter_stats().concealed, 1);
    }
}

#[test]
fn opus_conceals_with_the_codec_and_g711_with_silence() {
    let mut opus = tone_frames(&TalkFormat::new(Codec::Opus, 48_000, 2), 2, 440.0);
    let mut pcma = tone_frames(&TalkFormat::new(Codec::Pcma, 8000, 1), 2, 440.0);
    opus.remove(40);
    pcma.remove(40);
    let speaker = TalkFormat::new(Codec::L16, 8000, 1);
    let energy = |input: &TalkFormat, frames: &[TalkFrame]| {
        let (out, _) = run(input, &speaker, frames, &Settings::default());
        rms(play(&speaker, &out).get(40 * 160..41 * 160).unwrap())
    };
    let concealed = energy(&TalkFormat::new(Codec::Opus, 48_000, 2), &opus);
    let silent = energy(&TalkFormat::new(Codec::Pcma, 8000, 1), &pcma);
    assert!(concealed > 1000.0, "libopus carried the tone on: {concealed}");
    assert!(silent < 1.0, "G.711 has no concealment: {silent}");
}

#[test]
fn reordered_frames_come_out_as_if_in_order() {
    for input in formats() {
        let frames = tone_frames(&input, 1, 1000.0);
        let speaker = TalkFormat::new(Codec::L16, 16_000, 1);
        let (reference, _) = run(&input, &speaker, &frames, &Settings::default());
        let mut shuffled = frames.clone();
        shuffled.swap(10, 11);
        shuffled.swap(30, 32);
        let (out, feeder) = run(&input, &speaker, &shuffled, &Settings::default());
        assert_eq!(feeder.stats().concealed, 0, "{input}");
        assert_eq!(feeder.stats().late, 0, "{input}");
        assert_eq!(out.len(), reference.len(), "{input}");
        assert_eq!(out, reference, "{input}: out of order is not the same sound");
    }
}

#[test]
fn a_pause_jumps_the_clock_and_marks_the_next_packet() {
    let input = TalkFormat::new(Codec::Pcma, 8000, 1);
    let speaker = TalkFormat::new(Codec::Pcmu, 8000, 1);
    let mut frames = tone_frames(&input, 1, 1000.0);
    // The microphone was muted for 10 s: the clock went on, no frame was sent.
    for frame in frames.iter_mut().skip(25) {
        frame.pts += 80_000;
    }
    let (out, feeder) = run(&input, &speaker, &frames, &Settings::default());
    assert_eq!(feeder.stats().discontinuities, 1);
    assert_eq!(feeder.stats().concealed, 0, "a pause is not a loss");
    let marked: Vec<usize> = out.iter().enumerate().filter(|(_, f)| f.marker).map(|(i, _)| i).collect();
    assert_eq!(marked, vec![0, 25], "the first packet and the first after the pause");
    assert_eq!(out.get(25).unwrap().pts - out.get(24).unwrap().pts, 80_000 + 160);
}

#[test]
fn the_packet_follows_the_speakers_ptime() {
    let input = TalkFormat::new(Codec::Pcma, 8000, 1);
    let frames = tone_frames(&input, 1, 1000.0);
    // A Reolink-style speaker: 1024-byte packets of A-law, 128 ms.
    let (out, _) = run(&input, &TalkFormat::new(Codec::Pcma, 8000, 1).with_ptime(128), &frames, &Settings::default());
    assert!(
        out.iter().all(|f| f.payload.len() == 1024),
        "{:?}",
        out.iter().map(|f| f.payload.len()).collect::<Vec<_>>()
    );
    assert!(!out.is_empty());
    // maxptime holds a larger request down; a ptime the codec cannot take is 20 ms.
    let (out, _) = run(
        &input,
        &TalkFormat::new(Codec::Pcma, 8000, 1).with_ptime(60).with_max_ptime(40),
        &frames,
        &Settings::default(),
    );
    assert!(out.iter().all(|f| f.payload.len() == 320));
    let (out, _) = run(&input, &TalkFormat::new(Codec::Opus, 48_000, 2).with_ptime(60), &frames, &Settings::default());
    assert!(out.iter().all(|f| f.payload.len() < 400) && out.len() >= 48);
}

#[test]
fn volume_scales_the_sound_and_saturates() {
    let input = TalkFormat::new(Codec::L16, 16_000, 1);
    let speaker = TalkFormat::new(Codec::L16, 16_000, 1);
    let frames = tone_frames(&input, 1, 1000.0);
    let level = |volume: f32| {
        let (out, _) = run(&input, &speaker, &frames, &Settings { volume, ..Settings::default() });
        rms(&play(&speaker, &out))
    };
    let (half, one, loud) = (level(0.5), level(1.0), level(4.0));
    assert!((half / one - 0.5).abs() < 0.02, "{}", half / one);
    assert!(loud > one * 2.0 && loud <= 32_767.0, "{loud}");
    assert!(level(0.0) < 1.0);
}

#[tokio::test(start_paused = true)]
async fn a_file_decoded_faster_than_real_time_is_paced() {
    let input = TalkFormat::new(Codec::L16, 16_000, 1);
    let speaker = TalkFormat::new(Codec::Pcma, 8000, 1);
    let frames = tone_frames(&input, 3, 1000.0);
    let mut feeder = Feeder::new(&input, &speaker, &Settings::default()).unwrap();
    let start = Instant::now();
    for frame in frames {
        feeder.push(frame, start).unwrap();
    }
    // At once: the lead (200 ms, ten packets) and the first.
    let mut sent = 0;
    while feeder.pop(start).unwrap().is_some() {
        sent += 1;
    }
    assert!((10..=12).contains(&sent), "{sent} packets in a burst");
    // Then real time, as the line's task calls it: at each wake-up, a packet each 20 ms.
    let mut at = start;
    for second in 1..=2u32 {
        let mut now_sent = 0;
        for tick in 1..=50u32 {
            at = start + Duration::from_secs(u64::from(second - 1)) + Duration::from_millis(20) * tick;
            while feeder.pop(at).unwrap().is_some() {
                now_sent += 1;
            }
        }
        assert!((49..=51).contains(&now_sent), "second {second}: {now_sent} packets");
    }
    // The rest of the three seconds, in the last 0.8 s of them.
    let mut tail = 0;
    for tick in 1..=50u32 {
        at = start + Duration::from_secs(2) + Duration::from_millis(20) * tick;
        while feeder.pop(at).unwrap().is_some() {
            tail += 1;
        }
    }
    assert!((38..=40).contains(&tail), "{tail}");
    assert_eq!(feeder.wake_at(at), None, "idle until a frame is pushed");
}

#[test]
fn a_flood_is_bounded() {
    let input = TalkFormat::new(Codec::Opus, 48_000, 2);
    let speaker = TalkFormat::new(Codec::Pcma, 8000, 1);
    let frames = tone_frames(&input, 60, 1000.0);
    let mut feeder = Feeder::new(&input, &speaker, &Settings::default()).unwrap();
    let start = Instant::now();
    let mut peak = 0;
    // A minute of sound in one instant, never read.
    for frame in frames {
        feeder.push(frame, start).unwrap();
        peak = peak.max(feeder.held_bytes());
    }
    let stats = feeder.stats();
    assert!(stats.queue_depth <= 200, "{} packets queued", stats.queue_depth);
    assert!(stats.dropped_out > 2500, "the oldest were dropped and counted: {stats:?}");
    assert!(peak < 64 * 1024, "{peak} bytes held");
}

#[test]
fn what_is_not_sound_is_dropped_and_counted() {
    let input = TalkFormat::new(Codec::Opus, 48_000, 2);
    let speaker = TalkFormat::new(Codec::Pcma, 8000, 1);
    let mut feeder = Feeder::new(&input, &speaker, &Settings::default()).unwrap();
    let now = Instant::now();
    feeder.push(TalkFrame::new(0, Bytes::new()), now).unwrap();
    feeder.push(TalkFrame::new(960, vec![0x1B, 0x3F]), now).unwrap();
    feeder.push(TalkFrame::new(1920, vec![0; 70_000]), now).unwrap();
    feeder.poll(now + Duration::from_secs(1)).unwrap();
    assert_eq!(feeder.stats().dropped, 3);
    assert_eq!(feeder.stats().packets_out, 0);
    assert!(Feeder::new(&TalkFormat::new(Codec::Aac, 16_000, 1), &speaker, &Settings::default()).is_err());
    assert!(Feeder::new(&input, &TalkFormat::new(Codec::Pcma, 8000, 2), &Settings::default()).is_err());
}

#[test]
fn a_minute_with_five_percent_loss_and_reordering_stays_bounded() {
    let mut random = fastrand::Rng::with_seed(7);
    for input in formats() {
        let mut arrivals = tone_frames(&input, 60, 1000.0);
        let total = arrivals.len() as u64;
        arrivals.retain(|_| random.u32(0..100) >= 5);
        let lost = total - arrivals.len() as u64;
        // Now and then a frame is overtaken by one to three that follow it.
        for at in 0..arrivals.len().saturating_sub(4) {
            if random.u32(0..100) < 8 {
                arrivals.swap(at, at + random.usize(1..4));
            }
        }
        let speaker = TalkFormat::new(Codec::Pcma, 8000, 1);
        let mut feeder = Feeder::new(&input, &speaker, &Settings::default()).unwrap();
        let start = Instant::now();
        let (mut peak_held, mut out) = (0usize, 0u64);
        let mut now = start;
        for (slot, frame) in arrivals.into_iter().enumerate() {
            now = start + Duration::from_millis(20) * slot as u32;
            feeder.push(frame, now).unwrap();
            while feeder.pop(now).unwrap().is_some() {
                out += 1;
            }
            peak_held = peak_held.max(feeder.held_bytes());
        }
        // The tail: what waits for its time or for a missing frame, at the pace of the clock.
        for _ in 0..400 {
            now += Duration::from_millis(20);
            feeder.poll(now).unwrap();
            while feeder.pop(now).unwrap().is_some() {
                out += 1;
            }
        }
        let stats = feeder.stats();
        assert!(peak_held < 128 * 1024, "{input}: {peak_held} bytes held");
        assert_eq!(stats.queue_depth, 0, "{input}");
        // What was lost is made up and counted; a reordered frame that came in time costs nothing.
        assert!(stats.concealed >= lost * 8 / 10, "{input}: {lost} lost, {stats:?}");
        assert!(stats.concealed <= lost + stats.late + 5, "{input}: {lost} lost, {stats:?}");
        // The sound is the minute long, give or take the frames that missed their turn.
        let packets = i64::try_from(stats.packets_out).unwrap();
        assert!((2950..=3010).contains(&packets), "{input}: {packets} packets out, {stats:?}");
        assert_eq!(out, stats.packets_out - stats.dropped_out, "{input}");
    }
}
