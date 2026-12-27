use super::*;

#[test]
fn lengths_are_read_short_and_long_and_checked() {
    assert_eq!(Reader::new(&[0x02, 0x01, 0x07]).read(), Some((0x02, &[7][..])));
    let mut long = vec![0x04, 0x81, 0x80];
    long.extend([9u8; 0x80]);
    assert_eq!(Reader::new(&long).read().map(|(tag, body)| (tag, body.len())), Some((0x04, 0x80)));
    // cut short, indefinite, a length of five bytes, a length that runs past the end
    assert_eq!(Reader::new(&[0x02]).read(), None);
    assert_eq!(Reader::new(&[0x02, 0x05, 1]).read(), None);
    assert_eq!(Reader::new(&[0x30, 0x80, 0x00, 0x00]).read(), None);
    assert_eq!(Reader::new(&[0x04, 0x85, 0, 0, 0, 0, 1, 1]).read(), None);
    assert_eq!(Reader::new(&[0x04, 0x84, 0xff, 0xff, 0xff, 0xff, 1]).read(), None);
}

#[test]
fn an_rsa_public_key_round_trips_through_its_encoder() {
    let modulus = [0x80u8; 256];
    let exponent = [0x01, 0x00, 0x01];
    let der = encode_rsa_public_key(&modulus, &exponent);
    let (n, e) = rsa_public_key(&der).expect("encoded key reads back");
    assert_eq!(n, &modulus[..]);
    assert_eq!(e, &exponent[..]);
    // leading zeros of the input do not change the key
    let padded = [&[0u8, 0][..], &modulus[..]].concat();
    assert_eq!(encode_rsa_public_key(&padded, &exponent), der);
}

#[test]
fn trailing_bytes_after_a_key_are_refused() {
    let mut der = encode_rsa_public_key(&[0x80; 256], &[3]);
    der.push(0);
    assert_eq!(rsa_public_key(&der), None);
    assert!(spki(&[0x30, 0x00]).is_none());
}

#[test]
fn a_certificate_without_a_version_still_gives_its_key() {
    // SEQUENCE { SEQUENCE { INTEGER 1, 4 empty SEQUENCEs, SEQUENCE { key } } }
    let key = [0x30, 0x02, 0x05, 0x00];
    let mut tbs = vec![0x02, 0x01, 0x01];
    tbs.extend([0x30, 0x00].repeat(4));
    tbs.extend(&key);
    let mut tbs_element = vec![0x30, tbs.len() as u8];
    tbs_element.extend(&tbs);
    let mut cert = vec![0x30, tbs_element.len() as u8];
    cert.extend(&tbs_element);
    assert_eq!(certificate_spki(&cert), Some(&key[2..]));
    assert_eq!(certificate_spki(&[0x30, 0x00]), None);
}
