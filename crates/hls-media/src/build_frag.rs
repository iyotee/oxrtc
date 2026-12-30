//! A small writer of media fragments (`moof` and `mdat`) for the tests and the
//! fuzz harness, apart from the reader and from `oxrtc-mp4`'s writer: every
//! flag combination of `tfhd` and `trun` the reader must read can be made here.

use crate::build::{bx, full};

/// One sample to write.
#[derive(Debug, Clone)]
pub struct Smp {
    /// Its duration.
    pub duration: u32,
    /// Its composition offset.
    pub cts: i32,
    /// Its ISO flags.
    pub flags: u32,
    /// Its bytes.
    pub data: Vec<u8>,
}

/// Keyframe flags as FFmpeg writes them.
pub const KEY: u32 = 0x0200_0000;
/// Non-keyframe flags as FFmpeg writes them.
pub const DELTA: u32 = 0x0101_0000;

/// Which of a `trun`'s per-sample fields are written.
#[derive(Debug, Clone, Copy)]
pub struct Fields {
    /// `sample_duration`.
    pub duration: bool,
    /// `sample_size`.
    pub size: bool,
    /// `sample_flags`.
    pub flags: bool,
    /// `sample_composition_time_offset`.
    pub cts: bool,
}

/// All four fields.
pub const ALL: Fields = Fields { duration: true, size: true, flags: true, cts: true };

/// Where a `trun`'s data starts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Offset {
    /// Computed so that the data starts at the traf's place in the `mdat`.
    Auto,
    /// `data_offset` absent.
    None,
    /// This value in the box.
    Fixed(i32),
}

/// How a `traf` says where its base data offset is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Base {
    /// `default-base-is-moof`.
    Moof,
    /// No flag at all: the `moof` for the first `traf`, the end of the previous
    /// `traf`'s data for the others (the rule before `default-base-is-moof`).
    Legacy,
    /// `base-data-offset` with this absolute position.
    Absolute(u64),
    /// `base-data-offset` at the start of this `traf`'s data.
    Data,
}

/// A `traf`.
#[derive(Debug, Clone)]
pub struct Traf {
    /// `tfhd`'s track id.
    pub track: u32,
    /// `tfdt`: version and time; `None` writes none.
    pub tfdt: Option<(u8, u64)>,
    /// How the base data offset is given.
    pub base: Base,
    /// `tfhd`'s defaults: duration, size, flags.
    pub defaults: (Option<u32>, Option<u32>, Option<u32>),
    /// The fields written for each sample.
    pub fields: Fields,
    /// `first_sample_flags`.
    pub first_flags: Option<u32>,
    /// The `trun` version.
    pub version: u8,
    /// Where the data starts.
    pub offset: Offset,
    /// The samples.
    pub samples: Vec<Smp>,
    /// Extra boxes inside the `traf` (`senc`, `saiz`, `saio`...).
    pub extra: Vec<Vec<u8>>,
}

impl Traf {
    /// A `traf` of track `track` with every field written.
    pub fn new(track: u32, tfdt: Option<u64>, samples: Vec<Smp>) -> Self {
        Self {
            track,
            tfdt: tfdt.map(|t| (1, t)),
            base: Base::Moof,
            defaults: (None, None, None),
            fields: ALL,
            first_flags: None,
            version: 1,
            offset: Offset::Auto,
            samples,
            extra: Vec::new(),
        }
    }

    fn tfhd(&self, absolute: Option<u64>) -> Vec<u8> {
        let (duration, size, flags) = self.defaults;
        let mut mask = if self.base == Base::Moof { 0x2_0000u32 } else { 0 };
        let mut body = self.track.to_be_bytes().to_vec();
        if let Some(base) = absolute {
            mask |= 0x1;
            body.extend(base.to_be_bytes());
        }
        for (bit, value) in [(0x8u32, duration), (0x10, size), (0x20, flags)] {
            if let Some(value) = value {
                mask |= bit;
                body.extend(value.to_be_bytes());
            }
        }
        full_flags(b"tfhd", 0, mask, &body)
    }

