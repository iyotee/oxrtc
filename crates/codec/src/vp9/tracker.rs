//! What a reader that sees a VP9 stream frame by frame can know that one header
//! alone cannot: the picture size of an inter frame that takes it from a
//! reference slot, and what each packet of a stream is.

use super::{ColorConfig, Config, Header, parse_header, superframe};
use crate::webvideo::VideoError;

/// The reference slots of a VP9 decoder.
const SLOTS: usize = 8;

/// A packet, parsed: its frames' headers in decoding order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Packet {
    /// One header per frame of the packet (a superframe has several).
    pub frames: Vec<Header>,
    /// Bytes of the superframe index, 0 for a single frame.
    pub index_len: usize,
}

impl Packet {
    /// The packet starts with a key frame: a decoder can begin here.
    pub fn is_key_frame(&self) -> bool {
        self.frames.first().is_some_and(Header::is_key_frame)
    }

    /// How many pictures the packet shows.
    pub fn shown(&self) -> usize {
        self.frames.iter().filter(|f| f.is_shown()).count()
    }

    /// The decoder configuration a key frame in the packet gives.
    pub fn config(&self) -> Option<Config> {
        self.frames.iter().find(|f| f.is_key_frame()).and_then(Header::config)
    }
}

/// Follows a stream's reference slots: the size and colour configuration each
/// holds, so that every frame's picture size is known once a key frame was seen.
#[derive(Debug, Clone, Default)]
pub struct Tracker {
    sizes: [Option<(u32, u32)>; SLOTS],
    color: Option<ColorConfig>,
}

impl Tracker {
    /// A tracker that has seen nothing.
    pub fn new() -> Self {
        Self::default()
    }

    /// The colour configuration of the last key or intra-only frame.
    pub fn color(&self) -> Option<ColorConfig> {
        self.color
    }

    fn slot_size(&self, slot: u8) -> Option<(u32, u32)> {
        self.sizes.get(usize::from(slot)).copied().flatten()
    }

    /// Reads one frame's header, resolves the size an inter frame takes from a
    /// reference, or a shown copy from its slot (when the slot is known), and
    /// replays the frame's refresh.
    pub fn push_frame(&mut self, frame: &[u8]) -> Result<Header, VideoError> {
        let mut header = parse_header(frame)?;
        if header.size.is_none() {
            let slot =
                if header.show_existing_frame { Some(header.frame_to_show_map_idx) } else { header.size_from_slot };
            header.size = slot.and_then(|slot| self.slot_size(slot));
        }
        if header.color.is_some() {
            self.color = header.color;
        }
        for (slot, size) in self.sizes.iter_mut().enumerate() {
            if header.refresh_frame_flags & (1 << slot) != 0 {
                *size = header.size;
            }
        }
        Ok(header)
    }

    /// Splits a packet into frames and reads each one.
    pub fn push_packet(&mut self, data: &[u8]) -> Result<Packet, VideoError> {
        let split = superframe::split(data)?;
        let mut frames = Vec::with_capacity(split.frames.len());
        for frame in &split.frames {
            frames.push(self.push_frame(frame)?);
        }
        if frames.is_empty() {
            return Err(VideoError::Truncated);
        }
        Ok(Packet { frames, index_len: split.index_len })
    }
}
