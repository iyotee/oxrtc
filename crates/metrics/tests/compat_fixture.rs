//! The compatibility renderer against pages MediaMTX 1.21.3 itself wrote
//! (`tests/fixtures/mediamtx-1.21.3/`, recorded from the binary with FFmpeg
//! publishing and reading over RTSP, RTMP, SRT and HLS; the recipe is in
//! `fixtures/README.md`).
//!
//! Each page is read back into an [`Input`] and rendered again. Compared:
//! (a) the samples, line for line, when the input is the page's own; (b) the
//! metric names and label keys, when the input is the full page and the query
//! is the one the filtered page was recorded with (the numbers moved between
//! the two scrapes).

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

use std::collections::BTreeSet;
use std::fs;

use oxrtc_metrics::compat::{Input, Num, PathItem, Record, Section, render};
use oxrtc_metrics::query::Query;
use oxrtc_metrics::{Builder, Format, render as write};

const DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/mediamtx-1.21.3/");

fn fixture(name: &str) -> String {
    fs::read_to_string(format!("{DIR}{name}")).unwrap_or_else(|e| panic!("{name}: {e}"))
}

/// `(metric name, labels, value text)` of a sample line.
fn sample(line: &str) -> (String, Vec<(String, String)>, String) {
    let (head, value) = line.rsplit_once(' ').expect("a value");
    let Some((name, rest)) = head.split_once('{') else {
        return (head.to_owned(), Vec::new(), value.to_owned());
    };
    let inner = rest.strip_suffix('}').expect("closing brace");
    let labels = inner
        .split("\",")
        .map(|p| {
            let (k, v) = p.split_once("=\"").expect("a label");
            (k.to_owned(), v.trim_end_matches('"').to_owned())
        })
        .collect();
    (name.to_owned(), labels, value.to_owned())
}

fn lines(text: &str) -> Vec<&str> {
    text.lines().filter(|l| !l.is_empty() && !l.starts_with('#')).collect()
}

const PREFIXES: &[(&str, Section, &str)] = &[
    ("hls_sessions", Section::HlsSession, "HLS sessions"),
    ("hls_muxers", Section::HlsMuxer, "HLS muxers"),
    ("rtsp_conns", Section::RtspConn, "RTSP connections"),
    ("rtsp_sessions", Section::RtspSession, "RTSP sessions"),
    ("rtsps_conns", Section::RtspsConn, "RTSPS connections"),
    ("rtsps_sessions", Section::RtspsSession, "RTSPS sessions"),
    ("rtmp_conns", Section::RtmpConn, "RTMP connections"),
    ("rtmps_conns", Section::RtmpsConn, "RTMPS connections"),
    ("srt_conns", Section::SrtConn, "SRT connections"),
    ("webrtc_sessions", Section::WebrtcSession, "WebRTC sessions"),
    ("moq_sessions", Section::MoqSession, "MoQ sessions"),
];

fn label<'a>(labels: &'a [(String, String)], key: &str) -> &'a str {
    labels.iter().find(|(k, _)| k == key).map_or("", |(_, v)| v.as_str())
}

fn num(text: &str) -> Num {
    text.parse::<u64>().map_or_else(|_| Num::Float(text.parse().expect("a number")), Num::Int)
}

/// Reads a MediaMTX page into what the renderer is given.
fn read_back(text: &str) -> Input {
    let mut input = Input::default();
    for (_, section, title) in PREFIXES {
        if text.lines().any(|l| l == format!("# {title}")) {
            input.enabled.push(*section);
        }
    }
    for line in lines(text) {
        let (name, labels, value) = sample(line);
        if name.starts_with("paths") {
            read_path(&mut input, &name, &labels, &value);
            continue;
        }
        for (prefix, section, _) in PREFIXES {
            if name == *prefix && !labels.is_empty() {
                input.records.push(Record {
                    section: *section,
                    id: label(&labels, "id").to_owned(),
                    path: if *section == Section::HlsMuxer { label(&labels, "name") } else { label(&labels, "path") }
                        .to_owned(),
                    state: label(&labels, "state").to_owned(),
                    remote_addr: label(&labels, "remoteAddr").to_owned(),
                    values: Vec::new(),
                });
            }
        }
    }
    for line in lines(text) {
        let (name, labels, value) = sample(line);
        for (prefix, section, _) in PREFIXES {
            let Some(suffix) = name.strip_prefix(&format!("{prefix}_")) else {
                continue;
            };
            let key = if *section == Section::HlsMuxer { label(&labels, "name") } else { label(&labels, "id") };
            let suffix: &'static str = Box::leak(suffix.to_owned().into_boxed_str());
            for r in input.records.iter_mut().filter(|r| r.section == *section) {
                let mine = if *section == Section::HlsMuxer { &r.path } else { &r.id };
                if mine == key {
                    r.values.push((suffix, num(&value)));
                }
            }
        }
    }
    input
}

