//! PEM text (RFC 7468) cut into its blocks. Only what a public-key file holds:
//! a label and the bytes between the markers; a block that is cut, nested or
//! not base64 is a refusal.

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;

/// The most a key file may hold: far above a certificate chain of a few
/// kilobytes, far below anything that costs to read.
pub const MAX_PEM_BYTES: usize = 64 * 1024;

/// The most blocks in one file.
pub const MAX_BLOCKS: usize = 64;

/// One `-----BEGIN label-----` block.
#[derive(Debug, PartialEq, Eq)]
pub struct Block {
    pub label: String,
    pub der: Vec<u8>,
}

/// Why the text is not PEM. Never quotes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PemError {
    TooLarge,
    /// No block at all.
    Empty,
    /// A BEGIN without its END, an END without its BEGIN, or a block inside a block.
    Unbalanced,
    /// More than [`MAX_BLOCKS`] blocks.
    TooMany,
    /// The body is not base64.
    Base64,
}

/// Reads every block of `text`. Text outside the markers is ignored (a
/// certificate file often carries a human-readable dump).
pub fn blocks(text: &str) -> Result<Vec<Block>, PemError> {
    if text.len() > MAX_PEM_BYTES {
        return Err(PemError::TooLarge);
    }
    let mut out = Vec::new();
    let mut open: Option<(String, String)> = None;
    for line in text.lines() {
        let line = line.trim();
        if let Some(label) = line.strip_prefix("-----BEGIN ").and_then(|l| l.strip_suffix("-----")) {
            if open.is_some() {
                return Err(PemError::Unbalanced);
            }
            open = Some((label.to_owned(), String::new()));
        } else if let Some(label) = line.strip_prefix("-----END ").and_then(|l| l.strip_suffix("-----")) {
            let Some((begun, body)) = open.take() else { return Err(PemError::Unbalanced) };
            if begun != label {
                return Err(PemError::Unbalanced);
            }
            if out.len() == MAX_BLOCKS {
                return Err(PemError::TooMany);
            }
            let der = STANDARD.decode(body.as_bytes()).map_err(|_| PemError::Base64)?;
            out.push(Block { label: begun, der });
        } else if let Some((_, body)) = open.as_mut() {
            // RFC 7468 headers ("Proc-Type: ...") are not part of a public key
            body.push_str(line);
        }
    }
    if open.is_some() {
        return Err(PemError::Unbalanced);
    }
    if out.is_empty() {
        return Err(PemError::Empty);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocks_are_cut_and_decoded() {
        let text = "noise\n-----BEGIN PUBLIC KEY-----\nAQID\nBA==\n-----END PUBLIC KEY-----\n\
                    -----BEGIN CERTIFICATE-----\nBQ==\n-----END CERTIFICATE-----\n";
        let found = blocks(text).unwrap();
        assert_eq!(found.len(), 2);
        assert_eq!(found[0], Block { label: "PUBLIC KEY".into(), der: vec![1, 2, 3, 4] });
        assert_eq!(found[1].label, "CERTIFICATE");
    }

    #[test]
    fn a_broken_file_is_refused_without_quoting_it() {
        assert_eq!(blocks("nothing here"), Err(PemError::Empty));
        assert_eq!(blocks("-----BEGIN A-----\nAQID\n"), Err(PemError::Unbalanced));
        assert_eq!(blocks("-----END A-----\n"), Err(PemError::Unbalanced));
        assert_eq!(blocks("-----BEGIN A-----\n-----BEGIN B-----\n"), Err(PemError::Unbalanced));
        assert_eq!(blocks("-----BEGIN A-----\nAQID\n-----END B-----\n"), Err(PemError::Unbalanced));
        assert_eq!(blocks("-----BEGIN A-----\n!!!!\n-----END A-----\n"), Err(PemError::Base64));
        assert_eq!(blocks(&"x".repeat(MAX_PEM_BYTES + 1)), Err(PemError::TooLarge));
    }

    #[test]
    fn the_number_of_blocks_is_bounded() {
        let one = "-----BEGIN A-----\nAQID\n-----END A-----\n";
        assert!(blocks(&one.repeat(MAX_BLOCKS)).is_ok());
        assert_eq!(blocks(&one.repeat(MAX_BLOCKS + 1)), Err(PemError::TooMany));
    }
}
