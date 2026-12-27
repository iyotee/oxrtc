//! The start of an AV1 frame header (specification 5.9.2) and what a temporal
//! unit holds: enough to tell a key frame from the rest and a shown frame from a
//! hidden one, which is what the keyframe, PLI and replay rules of a session
//! stand on.
//!
//! Only the first fields of the header are read (`show_existing_frame`,
//! `frame_type`, `show_frame`, `showable_frame`): they come before everything
//! that depends on the decoder's state. What this cannot know is a **forward
//! key frame**: a key frame coded hidden (`show_frame` 0) and displayed later by a
//! `show_existing_frame`, which a decoder treats as a key frame only because of
//! the slot it names. Such a unit is not classified as a key frame here; libaom
//! writes none unless asked to (`--enable-fwd-kf`).

use oxrtc_core::bits::BitReader;

use super::obu::{self, Obu};
use super::sequence::{self, SequenceHeader};
use crate::webvideo::VideoError;

/// `frame_type`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrameType {
    /// `KEY_FRAME`.
    Key,
    /// `INTER_FRAME`.
    Inter,
    /// `INTRA_ONLY_FRAME`.
    IntraOnly,
    /// `SWITCH_FRAME`.
    Switch,
}

/// The first fields of a frame header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FrameStart {
    /// The frame is a slot's picture to show again, with no data of its own.
    pub show_existing_frame: bool,
    /// Which slot, when `show_existing_frame`.
    pub frame_to_show_map_idx: u8,
    /// `frame_type` (`None` when `show_existing_frame`: it is the shown slot's).
    pub frame_type: Option<FrameType>,
    /// The frame is displayed (always, for `show_existing_frame`).
    pub show_frame: bool,
    /// A hidden frame that a later `show_existing_frame` may display.
    pub showable_frame: bool,
}

impl FrameStart {
    /// A frame a decoder can start from: a shown key frame.
    pub fn is_key_frame(&self) -> bool {
        !self.show_existing_frame && self.show_frame && self.frame_type == Some(FrameType::Key)
    }
}

/// Reads the start of the frame header at the start of `payload` (an
/// `OBU_FRAME_HEADER` or `OBU_FRAME`). `reduced_still_picture_header` is the
/// sequence header's flag: the header is then a still key frame with no fields.
pub fn parse_frame_start(payload: &[u8], reduced_still_picture_header: bool) -> Result<FrameStart, VideoError> {
    if reduced_still_picture_header {
        return Ok(FrameStart {
            show_existing_frame: false,
            frame_to_show_map_idx: 0,
            frame_type: Some(FrameType::Key),
            show_frame: true,
            showable_frame: false,
        });
    }
    let mut r = BitReader::new(payload);
    if r.bit()? {
        return Ok(FrameStart {
            show_existing_frame: true,
            frame_to_show_map_idx: r.u8(3)?,
            frame_type: None,
            show_frame: true,
            showable_frame: false,
        });
    }
    let frame_type = match r.u8(2)? {
        0 => FrameType::Key,
        1 => FrameType::Inter,
        2 => FrameType::IntraOnly,
        _ => FrameType::Switch,
    };
    let show_frame = r.bit()?;
    // `temporal_point_info()` may sit between `show_frame` and `showable_frame`
    // only when the frame is shown, and a shown frame's `showable_frame` is
    // implied: nothing to skip.
    let showable_frame = if show_frame { frame_type != FrameType::Key } else { r.bit()? };
    Ok(FrameStart {
        show_existing_frame: false,
        frame_to_show_map_idx: 0,
        frame_type: Some(frame_type),
        show_frame,
        showable_frame,
    })
}

/// What a temporal unit (or any run of OBUs) holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnitInfo {
    /// How many OBUs.
    pub obus: usize,
    /// The unit starts with a temporal delimiter.
    pub starts_with_delimiter: bool,
    /// The last sequence header in the unit, with its OBU written with a size field.
    pub sequence: Option<(SequenceHeader, Vec<u8>)>,
    /// One entry per frame header OBU (`OBU_FRAME_HEADER` and `OBU_FRAME`), in order.
    pub frames: Vec<FrameStart>,
    /// The highest `temporal_id` of an OBU with an extension.
    pub max_temporal_id: u8,
    /// The highest `spatial_id` of an OBU with an extension.
    pub max_spatial_id: u8,
}

impl UnitInfo {
    /// A decoder can start at this unit: it carries a sequence header and a
    /// shown key frame.
    pub fn is_key_frame(&self) -> bool {
        self.frames.iter().any(FrameStart::is_key_frame)
    }

    /// How many pictures the unit shows.
    pub fn shown(&self) -> usize {
        self.frames.iter().filter(|f| f.show_frame).count()
    }
}

/// Reads a run of OBUs (low-overhead format, or the last OBU without a size).
/// `known` is the sequence header in force from before, used to read frame
/// headers when the unit does not repeat it; without either, a header is read as
/// that of a non-reduced stream, which is what every stream but a still image is.
pub fn analyze(data: &[u8], known: Option<&SequenceHeader>) -> Result<UnitInfo, VideoError> {
    let obus = obu::parse_obus(data)?;
    let mut info = UnitInfo {
        obus: obus.len(),
        starts_with_delimiter: obus.first().is_some_and(|o| o.kind == obu::TEMPORAL_DELIMITER),
        sequence: None,
        frames: Vec::new(),
        max_temporal_id: 0,
        max_spatial_id: 0,
    };
    let mut current = known.copied();
    for o in &obus {
        note_extension(&mut info, o);
        match o.kind {
            obu::SEQUENCE_HEADER => {
                let header = sequence::parse_sequence_header(o.payload)?;
                current = Some(header);
                info.sequence = Some((header, o.sized()));
            }
            obu::FRAME_HEADER | obu::FRAME => {
                let reduced = current.is_some_and(|s| s.reduced_still_picture_header);
                info.frames.push(parse_frame_start(o.payload, reduced)?);
            }
            _ => {}
        }
    }
    Ok(info)
}

fn note_extension(info: &mut UnitInfo, o: &Obu<'_>) {
    if o.extension {
        info.max_temporal_id = info.max_temporal_id.max(o.temporal_id);
        info.max_spatial_id = info.max_spatial_id.max(o.spatial_id);
    }
}
