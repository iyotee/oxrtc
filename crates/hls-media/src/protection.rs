//! What an encrypted sample entry (`encv`, `enca`) says about itself: the
//! protection scheme information box `sinf` (ISO/IEC 14496-12 8.12) with the
//! original format, the scheme (ISO/IEC 23001-7: `cenc`, `cens`, `cbc1`,
//! `cbcs`) and the track encryption defaults (`tenc`). It is reported, not
//! used: decryption is HSFM6's.

use bytes::Bytes;

use crate::InitError;
use crate::atoms::{Cur, atoms, find};

/// The defaults a `tenc` gives every sample that does not say otherwise.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tenc {
    /// Whether the samples are encrypted by default.
    pub protected: bool,
    /// Bytes of each sample's own IV (0 with a constant IV).
    pub iv_size: u8,
    /// The default key identifier.
    pub key_id: [u8; 16],
    /// Blocks encrypted in each pattern repeat (`cbcs`, `cens`); 0 with no pattern.
    pub crypt_blocks: u8,
    /// Blocks left clear in each pattern repeat.
    pub skip_blocks: u8,
    /// The IV every sample shares, when `iv_size` is 0 (`cbcs`).
    pub constant_iv: Option<Bytes>,
}

/// An encrypted entry's protection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Protection {
    /// The entry type before encryption (`avc1`, `mp4a`...), from `frma`.
    pub original_format: [u8; 4],
    /// The scheme (`cenc`, `cbcs`...), from `schm`.
    pub scheme: [u8; 4],
    /// The scheme's version.
    pub scheme_version: u32,
    /// The defaults, when the entry has a `tenc`.
    pub tenc: Option<Tenc>,
}

fn parse_tenc(body: &[u8]) -> Result<Tenc, InitError> {
    let mut cur = Cur::new(body, "tenc");
    let (version, _) = cur.full()?;
    cur.skip(1)?;
    let pattern = if version == 0 {
        cur.skip(1)?;
        0
    } else {
        cur.u8()?
    };
    let protected = cur.u8()? != 0;
    let iv_size = cur.u8()?;
    let key_id: [u8; 16] = cur.take(16)?.try_into().map_err(|_| InitError::Short("tenc"))?;
    let constant_iv = if protected && iv_size == 0 {
        let len = usize::from(cur.u8()?);
        Some(Bytes::copy_from_slice(cur.take(len)?))
    } else {
        None
    };
    Ok(Tenc { protected, iv_size, key_id, crypt_blocks: pattern >> 4, skip_blocks: pattern & 15, constant_iv })
}

/// The body of a `sinf`.
pub fn parse_sinf(body: &[u8]) -> Result<Protection, InitError> {
    let frma = find(body, b"frma", "sinf")?.ok_or(InitError::Bad("sinf without frma"))?;
    let original_format = Cur::new(frma.body, "frma").fourcc()?;
    let mut scheme = [0u8; 4];
    let mut scheme_version = 0;
    if let Some(schm) = find(body, b"schm", "sinf")? {
        let mut cur = Cur::new(schm.body, "schm");
        cur.full()?;
        scheme = cur.fourcc()?;
        scheme_version = cur.u32()?;
    }
    let mut tenc = None;
    if let Some(schi) = find(body, b"schi", "sinf")? {
        for atom in atoms(schi.body, "schi") {
            let atom = atom?;
            if &atom.kind == b"tenc" {
                tenc = Some(parse_tenc(atom.body)?);
                break;
            }
        }
    }
    Ok(Protection { original_format, scheme, scheme_version, tenc })
}
