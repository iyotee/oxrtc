//! The duration a finished segment says it lasts: `mvhd`, patched in place
//! when the recorder closes the file.

use super::cursor::{Cur, children, find};

/// Boxes looked at before the `moov`.
const MAX_BOXES_BEFORE_MOOV: usize = 16;

/// Writes `ms` milliseconds, in `mvhd`'s own timescale, into the `mvhd` of the
/// init segment at the start of `file`. `false` (and nothing written) when
/// the file has no `ftyp`/`moov`/`mvhd` as [`super::Init::parse`] reads them,
/// a timescale of 0, or a duration its version-0 field (32 bits) cannot hold.
/// The size of the file never changes.
pub fn patch_mvhd_duration(file: &mut [u8], ms: u64) -> bool {
    let Some((at, version, timescale)) = locate(file) else { return false };
    let ticks = u128::from(ms).saturating_mul(u128::from(timescale)) / 1000;
    let end = at.saturating_add(if version == 1 { 8 } else { 4 });
    let Some(field) = file.get_mut(at..end) else { return false };
    if version == 1 {
        let Ok(ticks) = u64::try_from(ticks) else { return false };
        field.copy_from_slice(&ticks.to_be_bytes());
    } else {
        let Ok(ticks) = u32::try_from(ticks) else { return false };
        field.copy_from_slice(&ticks.to_be_bytes());
    }
    true
}

/// Where `mvhd`'s duration field starts, `mvhd`'s version and its timescale.
fn locate(file: &[u8]) -> Option<(usize, u8, u32)> {
    let moov = children(file, 0).take(MAX_BOXES_BEFORE_MOOV).map_while(Result::ok).find(|b| &b.kind == b"moov")?;
    let inside = moov.end.saturating_sub(moov.body.len());
    let mvhd = find(moov.body, inside, b"mvhd")?;
    let start = mvhd.end.saturating_sub(mvhd.body.len());
    let mut c = Cur::new(mvhd.body);
    let (version, _) = c.version_flags().ok()?;
    c.skip(if version == 1 { 16 } else { 8 }).ok()?;
    let timescale = c.u32().ok()?;
    if timescale == 0 || version > 1 {
        return None;
    }
    // version/flags, creation, modification, timescale, then the duration.
    let before = if version == 1 { 4 + 16 + 4 } else { 4 + 8 + 4 };
    Some((start.saturating_add(before), version, timescale))
}
