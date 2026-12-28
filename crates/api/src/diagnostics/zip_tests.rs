use super::*;

fn u16_at(bytes: &[u8], at: usize) -> usize {
    usize::from(u16::from_le_bytes([bytes[at], bytes[at + 1]]))
}

fn u32_at(bytes: &[u8], at: usize) -> usize {
    u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]]) as usize
}

/// A reader of what `Zip` writes: the end record, then the central directory,
/// then each local header and its data, with the CRC checked.
fn read(archive: &[u8]) -> Vec<(String, Vec<u8>)> {
    let end = archive.len() - 22;
    assert_eq!(u32_at(archive, end), 0x0605_4b50);
    let entries = u16_at(archive, end + 10);
    let mut central = u32_at(archive, end + 16);
    let mut files = Vec::new();
    for _ in 0..entries {
        assert_eq!(u32_at(archive, central), 0x0201_4b50);
        let crc = u32_at(archive, central + 16);
        let size = u32_at(archive, central + 24);
        let name_len = u16_at(archive, central + 28);
        let local = u32_at(archive, central + 42);
        let name = String::from_utf8(archive[central + 46..central + 46 + name_len].to_vec()).unwrap();
        assert_eq!(u32_at(archive, local), 0x0403_4b50);
        let local_name = u16_at(archive, local + 26);
        let start = local + 30 + local_name;
        let data = archive[start..start + size].to_vec();
        assert_eq!(crc32(&data) as usize, crc, "{name}");
        files.push((name, data));
        central += 46 + name_len;
    }
    assert_eq!(central, u32_at(archive, end + 16) + u32_at(archive, end + 12), "the directory ends where it says");
    files
}

#[test]
fn the_crc_is_zips() {
    assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
    assert_eq!(crc32(b""), 0);
}

#[test]
fn what_is_written_is_read_back_whole() {
    let mut zip = Zip::new();
    zip.add("one.txt", b"first").unwrap();
    zip.add("deux-\u{e9}t\u{e9}.txt", "été".as_bytes()).unwrap();
    zip.add("empty.txt", b"").unwrap();
    zip.add("big.bin", &vec![7u8; 100_000]).unwrap();
    let archive = zip.finish().unwrap();
    let files = read(&archive);
    assert_eq!(files.len(), 4);
    assert_eq!(files[0], ("one.txt".to_owned(), b"first".to_vec()));
    assert_eq!(files[1].0, "deux-\u{e9}t\u{e9}.txt");
    assert_eq!(files[2].1, b"");
    assert_eq!(files[3].1.len(), 100_000);
}

#[test]
fn an_empty_archive_is_the_end_record_alone() {
    let archive = Zip::new().finish().unwrap();
    assert_eq!(archive.len(), 22);
    assert!(read(&archive).is_empty());
}

#[test]
fn a_name_that_could_write_outside_the_folder_is_refused() {
    let mut zip = Zip::new();
    for name in ["", "../x", "a/b", "a\\b", "C:x", "x\ny", &"n".repeat(256)] {
        assert_eq!(zip.add(name, b"x"), Err(ZipError::Name), "{name:?}");
    }
}

#[test]
fn two_archives_of_the_same_content_are_the_same_bytes() {
    let make = || {
        let mut zip = Zip::new();
        zip.add("a.txt", b"same").unwrap();
        zip.finish().unwrap()
    };
    assert_eq!(make(), make());
}

#[test]
fn past_the_entry_cap_an_entry_is_refused() {
    let mut zip = Zip::new();
    for i in 0..MAX_ENTRIES {
        zip.add(&format!("f{i}"), b"").unwrap();
    }
    assert_eq!(zip.add("one-more", b""), Err(ZipError::Size));
}
