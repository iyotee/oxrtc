use super::*;
use crate::builder::Builder;
use crate::query::Query;
use crate::text::Format;

fn page(input: &Input, query: &str) -> String {
    let mut b = Builder::new(20_000);
    render(input, &Query::parse(query).expect("query"), &mut b);
    String::from_utf8(crate::text::render(&b.finish(), Format::Prometheus)).expect("utf-8")
}

fn samples(text: &str) -> Vec<String> {
    text.lines().filter(|l| !l.starts_with('#') && !l.is_empty()).map(str::to_owned).collect()
}

fn rtsp(id: &str, path: &str, state: &str, bytes: u64) -> Record {
    Record {
        section: Section::RtspSession,
        id: id.into(),
        path: path.into(),
        state: state.into(),
        remote_addr: "10.0.0.1:5000".into(),
        values: vec![("inbound_bytes", Num::Int(bytes)), ("inbound_rtp_packets_jitter", Num::Float(0.5))],
    }
}

fn enabled(sections: &[Section]) -> Input {
    Input { enabled: sections.to_vec(), ..Input::default() }
}

#[test]
fn an_empty_server_has_the_zero_rows_with_no_labels() {
    let out = page(&enabled(&[Section::HlsSession, Section::SrtConn]), "");
    assert!(out.starts_with("# Paths\n# HELP paths "), "{out}");
    let lines = samples(&out);
    for want in [
        "paths 0",
        "paths_readers 0",
        "hls_sessions 0",
        "hls_sessions_outbound_bytes 0",
        "srt_conns 0",
        "srt_conns_ms_rtt 0",
    ] {
        assert!(lines.iter().any(|l| l == want), "{want} in {lines:?}");
    }
    assert!(!lines.iter().any(|l| l.starts_with("rtsp_")), "a section whose server is off is absent");
    assert!(out.contains("# The remoteAddr label is deprecated.\n"));
}

#[test]
fn a_session_row_has_its_labels_in_key_order_and_the_deprecated_copy() {
    let mut input = enabled(&[Section::RtspSession]);
    input.records.push(rtsp("b", "cam", "read", 7));
    input.records.push(rtsp("a", "cam", "publish", 9));
    let lines = samples(&page(&input, "type=rtsp_sessions"));
    let labels = "{id=\"a\",path=\"cam\",remoteAddr=\"10.0.0.1:5000\",state=\"publish\"}";
    assert!(lines.contains(&format!("rtsp_sessions{labels} 1")));
    assert!(lines.contains(&format!("rtsp_sessions_inbound_bytes{labels} 9")));
    assert!(lines.contains(&format!("rtsp_sessions_bytes_received{labels} 9")), "alias of the inbound bytes");
    assert!(lines.contains(&format!("rtsp_sessions_inbound_rtp_packets_jitter{labels} 0.5")));
    assert!(lines.contains(&format!("rtsp_sessions_rtp_packets_jitter{labels} 0.5")));
    assert!(lines.contains(&format!("rtsp_sessions_inbound_rtp_packets{labels} 0")), "a missing value is 0");
    assert_eq!(lines.len(), 2 * (13 + 10), "13 rows and 10 deprecated ones for each of two sessions");
}

#[test]
fn the_filter_picks_one_id_and_a_type_picks_one_section() {
    let mut input = enabled(&[Section::RtspSession, Section::SrtConn]);
    input.records.push(rtsp("a", "cam", "read", 1));
    input.records.push(rtsp("b", "cam", "read", 2));
    let one = samples(&page(&input, "rtsp_session=b"));
    assert!(one.iter().all(|l| l.contains("id=\"b\"") || l.starts_with("paths")), "{one:?}");
    assert!(!one.iter().any(|l| l.starts_with("srt_") || l.starts_with("paths")), "a filter of another section is off");
    let none = samples(&page(&input, "rtsp_session=zz"));
    assert!(none.is_empty(), "a filter that matches nothing writes no sample: {none:?}");
    assert!(samples(&page(&input, "type=bogus")).is_empty());
    assert!(samples(&page(&input, "type=paths")).iter().all(|l| l.starts_with("paths")));
}

