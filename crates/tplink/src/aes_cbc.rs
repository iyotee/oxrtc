//! AES-128-CBC over the `aes` crate's block cipher, written by hand: a
//! Tapo/Vigi part restores the IV before every decrypt (go2rtc's
//! `cbcMode.SetIV`, because one TCP connection carries many parts, each
//! independently padded), which the `cbc` crate's streaming `Decryptor`
//! does not let a caller do without rebuilding it. PKCS7 unpadding here is
//! strict - go2rtc's own decrypter trusts the last byte outright
//! (`n - padSize` with no bound check); this one refuses a pad of `0`,
//! over the block size, or over the plaintext's own length, so a short or
//! corrupt part is an error, never a slice that panics or leaks the next
//! part's bytes.

use aes::Aes128;
#[cfg(any(test, feature = "fake"))]
use aes::cipher::BlockCipherEncrypt;
use aes::cipher::{Array, BlockCipherDecrypt, KeyInit};
use thiserror::Error;

/// AES's block size, and this module's unit of work.
pub(crate) const BLOCK: usize = 16;

/// Why a part's ciphertext could not be turned back into its plaintext.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub(crate) enum CryptoError {
    /// Not a whole number of blocks, or empty.
    #[error("ciphertext of {0} bytes is not a whole number of 16-byte blocks")]
    BadLength(usize),
    /// The last block's PKCS7 padding is not one this unpad accepts.
    #[error("bad padding")]
    BadPadding,
}

/// Decrypts `data` in place under CBC, the IV restored for this call alone,
/// and removes its PKCS7 padding; `data` is cut to the plaintext's length.
/// `data.len()` must be a positive multiple of [`BLOCK`].
pub(crate) fn decrypt_cbc<'d>(
    key: &[u8; BLOCK],
    iv: &[u8; BLOCK],
    data: &'d mut [u8],
) -> Result<&'d [u8], CryptoError> {
    if data.is_empty() || !data.len().is_multiple_of(BLOCK) {
        return Err(CryptoError::BadLength(data.len()));
    }
    let cipher = Aes128::new(&Array::from(*key));
    let mut prev = *iv;
    for chunk in data.as_chunks_mut::<BLOCK>().0 {
        let ciphertext = *chunk;
        let mut block = Array::from(ciphertext);
        cipher.decrypt_block(&mut block);
        for (b, p) in block.iter_mut().zip(prev.iter()) {
            *b ^= *p;
        }
        chunk.copy_from_slice(block.as_ref());
        prev = ciphertext;
    }
    let plaintext_len = unpad_len(data)?;
    Ok(data.get(..plaintext_len).unwrap_or(&[]))
}

/// The plaintext length PKCS7 unpadding gives, or why it refuses `data`'s
/// last byte as a pad size.
fn unpad_len(data: &[u8]) -> Result<usize, CryptoError> {
    let pad = usize::from(*data.last().unwrap_or(&0));
    if pad == 0 || pad > BLOCK || pad > data.len() {
        return Err(CryptoError::BadPadding);
    }
    let tail_start = data.len().saturating_sub(pad);
    let tail = data.get(tail_start..).unwrap_or(&[]);
    if tail.iter().any(|&b| usize::from(b) != pad) {
        return Err(CryptoError::BadPadding);
    }
    Ok(tail_start)
}

/// Encrypts `data` in place under CBC with the IV restored for this call
/// alone, no padding added: `data.len()` must be a multiple of [`BLOCK`] (a
/// trailing partial block is left as it is). The fake camera pads on its own
/// so that it can write a padding this crate's unpad refuses.
#[cfg(any(test, feature = "fake"))]
pub(crate) fn encrypt_blocks(key: &[u8; BLOCK], iv: &[u8; BLOCK], data: &mut [u8]) {
    let cipher = Aes128::new(&Array::from(*key));
    let mut prev = *iv;
    for chunk in data.as_chunks_mut::<BLOCK>().0 {
        for (b, p) in chunk.iter_mut().zip(prev.iter()) {
            *b ^= *p;
        }
        let mut block = Array::from(*chunk);
        cipher.encrypt_block(&mut block);
        chunk.copy_from_slice(block.as_ref());
        prev = *chunk;
    }
}

/// Encrypts `plain` under CBC with fresh PKCS7 padding, the IV restored for
/// this call alone: the inverse of [`decrypt_cbc`], used by this crate's
/// own tests.
#[cfg(test)]
pub(crate) fn encrypt_cbc(key: &[u8; BLOCK], iv: &[u8; BLOCK], plain: &[u8]) -> Vec<u8> {
    let pad = BLOCK - (plain.len() % BLOCK);
    let mut data = Vec::with_capacity(plain.len() + pad);
    data.extend_from_slice(plain);
    data.resize(plain.len() + pad, u8::try_from(pad).unwrap_or(BLOCK as u8));
    encrypt_blocks(key, iv, &mut data);
    data
}

#[cfg(test)]
#[path = "aes_cbc_tests.rs"]
mod tests;