    fn trun(&self, data_offset: i32) -> Vec<u8> {
        let f = self.fields;
        let mut mask = 0u32;
        let mut head = u32::try_from(self.samples.len()).unwrap_or(0).to_be_bytes().to_vec();
        if self.offset != Offset::None {
            mask |= 0x1;
            head.extend(data_offset.to_be_bytes());
        }
        if let Some(first) = self.first_flags {
            mask |= 0x4;
            head.extend(first.to_be_bytes());
        }
        for (on, bit) in [(f.duration, 0x100u32), (f.size, 0x200), (f.flags, 0x400), (f.cts, 0x800)] {
            if on {
                mask |= bit;
            }
        }
        for s in &self.samples {
            if f.duration {
                head.extend(s.duration.to_be_bytes());
            }
            if f.size {
                head.extend(u32::try_from(s.data.len()).unwrap_or(0).to_be_bytes());
            }
            if f.flags {
                head.extend(s.flags.to_be_bytes());
            }
            if f.cts {
                head.extend(s.cts.to_be_bytes());
            }
        }
        full_flags(b"trun", self.version, mask, &head)
    }

    fn bytes(&self, data_offset: i32, absolute: Option<u64>) -> Vec<u8> {
        let mut parts = vec![self.tfhd(absolute)];
        if let Some((version, time)) = self.tfdt {
            let body = if version == 1 {
                time.to_be_bytes().to_vec()
            } else {
                u32::try_from(time).unwrap_or(0).to_be_bytes().to_vec()
            };
            parts.push(full(b"tfdt", version, &body));
        }
        parts.push(self.trun(data_offset));
        parts.extend(self.extra.iter().cloned());
        bx(b"traf", &parts.concat())
    }

    fn data(&self) -> Vec<u8> {
        self.samples.iter().flat_map(|s| s.data.iter().copied()).collect()
    }
}

fn full_flags(kind: &[u8; 4], version: u8, flags: u32, body: &[u8]) -> Vec<u8> {
    let [_, a, b, c] = flags.to_be_bytes();
    bx(kind, &[&[version, a, b, c][..], body].concat())
}

/// A `moof` and its `mdat`, the data of each `traf` in order, the `moof` at the
/// start of what is returned (concatenated after others, only `Base::Moof`
/// and `Base::Legacy` offsets stay right).
pub fn fragment(sequence: u32, trafs: &[Traf]) -> Vec<u8> {
    fragment_with(sequence, trafs, false)
}

fn fragment_with(sequence: u32, trafs: &[Traf], wide: bool) -> Vec<u8> {
    let header = if wide { 16 } else { 8 };
    let build = |places: &[(i32, Option<u64>)]| {
        let mut parts = vec![full(b"mfhd", 0, &sequence.to_be_bytes())];
        parts.extend(trafs.iter().zip(places).map(|(t, (o, a))| t.bytes(*o, *a)));
        bx(b"moof", &parts.concat())
    };
    // The size of a `moof` does not depend on the offsets it holds.
    let sized: Vec<(i32, Option<u64>)> =
        trafs.iter().map(|t| (0, matches!(t.base, Base::Absolute(_) | Base::Data).then_some(0))).collect();
    let moof_len = build(&sized).len();
    let mut at = u64::try_from(moof_len + header).unwrap_or(0);
    let mut previous_end = 0u64;
    let mut places = Vec::new();
    for (index, t) in trafs.iter().enumerate() {
        let (base, written) = match t.base {
            Base::Moof => (0, None),
            Base::Legacy => (if index == 0 { 0 } else { previous_end }, None),
            Base::Absolute(v) => (v, Some(v)),
            Base::Data => (at, Some(at)),
        };
        let relative = i32::try_from(i128::from(at) - i128::from(base)).unwrap_or(0);
        places.push((if let Offset::Fixed(v) = t.offset { v } else { relative }, written));
        at += u64::try_from(t.data().len()).unwrap_or(0);
        previous_end = at;
    }
    let data: Vec<u8> = trafs.iter().flat_map(Traf::data).collect();
    [build(&places), if wide { crate::build::bx64(b"mdat", &data) } else { bx(b"mdat", &data) }].concat()
}

/// [`fragment`] with its `mdat` written with a 64-bit size.
pub fn bx_fragment_wide(sequence: u32, trafs: &[Traf]) -> Vec<u8> {
    fragment_with(sequence, trafs, true)
}

/// A length-prefixed access unit of NAL units of these types, of `size` bytes each.
pub fn access_unit(kinds: &[u8], size: usize, prefix: usize, fill: u8) -> Vec<u8> {
    let mut out = Vec::new();
    for kind in kinds {
        let len = size.max(2);
        let length = u32::try_from(len).unwrap_or(0).to_be_bytes();
        out.extend(length.get(4usize.saturating_sub(prefix)..).unwrap_or_default());
        out.push(*kind);
        out.extend(std::iter::repeat_n(fill, len - 1));
    }
    out
}
