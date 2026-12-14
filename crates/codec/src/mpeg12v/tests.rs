use super::*;

#[derive(Default)]
struct Bits(Vec<bool>);
impl Bits {
    fn put(&mut self, value: u64, n: u32) {
        for i in (0..n).rev() {
            self.0.push((value >> i) & 1 == 1);
        }
    }
    fn bytes(&self) -> Vec<u8> {
        self.0.chunks(8).map(|c| c.iter().enumerate().fold(0u8, |a, (i, b)| a | (u8::from(*b) << (7 - i)))).collect()
    }
}

/// A 720x576 25 fps MPEG-2 Main@Main sequence header and extension.
fn sequence() -> Vec<u8> {
    let mut b = Bits::default();
    b.put(720, 12);
    b.put(576, 12);
    b.put(2, 4); // 4:3
    b.put(3, 4); // 25 fps
    b.put(0x3FFFF, 18);
    b.put(1, 1);
    b.put(112, 10);
    b.put(0, 3); // constrained, no matrices
    let mut out = vec![0, 0, 1, SEQUENCE];
    out.extend(b.bytes());
    let mut e = Bits::default();
    e.put(1, 4);
    e.put(0x48, 8); // Main profile, Main level
    e.put(0, 1); // interlaced
    e.put(1, 2); // 4:2:0
    e.put(0, 2);
    e.put(0, 2);
    e.put(0, 12);
    e.put(1, 1);
    e.put(0, 8);
    e.put(0, 1);
    e.put(0, 2);
    e.put(0, 5);
    out.extend_from_slice(&[0, 0, 1, EXTENSION]);
    out.extend(e.bytes());
    out
}

fn picture_bytes(reference: u64, kind: u64, extension: Option<bool>) -> Vec<u8> {
    let mut b = Bits::default();
    b.put(reference, 10);
    b.put(kind, 3);
    b.put(0xFFFF, 16);
    if kind > 1 {
        b.put(0, 4);
    }
    if kind == 3 {
        b.put(0, 4);
    }
    let mut out = vec![0, 0, 1, PICTURE];
    out.extend(b.bytes());
    if let Some(top_first) = extension {
        let mut e = Bits::default();
        e.put(8, 4);
        e.put(0xFFFF, 16);
        e.put(0, 2);
        e.put(3, 2); // frame
        e.put(u64::from(top_first), 1);
        e.put(0, 5);
        e.put(0, 1); // repeat_first_field
        e.put(0, 1);
        e.put(0, 1); // progressive_frame
        out.extend_from_slice(&[0, 0, 1, EXTENSION]);
        out.extend(e.bytes());
    }
    out.extend_from_slice(&[0, 0, 1, 0x01, 0xAA]);
    out
}

#[test]
fn reads_an_mpeg2_sequence_and_its_extension() {
    let data = sequence();
    let s = parse_sequence(&data).expect("sequence");
    assert_eq!((s.width, s.height), (720, 576));
    assert_eq!(s.frame_rate, (25, 1));
    assert!(s.mpeg2 && !s.progressive && s.chroma_format == 1);
    assert_eq!(s.profile_level, Some(0x48));
    assert_eq!(s.bytes.len(), data.len());
    assert!(s.params().is_ok());
}

#[test]
fn an_mpeg1_sequence_has_no_extension() {
    let data = sequence();
    let mpeg1 = data.get(..data.len() - 10).unwrap_or(&[]);
    let s = parse_sequence(mpeg1).expect("sequence");
    assert!(!s.mpeg2 && s.progressive);
    assert_eq!(s.profile_level, None);
}

#[test]
fn pictures_carry_their_group_and_extension() {
    let mut data = sequence();
    data.extend_from_slice(&[0, 0, 1, GOP, 0, 0, 0, 0x40]); // closed_gop
    data.extend(picture_bytes(0, 1, Some(true)));
    data.extend(picture_bytes(3, 2, Some(true)));
    data.extend(picture_bytes(1, 3, None));
    let pictures = scan_pictures(&data);
    assert_eq!(pictures.iter().map(|p| p.kind).collect::<Vec<_>>(), [PictureType::I, PictureType::P, PictureType::B]);
    assert_eq!(pictures.iter().map(|p| p.temporal_reference).collect::<Vec<_>>(), [0, 3, 1]);
    assert!(pictures[0].is_key() && pictures[0].sequence_before && pictures[0].top_field_first);
    assert!(pictures[0].extension && !pictures[0].progressive_frame);
    assert!(!pictures[1].sequence_before && pictures[1].gop.is_none());
    assert!(!pictures[2].extension && pictures[2].progressive_frame);
    assert_eq!(pictures[0].gop, Some(Gop { closed: true, broken_link: false }));
}

#[test]
fn refuses_a_cut_or_zero_sized_header() {
    let data = sequence();
    for cut in 0..data.len() {
        let _ = parse_sequence(data.get(..cut).unwrap_or(&[]));
        let _ = scan_pictures(data.get(..cut).unwrap_or(&[]));
    }
    let mut zero = data.clone();
    for byte in zero.iter_mut().skip(4).take(3) {
        *byte = 0;
    }
    assert!(parse_sequence(&zero).is_none());
}