fn read_path(input: &mut Input, name: &str, labels: &[(String, String)], value: &str) {
    let path = label(labels, "name");
    if name == "paths" && !labels.is_empty() {
        input.paths.push(PathItem {
            name: path.to_owned(),
            ready: label(labels, "state") == "ready",
            ..PathItem::default()
        });
        return;
    }
    let Some(item) = input.paths.iter_mut().find(|p| p.name == path) else {
        return;
    };
    let n = value.parse::<u64>().unwrap_or(0);
    match name {
        "paths_readers" => {
            for _ in 0..n {
                item.readers.push(label(labels, "readerType").to_owned());
            }
        }
        "paths_inbound_bytes" => item.inbound_bytes = n,
        "paths_outbound_bytes" => item.outbound_bytes = n,
        "paths_inbound_frames_in_error" => item.inbound_frames_in_error = n,
        _ => {}
    }
}

fn rendered(input: &Input, query: &str) -> String {
    let mut b = Builder::new(20_000);
    render(input, &Query::parse(query).expect("query"), &mut b);
    String::from_utf8(write(&b.finish(), Format::Prometheus)).expect("utf-8")
}

fn full_ids() -> Vec<(&'static str, String)> {
    let full = read_back(&fixture("scrape-full.txt"));
    let first = |s: Section| {
        full.records
            .iter()
            .find(|r| r.section == s)
            .map(|r| if s == Section::HlsMuxer { r.path.clone() } else { r.id.clone() })
            .expect("a record")
    };
    vec![
        ("rtsp_session", first(Section::RtspSession)),
        ("rtmp_conn", first(Section::RtmpConn)),
        ("srt_conn", first(Section::SrtConn)),
        ("hls_session", first(Section::HlsSession)),
        ("hls_muxer", first(Section::HlsMuxer)),
    ]
}

/// (fixture, query) pairs: the queries `record_fixture.py` sent.
fn recorded() -> Vec<(String, String)> {
    let ids = full_ids();
    let id = |k: &str| ids.iter().find(|(n, _)| *n == k).map(|(_, v)| v.clone()).expect("id");
    let mut out: Vec<(String, String)> = [
        ("scrape-empty.txt", ""),
        ("scrape-empty-forward.txt", "type=forward_dests"),
        ("scrape-empty-filter-path.txt", "path=nope"),
        ("scrape-full.txt", ""),
        ("scrape-q-path-cam.txt", "path=cam"),
        ("scrape-q-type-bogus.txt", "type=bogus"),
        ("scrape-q-type-forward.txt", "type=forward_dests"),
        ("scrape-q-type-hls-sessions.txt", "type=hls_sessions"),
        ("scrape-q-type-paths.txt", "type=paths"),
        ("scrape-q-type-rtsp-sessions.txt", "type=rtsp_sessions"),
        ("scrape-q-rtsp_session-nomatch.txt", "rtsp_session=nomatch"),
    ]
    .iter()
    .map(|(f, q)| ((*f).to_owned(), (*q).to_owned()))
    .collect();
    for key in ["rtsp_session", "rtmp_conn", "srt_conn", "hls_session", "hls_muxer"] {
        out.push((format!("scrape-q-{key}.txt"), format!("{key}={}", id(key))));
    }
    out
}

