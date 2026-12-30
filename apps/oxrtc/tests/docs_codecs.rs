//! `docs/CODECS.md` held to the code (F30 CDC3): the codec matrix has a row
//! for every codec of `Codec::ALL`, no cell says `done` where the crate behind
//! the column says it does not carry the codec, no cell says `no` where it
//! does, and every `lane(...)` names a lane the ROADMAP lists. The two tables
//! of the reference servers have the same rows and columns, each cell in the
//! grammar of the document (`done`, `no(reason)`, `lane(ID)`, `n/a`,
//! `measure(ID)`).
//!
//! A lane that carries a codec on a new path flips its cell in the same commit
//! as its code: this test fails when it forgets, and when it does flip it in a
//! column no crate answers for yet (RTMP, recording, SRT, MoQ, WHIP) it adds the
//! crate's answer to [`expected`] first.
//!
//! `OXRTC_CODECS_PRINT=1 cargo test -p oxrtc --test docs_codecs print -- --nocapture`
//! prints the oxrtc table as the crates answer it.
#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

use std::path::PathBuf;

use oxrtc_api::{Output, serves};
use oxrtc_core::{Carry, Codec, MediaKind};

/// The columns of the three tables, after the codec's own.
const COLUMNS: [&str; 16] = [
    "RTSP in",
    "RTSP out",
    "RTSP publish",
    "WebRTC out",
    "WebRTC pull in",
    "WHIP in",
    "MSE, stream.mp4",
    "HLS fMP4",
    "HLS TS",
    "TS in",
    "TS out",
    "RTMP, FLV",
    "Recording",
    "SRT",
    "MoQ",
    "Derived",
];

/// What the code says of one cell.
#[derive(Debug, Clone, Copy)]
enum Expect {
    /// A crate answers: `done` exactly when it carries the codec.
    Held(Carry),
    /// No crate answers yet: the cell is this lane's, and is not `done`.
    Lane(&'static str),
}

fn both(first: Carry, second: Carry) -> Carry {
    if first.is_yes() { second } else { first }
}

fn either(first: Carry, second: Carry) -> Carry {
    if first.is_yes() { first } else { second }
}

fn expected(codec: Codec) -> [Expect; 16] {
    use Expect::{Held, Lane};
    let peer = oxrtc_webrtc::peer_accepts(codec);
    let ts = oxrtc_mpegts::carries(codec);
    let pass = matches!(codec, Codec::PassVideo | Codec::PassAudio | Codec::PassData);
    let containers = either(oxrtc_mp4::carries(codec), ts);
    let later = |lane| if pass || codec == Codec::Klv { Held(Carry::No("relayed over RTSP only")) } else { Lane(lane) };
    [
        Held(both(oxrtc_rtsp_client::carries(codec), oxrtc_depacketize::carries(codec))),
        Held(oxrtc_rtsp_server::carries(codec)),
        Held(oxrtc_rtsp_server::accepts_publish(codec)),
        Held(oxrtc_webrtc::carries(codec)),
        Held(peer),
        if peer.is_yes() { Lane("F11") } else { Held(peer) },
        Held(both(serves(Output::StreamMp4, codec), serves(Output::Mse, codec))),
        Held(serves(Output::HlsFmp4, codec)),
        Held(serves(Output::HlsTs, codec)),
        Held(oxrtc_mpegts::reads(codec)),
        Held(serves(Output::StreamTs, codec)),
        later("F10"),
        if containers.is_yes() { Lane("F19") } else { Held(containers) },
        if ts.is_yes() { Lane("F15") } else { Held(ts) },
        later("F36"),
        // The derived H.264 (D57, CDC5) reads the camera over the RTSP relay, so
        // a picture codec is derived exactly when the relay serves it; the
        // sound's is CDC6's.
        match (codec, codec.kind()) {
            (Codec::H264, _) => Held(Carry::No("the derived picture is H.264 itself")),
            (_, MediaKind::Video) if oxrtc_core::video_fallback::TRANSCODED.contains(&codec) => {
                match oxrtc_rtsp_server::carries(codec) {
                    Carry::Yes => Held(Carry::Yes),
                    _ if matches!(codec, Codec::Mpeg4Video | Codec::Mpeg12Video) => Lane("MPG4"),
                    _ => Lane("WEB4"),
                }
            }
            (Codec::PassVideo | Codec::PassAudio | Codec::PassData, _) => {
                Held(Carry::No("an encoding oxrtc cannot decode"))
            }
            (_, MediaKind::Data) => Held(Carry::No("no picture or sound to derive")),
            (_, MediaKind::Video) => Held(Carry::No("no derivation for this picture")),
            (_, MediaKind::Audio) => Lane("CDC6"),
        },
    ]
}

fn workspace_file(parts: &[&str]) -> String {
    let path: PathBuf = [env!("CARGO_MANIFEST_DIR"), "..", ".."].iter().chain(parts).collect();
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display())).replace("\r\n", "\n")
}

/// One cell of a table.
#[derive(Debug, PartialEq, Eq)]
enum Cell {
    Done,
    No(String),
    Lane(String),
    Na,
    Measure(String),
}

fn cell_of(text: &str) -> Cell {
    let text = text.trim();
    let inside = |prefix: &str| text.strip_prefix(prefix).and_then(|rest| rest.strip_suffix(')')).map(str::to_owned);
    match text {
        "done" => Cell::Done,
        "n/a" => Cell::Na,
        _ => {
            if let Some(reason) = inside("no(") {
                assert!(!reason.trim().is_empty(), "`no()` with no reason");
                Cell::No(reason)
            } else if let Some(id) = inside("lane(") {
                Cell::Lane(id)
            } else if let Some(id) = inside("measure(") {
                Cell::Measure(id)
            } else {
                panic!("`{text}` is not a cell: done, no(reason), lane(ID), n/a or measure(ID)")
            }
        }
    }
}

