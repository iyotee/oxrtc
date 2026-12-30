use super::*;

/// A receiver report from `reporter` with one block about `source`.
pub(crate) fn receiver_report(reporter: u32, source: u32, fraction: u8, lost: u32, jitter: u32) -> Vec<u8> {
    let mut packet = vec![0x81, 201, 0, 7];
    packet.extend_from_slice(&reporter.to_be_bytes());
    packet.extend_from_slice(&source.to_be_bytes());
    packet.push(fraction);
    packet.extend_from_slice(&lost.to_be_bytes()[1..]);
    packet.extend_from_slice(&1234u32.to_be_bytes());
    packet.extend_from_slice(&jitter.to_be_bytes());
    packet.extend_from_slice(&[0; 8]);
    packet
}

pub(crate) fn goodbye(sources: &[u32]) -> Vec<u8> {
    let mut packet = vec![0x80 | sources.len() as u8, 203, 0, sources.len() as u8];
    for source in sources {
        packet.extend_from_slice(&source.to_be_bytes());
    }
    packet
}

#[test]
fn a_receiver_report_is_read_with_its_block() {
    let got = parse(&receiver_report(0xAAAA_0001, 0xBBBB_0002, 12, 7, 99));
    assert_eq!(
        got,
        vec![Packet::Report {
            reporter: 0xAAAA_0001,
            blocks: vec![Block {
                source: 0xBBBB_0002,
                fraction_lost: 12,
                cumulative_lost: 7,
                highest_seq: 1234,
                jitter: 99
            }]
        }]
    );
}

#[test]
fn a_negative_cumulative_loss_keeps_its_sign() {
    let got = parse(&receiver_report(1, 2, 0, 0x00ff_fffe, 0));
    let Some(Packet::Report { blocks, .. }) = got.first() else { panic!("{got:?}") };
    assert_eq!(blocks.first().map(|b| b.cumulative_lost), Some(-2));
}

#[test]
fn a_compound_of_a_report_and_a_goodbye_gives_both() {
    let mut compound = receiver_report(1, 2, 0, 0, 0);
    compound.extend(goodbye(&[1]));
    let got = parse(&compound);
    assert_eq!(got.len(), 2);
    assert_eq!(got.get(1), Some(&Packet::Bye { sources: vec![1] }));
}

#[test]
fn a_sender_report_hands_over_its_blocks_after_the_sender_info() {
    let mut packet = vec![0x81, 200, 0, 12];
    packet.extend_from_slice(&5u32.to_be_bytes());
    packet.extend_from_slice(&[0; 20]);
    packet.extend_from_slice(receiver_report(5, 6, 3, 1, 1).get(8..).unwrap_or_default());
    let got = parse(&packet);
    let Some(Packet::Report { reporter: 5, blocks }) = got.first() else { panic!("{got:?}") };
    assert_eq!(blocks.first().map(|b| b.source), Some(6));
}

#[test]
fn what_is_no_report_first_is_nothing() {
    // A goodbye alone, a wrong version, padding on the first packet, noise.
    assert!(parse(&goodbye(&[1])).is_empty());
    let mut wrong = receiver_report(1, 2, 0, 0, 0);
    wrong[0] = 0x41;
    assert!(parse(&wrong).is_empty());
    let mut padded = receiver_report(1, 2, 0, 0, 0);
    padded[0] |= 0x20;
    assert!(parse(&padded).is_empty());
    assert!(parse(&[]).is_empty());
    assert!(parse(&[0xCE, 0xFA, 0xED, 0xFE]).is_empty(), "the hole-punch word of gortsplib");
    assert!(parse(&[0x80; 1500]).is_empty());
}

#[test]
fn a_packet_cut_short_or_lying_about_its_length_ends_the_reading() {
    let whole = receiver_report(1, 2, 0, 0, 0);
    for cut in 0..whole.len() {
        assert!(parse(whole.get(..cut).unwrap_or_default()).is_empty(), "cut at {cut}");
    }
    // A count of blocks the body does not hold.
    let mut greedy = receiver_report(1, 2, 0, 0, 0);
    greedy[0] = 0x80 | 5;
    assert!(parse(&greedy).is_empty());
}

#[test]
fn a_long_compound_is_read_up_to_the_bound() {
    let mut compound = Vec::new();
    for _ in 0..100 {
        compound.extend(receiver_report(1, 2, 0, 0, 0));
    }
    assert_eq!(parse(&compound).len(), MAX_PACKETS);
}

#[test]
fn the_report_sent_to_a_publisher_reads_back_as_a_report_with_its_block() {
    use oxrtc_depacketize::reception::Block;
    let block = Block {
        fraction_lost: 25,
        cumulative_lost: -3,
        highest_seq: 65537,
        jitter: 720,
        last_sr: 0x5678_9abc,
        delay_since_sr: 32768,
    };
    let packet = super::receiver_report(0x1111, 0x2222, &block);
    assert_eq!(packet.len() % 4, 0);
    let got = parse(&packet);
    let Some(Packet::Report { reporter: 0x1111, blocks }) = got.first() else { panic!("{got:?}") };
    let read = blocks.first().unwrap();
    assert_eq!((read.source, read.fraction_lost, read.cumulative_lost), (0x2222, 25, -3));
    assert_eq!((read.highest_seq, read.jitter), (65537, 720));
    // The SDES that follows is a packet of its own and is skipped as one.
    assert_eq!(got.len(), 1);
    // Its length field covers exactly what follows the report.
    assert_eq!(packet.get(32), Some(&0x81));
    assert_eq!(packet.get(33), Some(&202));
    let words = usize::from(u16::from_be_bytes([packet[34], packet[35]]));
    assert_eq!(32 + (words + 1) * 4, packet.len());
}

#[test]
fn a_sender_report_gives_its_ntp_and_rtp_times() {
    let mut packet = vec![0x80, 200, 0, 6];
    for word in [5u32, 111, 222, 333, 0, 0] {
        packet.extend_from_slice(&word.to_be_bytes());
    }
    let got = parse(&packet);
    assert!(got.contains(&Packet::Sender { ssrc: 5, ntp_seconds: 111, ntp_fraction: 222, rtp: 333 }), "{got:?}");
}
