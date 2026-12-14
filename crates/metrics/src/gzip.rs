//! gzip for a scrape page (`Accept-Encoding: gzip`): the pure-Rust deflate
//! of `miniz_oxide` through `flate2`, no C code and no `unsafe`.

use std::io::Write;

use flate2::Compression;
use flate2::write::GzEncoder;

/// `body` as a gzip stream (level 6: the usual balance of size and CPU), or
/// `None` if the encoder failed.
#[must_use]
pub fn compress(body: &[u8]) -> Option<Vec<u8>> {
    let mut encoder = GzEncoder::new(Vec::with_capacity(body.len() / 6), Compression::new(6));
    encoder.write_all(body).ok()?;
    encoder.finish().ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;

    #[test]
    fn a_page_reads_back_the_same_and_is_smaller() {
        let page = "paths_inbound_bytes{name=\"cam\",state=\"ready\"} 1234567\n".repeat(200);
        let z = compress(page.as_bytes()).expect("gzip");
        assert!(z.len() < page.len() / 10);
        assert_eq!(&z[..2], &[0x1f, 0x8b], "the gzip magic");
        let mut back = String::new();
        flate2::read::GzDecoder::new(&z[..]).read_to_string(&mut back).expect("gunzip");
        assert_eq!(back, page);
    }
}
