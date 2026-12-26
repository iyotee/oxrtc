//! What of an H.264 slice header tells that a slice belongs to another picture
//! (ITU-T H.264, 7.4.1.2.4), and the sequence and picture parameters that
//! header needs to be read.

use std::collections::BTreeMap;

use oxrtc_core::bits::{BitReader, Exhausted, rbsp};

/// What of a sequence parameter set the slice header depends on.
#[derive(Debug, Clone, Copy)]
struct Sps {
    separate_planes: bool,
    frame_num_bits: u32,
    poc_type: u32,
    poc_lsb_bits: u32,
    delta_pic_order_always_zero: bool,
    frame_mbs_only: bool,
}

/// What of a picture parameter set it depends on.
#[derive(Debug, Clone, Copy)]
struct Pps {
    sps: u32,
    bottom_field_pic_order: bool,
}

/// The fields a second slice of one picture repeats unchanged.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct SliceKey {
    pps: u32,
    frame_num: u32,
    field: bool,
    bottom: bool,
    /// `nal_ref_idc` is 0 (the standard compares only whether it is).
    non_ref: bool,
    idr: bool,
    idr_pic_id: u32,
    poc_lsb: u32,
    delta_bottom: i64,
    delta0: i64,
    delta1: i64,
}

/// The parameter sets seen, and the slice headers read through them.
#[derive(Debug, Default)]
pub(crate) struct Headers {
    sps: BTreeMap<u32, Sps>,
    pps: BTreeMap<u32, Pps>,
}

/// Most picture parameter sets kept (the id is 8 bits).
const MAX_PPS: usize = 256;

/// The profiles whose SPS carries the chroma and bit depth fields.
fn high(profile: u8) -> bool {
    matches!(profile, 100 | 110 | 122 | 244 | 44 | 83 | 86 | 118 | 128 | 138 | 139 | 134 | 135)
}

fn skip_scaling_list(r: &mut BitReader<'_>, size: usize) -> Result<(), Exhausted> {
    let (mut last, mut next) = (8i64, 8i64);
    for _ in 0..size {
        if next != 0 {
            next = (last + r.se()? + 256) % 256;
        }
        last = if next == 0 { last } else { next };
    }
    Ok(())
}

fn read_sps(nal: &[u8]) -> Result<(u32, Sps), Exhausted> {
    let data = rbsp(nal.get(1..).unwrap_or_default());
    let mut r = BitReader::new(&data);
    let profile = r.u8(8)?;
    r.skip(16)?; // constraint flags, level
    let id = r.ue()?;
    let mut separate_planes = false;
    if high(profile) {
        let chroma = r.ue()?;
        if chroma == 3 {
            separate_planes = r.bit()?;
        }
        r.ue()?;
        r.ue()?;
        r.skip(1)?; // qpprime_y_zero_transform_bypass_flag
        if r.bit()? {
            for i in 0..(if chroma == 3 { 12 } else { 8 }) {
                if r.bit()? {
                    skip_scaling_list(&mut r, if i < 6 { 16 } else { 64 })?;
                }
            }
        }
    }
    let frame_num_bits = r.ue()?.checked_add(4).filter(|b| *b <= 16).ok_or(Exhausted)?;
    let poc_type = r.ue()?;
    let (mut poc_lsb_bits, mut always_zero) = (0, false);
    match poc_type {
        0 => poc_lsb_bits = r.ue()?.checked_add(4).filter(|b| *b <= 16).ok_or(Exhausted)?,
        1 => {
            always_zero = r.bit()?;
            r.se()?;
            r.se()?;
            for _ in 0..r.ue()?.min(255) {
                r.se()?;
            }
        }
        2 => {}
        _ => return Err(Exhausted),
    }
    r.ue()?; // max_num_ref_frames
    r.skip(1)?; // gaps_in_frame_num_value_allowed_flag
    r.ue()?;
    r.ue()?;
    let frame_mbs_only = r.bit()?;
    Ok((
        id,
        Sps {
            separate_planes,
            frame_num_bits,
            poc_type,
            poc_lsb_bits,
            delta_pic_order_always_zero: always_zero,
            frame_mbs_only,
        },
    ))
}

