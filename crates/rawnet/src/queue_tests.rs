use tokio::io::AsyncReadExt;

use super::*;

#[tokio::test]
async fn datagrams_come_back_as_one_stream_several_to_a_read() {
    let (producer, mut reader) = queue(1 << 20);
    for n in 0..10_u8 {
        assert!(producer.push(&[n; 100]));
    }
    assert_eq!(producer.queued(), 1000);
    let mut buf = vec![0; 4096];
    let n = reader.read(&mut buf).await.unwrap();
    assert_eq!(n, 1000, "every datagram queued is in the one read");
    assert_eq!(buf[0], 0);
    assert_eq!(buf[999], 9);
    assert_eq!(producer.queued(), 0);
}

#[tokio::test]
async fn a_read_smaller_than_a_datagram_takes_it_in_pieces() {
    let (producer, mut reader) = queue(1 << 20);
    assert!(producer.push(&(0..=255).collect::<Vec<u8>>()));
    let mut got = Vec::new();
    let mut buf = [0_u8; 100];
    while got.len() < 256 {
        let n = reader.read(&mut buf).await.unwrap();
        got.extend_from_slice(&buf[..n]);
    }
    assert_eq!(got, (0..=255).collect::<Vec<u8>>());
}

#[tokio::test]
async fn a_full_queue_sheds_the_datagram_and_frees_room_as_it_is_read() {
    let (producer, mut reader) = queue(300);
    assert!(producer.push(&[1; 200]));
    assert!(!producer.push(&[2; 200]), "over the bound");
    assert_eq!(producer.queued(), 200);
    let mut buf = [0_u8; 512];
    assert_eq!(reader.read(&mut buf).await.unwrap(), 200);
    assert!(producer.push(&[3; 200]));
}

#[tokio::test]
async fn the_stream_ends_when_the_producer_goes_and_not_before_what_is_queued() {
    let (producer, mut reader) = queue(1 << 20);
    assert!(producer.push(b"last"));
    drop(producer);
    let mut all = Vec::new();
    reader.read_to_end(&mut all).await.unwrap();
    assert_eq!(all, b"last");
}

#[tokio::test]
async fn a_reader_that_is_gone_refuses_without_leaking_the_count() {
    let (producer, reader) = queue(1 << 20);
    drop(reader);
    assert!(!producer.push(b"x"));
    assert_eq!(producer.queued(), 0);
}