/// The rows of the table under the heading that starts with `heading`: the
/// codec's name and its cells.
fn table(page: &str, heading: &str) -> Vec<(String, Vec<Cell>)> {
    let mut lines = page.lines().skip_while(|line| !line.starts_with(heading)).skip(1);
    let header: Vec<&str> = lines
        .by_ref()
        .find(|line| line.starts_with('|'))
        .unwrap_or_else(|| panic!("no table under {heading}"))
        .trim_matches('|')
        .split('|')
        .map(str::trim)
        .collect();
    let mut want = vec!["Codec"];
    want.extend(COLUMNS);
    assert_eq!(header, want, "{heading}: the columns");
    lines
        .skip(1)
        .take_while(|line| line.starts_with('|'))
        .map(|line| {
            let cells: Vec<&str> = line.trim_matches('|').split('|').map(str::trim).collect();
            assert_eq!(cells.len(), 17, "{heading}: a row has a codec and sixteen cells: {line}");
            (cells[0].trim_matches('`').to_owned(), cells[1..].iter().map(|cell| cell_of(cell)).collect())
        })
        .collect()
}

fn page() -> String {
    workspace_file(&["docs", "CODECS.md"])
}

const TABLES: [&str; 3] = ["## oxrtc", "## go2rtc 1.9.15", "## MediaMTX 1.21.3"];

#[test]
fn every_table_has_a_row_for_every_codec_in_the_order_of_all() {
    let page = page();
    for heading in TABLES {
        let names: Vec<String> = table(&page, heading).into_iter().map(|(name, _)| name).collect();
        let all: Vec<String> = Codec::ALL.iter().map(|codec| codec.as_str().to_owned()).collect();
        assert_eq!(names, all, "{heading}");
    }
}

#[test]
fn the_oxrtc_table_is_what_the_crates_answer() {
    let rows = table(&page(), TABLES[0]);
    // Every disagreement is collected and printed at once: several lanes land in
    // the same week, and the first panic would hide the cells the others forgot.
    let mut wrong: Vec<String> = Vec::new();
    for (codec, (name, cells)) in Codec::ALL.into_iter().zip(rows) {
        for ((column, cell), expect) in COLUMNS.iter().zip(&cells).zip(expected(codec)) {
            let at = format!("{name} / {column}: {cell:?}");
            match (expect, cell) {
                (Expect::Held(Carry::Yes), Cell::Done) => {}
                (Expect::Held(Carry::Yes), _) => {
                    wrong.push(format!("{at}: the crate carries it, the document does not say done"))
                }
                (Expect::Held(Carry::No(why)), Cell::Done) => {
                    wrong.push(format!("{at}: the crate does not carry it ({why})"))
                }
                (Expect::Held(Carry::No(_)), _) => {}
                (Expect::Lane(lane), Cell::Lane(id)) => {
                    if *id != lane {
                        wrong.push(format!("{at}: this column belongs to lane {lane}"));
                    }
                }
                (Expect::Lane(_), Cell::Done) => wrong.push(format!("{at}: no crate answers for this column yet")),
                (Expect::Lane(_), _) => {}
            }
        }
    }
    assert!(
        wrong.is_empty(),
        "docs/CODECS.md disagrees with the crates in {} cells:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
}

#[test]
fn every_lane_a_cell_names_is_in_the_roadmap() {
    let (page, roadmap) = (page(), workspace_file(&["docs", "ROADMAP.md"]));
    for heading in TABLES {
        for (name, cells) in table(&page, heading) {
            for cell in cells {
                if let Cell::Lane(id) | Cell::Measure(id) = cell {
                    assert!(
                        roadmap.lines().any(|line| line.contains(&format!("] {id} "))),
                        "{heading}: {name} names lane {id}, which the ROADMAP does not list"
                    );
                }
            }
        }
    }
}

#[test]
fn the_reference_tables_say_what_a_server_has_no_output_for() {
    let page = page();
    for heading in &TABLES[1..] {
        let rows = table(&page, heading);
        assert!(
            rows.iter().all(|(_, cells)| cells.iter().all(|cell| !matches!(cell, Cell::Lane(_)))),
            "{heading}: a reference server has no lane of ours: its cells are done, no(reason), n/a or measure(ID)"
        );
    }
}

/// What the table's cell for an unsupported codec says: the lane the crate's
/// reason names (`(F30 WEB3)`), else the reason.
fn render(expect: Expect) -> String {
    match expect {
        Expect::Held(Carry::Yes) => "done".to_owned(),
        Expect::Held(Carry::No(why)) => match why.split_once("(F30 ").and_then(|(_, rest)| rest.split_once(')')) {
            Some((lane, _)) => format!("lane({})", lane.split([':', ' ']).next().unwrap_or(lane)),
            None => format!("no({why})"),
        },
        Expect::Lane(lane) => format!("lane({lane})"),
    }
}

#[test]
fn print_the_table_the_crates_answer() {
    if std::env::var_os("OXRTC_CODECS_PRINT").is_none() {
        return;
    }
    println!("| Codec | {} |", COLUMNS.join(" | "));
    println!("|{}", "---|".repeat(17));
    for codec in Codec::ALL {
        let cells: Vec<String> = expected(codec).into_iter().map(render).collect();
        println!("| `{}` | {} |", codec.as_str(), cells.join(" | "));
    }
}
