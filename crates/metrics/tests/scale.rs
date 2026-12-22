//! What a scrape costs at the size D122 decides gzip on: 5,000 RTSP
//! sessions, 500 SRT connections and 1,000 paths in MediaMTX's families.
//! Prints the sizes and times (run with `--nocapture`); asserts only bounds
//! loose enough to hold on a busy machine.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

use std::time::Instant;

use oxrtc_metrics::compat::{Input, Num, PathItem, Record, Section, render};
use oxrtc_metrics::query::Query;
use oxrtc_metrics::{Builder, Format, render as write};

fn session(section: Section, i: usize, values: &[&'static str]) -> Record {
    Record {
        section,
        id: format!(
            "{:08x}-{:04x}-4{:03x}-a{:03x}-{:012x}",
            i * 7919,
            i % 65_536,
            i % 4096,
            (i * 3) % 4096,
            i * 104_729
        ),
        path: format!("camera-{}", i % 1000),
        state: if i.is_multiple_of(5) { "publish" } else { "read" }.to_owned(),
        remote_addr: format!("192.168.{}.{}:{}", (i / 250) % 250, i % 250, 20_000 + i % 40_000),
        values: values.iter().map(|k| (*k, Num::Int((i as u64 + 1) * 1_234_567))).collect(),
    }
}

#[test]
fn a_large_page_is_made_in_one_pass_and_gzip_shrinks_it() {
    let rtsp = [
        "inbound_bytes",
        "inbound_rtp_packets",
        "inbound_rtp_packets_lost",
        "outbound_bytes",
        "outbound_rtp_packets",
        "outbound_rtcp_packets",
    ];
    let srt = ["packets_sent", "packets_received", "bytes_sent", "bytes_received", "packets_retrans"];
    let mut input = Input { enabled: vec![Section::RtspSession, Section::SrtConn], ..Input::default() };
    input.records.extend((0..5000).map(|i| session(Section::RtspSession, i, &rtsp)));
    input.records.extend((0..500).map(|i| session(Section::SrtConn, i, &srt)));
    input.paths.extend((0..1000).map(|i| PathItem {
        name: format!("camera-{i}"),
        ready: true,
        readers: vec!["rtspSession".into(); i % 5],
        inbound_bytes: i as u64 * 99_991,
        outbound_bytes: i as u64 * 7_777,
        inbound_frames_in_error: 0,
    }));

    let started = Instant::now();
    let mut b = Builder::new(200_000);
    render(&input, &Query::default(), &mut b);
    let page = b.finish();
    let built = started.elapsed();
    assert_eq!(page.losses.dropped, 0, "the cap holds a large page");
    let text = write(&page, Format::Prometheus);
    let written = started.elapsed();

    let rendered = oxrtc_metrics::cache::Rendered::new(Format::Prometheus.content_type(), text.clone(), page.losses);
    let zip_started = Instant::now();
    let gz = rendered.gzip().expect("a large page is worth compressing").len();
    let zipped = zip_started.elapsed();
    println!(
        "F21O2 scale: {} series -> {} bytes; built in {built:?}, written in {:?}; gzip {gz} bytes ({:.1}x) in {zipped:?}",
        page.families.iter().map(|f| f.series.len()).sum::<usize>(),
        text.len(),
        written - built,
        text.len() as f64 / gz as f64,
    );
    assert!(text.len() > 2_000_000, "a page of several MB: {}", text.len());
    assert!(gz * 4 < text.len(), "gzip makes it at least 4 times smaller");
    assert!(written.as_secs() < 20, "debug build, loaded machine: {written:?}");
}
