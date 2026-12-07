//! The frame decoder: RFC 6455's examples, the limits, reads cut anywhere.

use super::*;
use crate::frame::{write_close, write_data, write_frame};

fn read(side: Side, chunks: &[&[u8]]) -> Result<(Vec<u8>, Vec<Control>), WsError> {
    let mut decoder = Decoder::new(side);
    let (mut data, mut controls) = (Vec::new(), Vec::new());
    for chunk in chunks {
        decoder.decode(chunk, &mut data, &mut controls)?;
        assert!(decoder.held() <= MAX_HEADER + 125);
    }
    Ok((data, controls))
}

#[test]
fn the_rfc_examples_are_read() {
    // Section 5.7: a masked "Hello", then a fragmented one with a ping inside.
    let masked = [0x81, 0x85, 0x37, 0xfa, 0x21, 0x3d, 0x7f, 0x9f, 0x4d, 0x51, 0x58];
    assert_eq!(read(Side::Server, &[&masked]).unwrap(), (b"Hello".to_vec(), vec![]));
    let fragmented = [0x01, 0x03, 0x48, 0x65, 0x6c, 0x89, 0x05, 0x48, 0x65, 0x6c, 0x6c, 0x6f, 0x80, 0x02, 0x6c, 0x6f];
    assert_eq!(
        read(Side::Client, &[&fragmented]).unwrap(),
        (b"Hello".to_vec(), vec![Control::Ping(b"Hello".to_vec())])
    );
    let mut long = vec![0x82, 0x7F, 0, 0, 0, 0, 0, 1, 0, 0];
    long.extend(vec![9; 65536]);
    assert_eq!(read(Side::Client, &[&long]).unwrap().0.len(), 65536);
}

#[test]
fn reads_cut_anywhere_give_the_same_stream() {
    let mut wire = Vec::new();
    let key = || Some([9, 8, 7, 6]);
    write_data(&mut wire, b"OPTIONS * RTSP/1.0\r\n\r\n", key);
    write_frame(&mut wire, Opcode::Ping, true, b"p", key());
    write_data(&mut wire, &[0xAB; 300], key);
    write_frame(&mut wire, Opcode::Pong, true, b"", key());
    write_close(&mut wire, 1000, key());
    write_data(&mut wire, b"after the close", key);
    let want = read(Side::Server, &[&wire]).unwrap();
    assert_eq!(want.0.len(), 22 + 300);
    assert_eq!(want.1, [Control::Ping(b"p".to_vec()), Control::Pong, Control::Close(Some(1000))]);
    for cut in 0..wire.len() {
        let (a, b) = wire.split_at(cut);
        assert_eq!(read(Side::Server, &[a, b]).unwrap(), want, "cut at {cut}");
    }
    let bytes: Vec<&[u8]> = wire.chunks(1).collect();
    assert_eq!(read(Side::Server, &bytes).unwrap(), want);
}

#[test]
fn a_close_without_a_code_and_with_one_byte() {
    assert_eq!(read(Side::Client, &[&[0x88, 0]]).unwrap().1, [Control::Close(None)]);
    assert_eq!(read(Side::Client, &[&[0x88, 1, 3]]), Err(WsError::Control));
}

#[test]
fn empty_frames_are_read() {
    assert_eq!(read(Side::Client, &[&[0x82, 0, 0x89, 0, 0x82, 1, 5]]).unwrap(), (vec![5], vec![Control::Ping(vec![])]));
}

#[test]
fn the_mask_goes_one_way() {
    assert_eq!(read(Side::Server, &[&[0x82, 0x01, 0]]), Err(WsError::Mask));
    assert_eq!(read(Side::Client, &[&[0x82, 0x81]]), Err(WsError::Mask));
}

#[test]
fn reserved_bits_opcodes_and_bad_control_frames_are_refused() {
    for first in [0xC2, 0xA2, 0x92, 0x83, 0x8B] {
        assert_eq!(read(Side::Client, &[&[first, 0]]), Err(WsError::Reserved), "{first:#x}");
    }
    assert_eq!(read(Side::Client, &[&[0x09, 0]]), Err(WsError::Control), "a fragmented ping");
    assert_eq!(read(Side::Client, &[&[0x89, 126]]), Err(WsError::Control), "a ping over 125 bytes");
}

#[test]
fn fragments_out_of_order_are_refused() {
    assert_eq!(read(Side::Client, &[&[0x80, 0]]), Err(WsError::Sequence));
    assert_eq!(read(Side::Client, &[&[0x02, 0, 0x82, 0]]), Err(WsError::Sequence));
}

#[test]
fn a_frame_over_64_kib_is_refused_at_its_header() {
    let header = [0x82, 0x7F, 0, 0, 0, 0, 0, 1, 0, 1];
    assert_eq!(read(Side::Client, &[&header]), Err(WsError::TooBig));
    let huge = [0x82, 0x7F, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF];
    assert_eq!(read(Side::Client, &[&huge]), Err(WsError::TooBig));
    assert_eq!(WsError::TooBig.close_code(), 1009);
    assert_eq!(WsError::Mask.close_code(), 1002);
}

#[test]
fn a_message_over_256_kib_is_refused_over_its_fragments() {
    let mut wire = Vec::new();
    write_frame(&mut wire, Opcode::Binary, false, &vec![0; MAX_FRAME], None);
    for _ in 0..3 {
        write_frame(&mut wire, Opcode::Continuation, false, &vec![0; MAX_FRAME], None);
    }
    assert_eq!(read(Side::Client, &[&wire]).unwrap().0.len(), MAX_MESSAGE);
    write_frame(&mut wire, Opcode::Continuation, true, &[0], None);
    assert_eq!(read(Side::Client, &[&wire]), Err(WsError::TooBig));
}

#[test]
fn a_finished_message_starts_the_count_again() {
    let mut wire = Vec::new();
    write_data(&mut wire, &vec![0; MAX_FRAME * 5], || None);
    assert_eq!(read(Side::Client, &[&wire]).unwrap().0.len(), MAX_FRAME * 5);
}
