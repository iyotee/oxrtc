//! The body of the HTTP tunnel's `POST`: base64 that never ends.
//!
//! FFmpeg 8.0.1 and gortsplib (MediaMTX 1.21.3) both encode each RTSP request
//! on its own and write one after the other, so `=` padding appears in the
//! middle of the body (`...Cg==REVTQ1JJ...`); QuickTime's own specification
//! allows line breaks. The decoder therefore works one quantum of four
//! characters at a time, wherever a read was cut, skips blanks and line breaks,
//! and starts afresh after a padded quantum.
//!
//! It holds three characters at most, and what it appends is never more than
//! three quarters of the input and those three.

/// Why the body is refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum Base64Error {
    /// A character outside the base64 alphabet.
    #[error("a character that is not base64 in the tunnel's body")]
    Character,
    /// `=` where a quantum cannot be padded.
    #[error("misplaced base64 padding in the tunnel's body")]
    Padding,
}

/// What `=` is held as.
const PAD: u8 = 64;

/// The decoder's state: the characters of the quantum not yet complete.
#[derive(Debug, Default, Clone)]
pub struct Base64Stream {
    quantum: [u8; 4],
    held: usize,
}

impl Base64Stream {
    /// A decoder at the start of a body.
    pub fn new() -> Self {
        Self::default()
    }

    /// Decodes the next bytes of the body, appending to `out`.
    ///
    /// # Errors
    ///
    /// [`Base64Error`] for bytes that are not base64; what preceded them has
    /// been appended, and the body is to be given up.
    pub fn decode(&mut self, input: &[u8], out: &mut Vec<u8>) -> Result<(), Base64Error> {
        out.reserve(input.len() / 4 * 3 + 3);
        for &byte in input {
            let value = match byte {
                b'A'..=b'Z' => byte - b'A',
                b'a'..=b'z' => byte - b'a' + 26,
                b'0'..=b'9' => byte - b'0' + 52,
                b'+' => 62,
                b'/' => 63,
                b'=' => PAD,
                b' ' | b'\t' | b'\r' | b'\n' => continue,
                _ => return Err(Base64Error::Character),
            };
            // `=` only as the third or fourth character, and nothing but
            // `=` after a third that was one.
            let third_was_padding = self.held == 3 && self.quantum.get(2) == Some(&PAD);
            if (value == PAD && self.held < 2) || (value != PAD && third_was_padding) {
                return Err(Base64Error::Padding);
            }
            if let Some(slot) = self.quantum.get_mut(self.held) {
                *slot = value;
            }
            self.held += 1;
            if self.held == 4 {
                self.flush(out);
            }
        }
        Ok(())
    }

    /// The bytes of a complete quantum.
    fn flush(&mut self, out: &mut Vec<u8>) {
        let [a, b, c, d] = self.quantum;
        self.held = 0;
        out.push((a << 2) | (b >> 4));
        if c == PAD {
            return;
        }
        out.push((b << 4) | (c >> 2));
        if d != PAD {
            out.push((c << 6) | d);
        }
    }

    /// Characters held, waiting for the rest of their quantum (0 to 3).
    pub fn held(&self) -> usize {
        self.held
    }
}

#[cfg(test)]
mod tests {
    use base64::Engine as _;
    use base64::engine::general_purpose::STANDARD;

    use super::*;

    fn decode(chunks: &[&[u8]]) -> Result<Vec<u8>, Base64Error> {
        let mut stream = Base64Stream::new();
        let mut out = Vec::new();
        for chunk in chunks {
            stream.decode(chunk, &mut out)?;
        }
        Ok(out)
    }

    #[test]
    fn requests_encoded_one_by_one_are_read_back_whatever_the_cuts() {
        // Every length of the last quantum: no, one and two padding characters.
        let requests: [&[u8]; 4] = [b"OPTIONS * RTSP/1.0\r\n\r\n", b"a", b"ab", b"abc"];
        let body: String = requests.iter().map(|r| STANDARD.encode(r)).collect();
        assert!(body.contains("==") && body.trim_end_matches('=').contains('='));
        let want: Vec<u8> = requests.concat();
        for cut in 0..=body.len() {
            let (a, b) = body.as_bytes().split_at(cut);
            assert_eq!(decode(&[a, b]).unwrap(), want, "cut at {cut}");
        }
        let one_by_one: Vec<&[u8]> = body.as_bytes().chunks(1).collect();
        assert_eq!(decode(&one_by_one).unwrap(), want);
    }

    #[test]
    fn line_breaks_and_blanks_are_skipped() {
        assert_eq!(decode(&[b"T1BU\r\nSU9\r\n", b" OUw=\t=\r\n"]).unwrap(), b"OPTIONS");
        assert_eq!(decode(&[b"YQ=", b"\r\n="]).unwrap(), b"a");
    }

    #[test]
    fn what_is_not_base64_is_refused() {
        assert_eq!(decode(&[b"T1B-"]), Err(Base64Error::Character));
        assert_eq!(decode(&[b"T1B_"]), Err(Base64Error::Character));
        assert_eq!(decode(&[b"=AAA"]), Err(Base64Error::Padding));
        assert_eq!(decode(&[b"A=AA"]), Err(Base64Error::Padding));
        assert_eq!(decode(&[b"AA=A"]), Err(Base64Error::Padding));
    }

    #[test]
    fn an_unfinished_quantum_is_held_and_bounded() {
        let mut stream = Base64Stream::new();
        let mut out = Vec::new();
        stream.decode(b"T1BUSU9", &mut out).unwrap();
        assert_eq!((out.as_slice(), stream.held()), (&b"OPT"[..], 3));
    }

    #[test]
    fn every_byte_value_survives() {
        let all: Vec<u8> = (0..=255).collect();
        assert_eq!(decode(&[STANDARD.encode(&all).as_bytes()]).unwrap(), all);
    }
}