fn read_pps(nal: &[u8]) -> Result<(u32, Pps), Exhausted> {
    let data = rbsp(nal.get(1..).unwrap_or_default());
    let mut r = BitReader::new(&data);
    let id = r.ue()?;
    let sps = r.ue()?;
    r.skip(1)?; // entropy_coding_mode_flag
    let bottom_field_pic_order = r.bit()?;
    Ok((id, Pps { sps, bottom_field_pic_order }))
}

impl Headers {
    /// Takes a sequence parameter set: whether it could be read.
    pub(crate) fn sps(&mut self, nal: &[u8]) -> bool {
        match read_sps(nal) {
            Ok((id, sps)) if id < 32 => {
                self.sps.insert(id, sps);
                true
            }
            _ => false,
        }
    }

    /// Takes a picture parameter set: whether it could be read.
    pub(crate) fn pps(&mut self, nal: &[u8]) -> bool {
        match read_pps(nal) {
            Ok((id, pps)) if id < 256 && (self.pps.len() < MAX_PPS || self.pps.contains_key(&id)) => {
                self.pps.insert(id, pps);
                true
            }
            _ => false,
        }
    }

    /// `first_mb_in_slice` of a slice, whatever the parameter sets.
    pub(crate) fn first_mb(nal: &[u8]) -> Option<u32> {
        let data = rbsp(head(nal, 8)?);
        BitReader::new(&data).ue().ok()
    }

    /// The key of a slice, or `None` when its parameter sets are not known (or
    /// the header ends early): the caller falls back on `first_mb_in_slice`.
    pub(crate) fn key(&self, nal: &[u8]) -> Option<SliceKey> {
        let nal_header = *nal.first()?;
        let data = rbsp(head(nal, 64)?);
        let mut r = BitReader::new(&data);
        self.read_key(&mut r, nal_header).ok().flatten()
    }

    fn read_key(&self, r: &mut BitReader<'_>, nal_header: u8) -> Result<Option<SliceKey>, Exhausted> {
        r.ue()?; // first_mb_in_slice
        r.ue()?; // slice_type
        let pps_id = r.ue()?;
        let Some(pps) = self.pps.get(&pps_id) else { return Ok(None) };
        let Some(sps) = self.sps.get(&pps.sps) else { return Ok(None) };
        if sps.separate_planes {
            r.skip(2)?; // colour_plane_id
        }
        let idr = nal_header & 0x1F == 5;
        let frame_num = u32::try_from(r.bits(sps.frame_num_bits)?).map_err(|_| Exhausted)?;
        let (mut field, mut bottom) = (false, false);
        if !sps.frame_mbs_only {
            field = r.bit()?;
            if field {
                bottom = r.bit()?;
            }
        }
        let idr_pic_id = if idr { r.ue()? } else { 0 };
        let (mut poc_lsb, mut delta_bottom, mut delta0, mut delta1) = (0, 0, 0, 0);
        if sps.poc_type == 0 {
            poc_lsb = u32::try_from(r.bits(sps.poc_lsb_bits)?).map_err(|_| Exhausted)?;
            if pps.bottom_field_pic_order && !field {
                delta_bottom = r.se()?;
            }
        } else if sps.poc_type == 1 && !sps.delta_pic_order_always_zero {
            delta0 = r.se()?;
            if pps.bottom_field_pic_order && !field {
                delta1 = r.se()?;
            }
        }
        Ok(Some(SliceKey {
            pps: pps_id,
            frame_num,
            field,
            bottom,
            non_ref: nal_header & 0x60 == 0,
            idr,
            idr_pic_id,
            poc_lsb,
            delta_bottom,
            delta0,
            delta1,
        }))
    }
}

/// The first `n` bytes of a NAL unit's body (after its header byte).
fn head(nal: &[u8], n: usize) -> Option<&[u8]> {
    let body = nal.get(1..)?;
    body.get(..body.len().min(n))
}
