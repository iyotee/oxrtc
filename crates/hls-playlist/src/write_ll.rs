//! The canonical text of the Low-Latency HLS tags.

use std::fmt::Write as _;

use crate::ll::{HintKind, Part, PreloadHint, RenditionReport, ServerControl, Skip};
use crate::write::{join, quote, range, seconds};

pub(crate) fn part_line(out: &mut String, part: &Part) {
    let _ = write!(out, "#EXT-X-PART:DURATION={},URI={}", seconds(part.duration_us), quote(&part.uri));
    if let Some(r) = &part.byte_range {
        let _ = write!(out, ",BYTERANGE={}", quote(&range(r)));
    }
    if part.independent {
        out.push_str(",INDEPENDENT=YES");
    }
    if part.gap {
        out.push_str(",GAP=YES");
    }
    out.push('\n');
}

pub(crate) fn server_control_line(c: &ServerControl) -> String {
    let time = |name: &str, us: Option<u64>| us.map(|us| format!("{name}={}", seconds(us)));
    let line = join(vec![
        c.can_block_reload.then(|| "CAN-BLOCK-RELOAD=YES".to_owned()),
        time("CAN-SKIP-UNTIL", c.can_skip_until_us),
        c.can_skip_dateranges.then(|| "CAN-SKIP-DATERANGES=YES".to_owned()),
        time("HOLD-BACK", c.hold_back_us),
        time("PART-HOLD-BACK", c.part_hold_back_us),
    ]);
    format!("#EXT-X-SERVER-CONTROL:{line}")
}

pub(crate) fn skip_line(skip: &Skip) -> String {
    let mut line = format!("#EXT-X-SKIP:SKIPPED-SEGMENTS={}", skip.segments);
    if !skip.recently_removed.is_empty() {
        let _ = write!(line, ",RECENTLY-REMOVED-DATERANGES={}", quote(&skip.recently_removed.join("\t")));
    }
    line
}

pub(crate) fn hint_line(out: &mut String, hint: &PreloadHint) {
    let kind = match hint.kind {
        HintKind::Part => "PART",
        HintKind::Map => "MAP",
    };
    let _ = write!(out, "#EXT-X-PRELOAD-HINT:TYPE={kind},URI={}", quote(&hint.uri));
    if let Some(start) = hint.start {
        let _ = write!(out, ",BYTERANGE-START={start}");
    }
    if let Some(length) = hint.length {
        let _ = write!(out, ",BYTERANGE-LENGTH={length}");
    }
    out.push('\n');
}

pub(crate) fn report_line(out: &mut String, report: &RenditionReport) {
    let _ = write!(out, "#EXT-X-RENDITION-REPORT:URI={},LAST-MSN={}", quote(&report.uri), report.last_msn);
    if let Some(part) = report.last_part {
        let _ = write!(out, ",LAST-PART={part}");
    }
    out.push('\n');
}