#[test]
fn every_recorded_page_is_written_again_sample_for_sample() {
    for (file, query) in recorded() {
        let page = fixture(&file);
        let want: BTreeSet<&str> = lines(&page).into_iter().collect();
        let input = read_back(&page);
        let got_text = rendered(&input, &query);
        let got: BTreeSet<&str> = lines(&got_text).into_iter().collect();
        assert_eq!(want.difference(&got).collect::<Vec<_>>(), Vec::<&&str>::new(), "{file} ({query}): missing");
        assert_eq!(got.difference(&want).collect::<Vec<_>>(), Vec::<&&str>::new(), "{file} ({query}): extra");
    }
}

fn keys(text: &str) -> BTreeSet<String> {
    lines(text)
        .into_iter()
        .map(|l| {
            let (name, labels, _) = sample(l);
            let mut ks: Vec<String> = labels.into_iter().map(|(k, _)| k).collect();
            ks.sort();
            format!("{name}{{{}}}", ks.join(","))
        })
        .collect()
}

#[test]
fn a_filter_keeps_the_names_and_label_keys_the_recorded_page_has() {
    let full = read_back(&fixture("scrape-full.txt"));
    for (file, query) in recorded() {
        if file == "scrape-empty.txt" || file.starts_with("scrape-empty-") || file == "scrape-full.txt" {
            continue;
        }
        let want = keys(&fixture(&file));
        let got = keys(&rendered(&full, &query));
        assert_eq!(want, got, "{file} ({query})");
    }
}

#[test]
fn the_full_page_carries_every_family_mediamtx_wrote() {
    let full = fixture("scrape-full.txt");
    let ours = keys(&rendered(&read_back(&full), ""));
    let theirs = keys(&full);
    assert_eq!(theirs.difference(&ours).collect::<Vec<_>>(), Vec::<&String>::new());
    assert!(theirs.len() > 100, "the page is the whole of MediaMTX's: {}", theirs.len());
}

/// For the independent readers (`prometheus_client`'s two parsers and
/// `promtool check metrics`): with `OXRTC_METRICS_DUMP=<dir>` set, writes the
/// full page in both formats, and a page of oxrtc's own families with
/// awkward labels and a histogram. Does nothing otherwise.
#[test]
fn pages_for_the_external_readers() {
    let Ok(dir) = std::env::var("OXRTC_METRICS_DUMP") else {
        return;
    };
    fs::create_dir_all(&dir).unwrap();
    let full = read_back(&fixture("scrape-full.txt"));
    let mut b = Builder::new(20_000);
    render(&full, &Query::default(), &mut b);
    let page = b.finish();
    fs::write(format!("{dir}/compat.prom.txt"), write(&page, Format::Prometheus)).unwrap();
    fs::write(format!("{dir}/compat.om.txt"), write(&page, Format::OpenMetrics)).unwrap();

    let mut own = Builder::new(1000);
    own.counter_since(
        "oxrtc_source_frames_total",
        "Frames read from a source.",
        &[("stream", "cam \"1\"\nnext\\")],
        12_345,
        1_700_000_000.0,
    );
    own.counter_f("oxrtc_cpu_seconds_total", "CPU time used.", &[], 12.5);
    own.gauge("oxrtc_streams", "Streams configured.", &[], 3);
    own.gauge_f(
        "oxrtc_last_frame_age_seconds",
        "Seconds since the last frame.",
        &[("stream", "caf\u{e9} \u{1f600}")],
        0.25,
    );
    let mut h = oxrtc_metrics::Histogram::new(&[0.005, 0.05, 0.5, 5.0]).unwrap();
    for v in [0.001, 0.02, 0.02, 0.3, 7.0] {
        h.observe(v);
    }
    own.histogram(
        "oxrtc_api_request_duration_seconds",
        "API request latency by route template.",
        &[("route", "/api/streams")],
        &h,
    );
    own.account_for_losses();
    let page = own.finish();
    fs::write(format!("{dir}/own.prom.txt"), write(&page, Format::Prometheus)).unwrap();
    fs::write(format!("{dir}/own.om.txt"), write(&page, Format::OpenMetrics)).unwrap();
}