#[test]
fn paths_count_their_readers_by_type() {
    let mut input = Input::default();
    input.paths.push(PathItem {
        name: "cam".into(),
        ready: true,
        readers: vec!["rtspSession".into(), "rtspSession".into(), "hlsMuxer".into()],
        inbound_bytes: 5,
        outbound_bytes: 6,
        inbound_frames_in_error: 1,
    });
    input.paths.push(PathItem { name: "idle".into(), ..PathItem::default() });
    let lines = samples(&page(&input, "type=paths"));
    for want in [
        "paths{name=\"cam\",state=\"ready\"} 1",
        "paths{name=\"idle\",state=\"notReady\"} 1",
        "paths_readers{name=\"cam\",readerType=\"rtspSession\",state=\"ready\"} 2",
        "paths_readers{name=\"cam\",readerType=\"hlsMuxer\",state=\"ready\"} 1",
        "paths_readers{name=\"idle\",readerType=\"\",state=\"notReady\"} 0",
        "paths_inbound_frames_in_error{name=\"cam\",state=\"ready\"} 1",
        "paths_bytes_received{name=\"cam\",state=\"ready\"} 5",
        "paths_bytes_sent{name=\"cam\",state=\"ready\"} 6",
    ] {
        assert!(lines.iter().any(|l| l == want), "{want} in {lines:?}");
    }
    assert_eq!(samples(&page(&input, "path=idle")).len(), 1 + 1 + 3 + 2);
}

#[test]
fn forward_destinations_appear_with_their_labels_or_as_zero_rows_on_request() {
    let mut input = Input::default();
    assert!(!page(&input, "").contains("forward_dests"));
    assert_eq!(samples(&page(&input, "type=forward_dests")), ["forward_dests 0", "forward_dests_outbound_bytes 0"]);
    assert!(samples(&page(&input, "type=forward_dests&path=x")).is_empty());
    input.forwards.push(ForwardItem {
        path: "cam".into(),
        id: "f1".into(),
        pos: 2,
        state: "running".into(),
        kind: "rtsp".into(),
        protocol: "rtsp".into(),
        outbound_bytes: 42,
    });
    let lines = samples(&page(&input, ""));
    let labels = "{id=\"f1\",path=\"cam\",pos=\"2\",protocol=\"rtsp\",state=\"running\",type=\"rtsp\"}";
    assert!(lines.contains(&format!("forward_dests{labels} 1")));
    assert!(lines.contains(&format!("forward_dests_outbound_bytes{labels} 42")));
    assert!(samples(&page(&input, "path=other")).is_empty());
}

#[test]
fn a_path_named_with_a_quote_cannot_break_the_page() {
    let mut input = enabled(&[Section::HlsMuxer]);
    input.records.push(Record {
        section: Section::HlsMuxer,
        id: "m".into(),
        path: "a\"b\nc".into(),
        state: String::new(),
        remote_addr: String::new(),
        values: vec![("outbound_bytes", Num::Int(3))],
    });
    let out = page(&input, "type=hls_muxers");
    assert!(out.contains("hls_muxers{name=\"a\\\"b\\nc\"} 1\n"), "{out}");
    assert!(out.contains("hls_muxers_bytes_sent{name=\"a\\\"b\\nc\"} 3\n"));
    assert_eq!(samples(&page(&input, "hls_muxer=a%22b%0Ac")).len(), 4, "an HLS muxer is asked for by its path");
}

#[test]
fn the_table_has_unique_names_and_each_section_its_rows() {
    let mut seen = std::collections::HashSet::new();
    let input = Input { enabled: Section::ALL.to_vec(), ..Input::default() };
    let out = page(&input, "");
    for line in samples(&out) {
        let name = line.split([' ', '{']).next().unwrap_or_default().to_owned();
        assert!(seen.insert(name.clone()), "{name} twice");
    }
    // 4 + 3 (paths) , every section has at least its presence row
    for s in Section::ALL {
        if s != Section::ForwardDests {
            assert!(seen.contains(s.type_name()), "{}", s.type_name());
        }
    }
    assert!(seen.contains("srt_conns_ms_rtt") && seen.contains("rtsps_sessions_inbound_bytes"));
}
