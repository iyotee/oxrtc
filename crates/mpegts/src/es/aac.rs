//! AAC behind ADTS headers.

use oxrtc_core::aac::{Adts, AudioConfig};
use oxrtc_core::{Codec, CodecParams, TrackInfo};

use super::{Elementary, Es, Family};
use crate::TsError;

pub(super) const FAMILY: Family = Family { codecs: &[Codec::Aac], build };

/// AAC: the ADTS header every frame shares (its length apart), written
/// by the core, as `stream.aac`'s is.
#[derive(Debug)]
pub(super) struct Aac(pub(super) Adts);

fn build(track: &TrackInfo) -> Result<Es, TsError> {
    let CodecParams::Aac { config } = &track.params else {
        return Err(TsError::Unsupported("AAC with no AudioSpecificConfig"));
    };
    let parsed = AudioConfig::parse(config).map_err(|_| TsError::Unsupported("an unreadable AAC config"))?;
    Adts::of(&parsed).map(|adts| Es::new(Aac(adts))).map_err(|e| TsError::Unsupported(e.reason()))
}

impl Elementary for Aac {
    fn stream_type(&self, _channels: u16) -> (u8, Vec<u8>) {
        (0x0F, Vec::new())
    }

    fn video(&self) -> bool {
        false
    }

    fn write(&self, data: &[u8], _keyframe: bool) -> Result<Vec<u8>, TsError> {
        if data.is_empty() {
            return Err(TsError::BadFrame("an empty AAC access unit"));
        }
        let header = self.0.header(data.len()).ok_or(TsError::TooLarge(data.len()))?;
        let mut out = Vec::with_capacity(Adts::LEN + data.len());
        out.extend_from_slice(&header);
        out.extend_from_slice(data);
        Ok(out)
    }
}
