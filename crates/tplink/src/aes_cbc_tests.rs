#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]
use super::*;

const KEY: [u8; BLOCK] = *b"0123456789abcdef";
const IV: [u8; BLOCK] = *b"fedcba9876543210";

#[test]
fn a_round_trip_restores_the_plaintext() {
    for plain in ["", "a", "exactly 16 bytes", "a plaintext longer than one AES block, to exercise chaining"] {
        let mut ciphertext = encrypt_cbc(&KEY, &IV, plain.as_bytes());
        let out = decrypt_cbc(&KEY, &IV, &mut ciphertext).expect("a part this crate encrypted decrypts");
        assert_eq!(out, plain.as_bytes());
    }
}

#[test]
fn the_iv_is_independent_between_two_calls() {
    let plain = b"the same plaintext twice";
    let mut first = encrypt_cbc(&KEY, &IV, plain);
    let mut second = encrypt_cbc(&KEY, &IV, plain);
    assert_eq!(first, second, "the IV is restored, not carried over: two parts encrypt alike");
    let out1 = decrypt_cbc(&KEY, &IV, &mut first).expect("decrypts");
    let out2 = decrypt_cbc(&KEY, &IV, &mut second).expect("decrypts");
    assert_eq!(out1, plain);
    assert_eq!(out2, plain);
}

#[test]
fn a_length_that_is_not_a_whole_number_of_blocks_is_refused() {
    let mut data = vec![0u8; 20];
    assert_eq!(decrypt_cbc(&KEY, &IV, &mut data), Err(CryptoError::BadLength(20)));
}

#[test]
fn an_empty_ciphertext_is_refused() {
    let mut data: Vec<u8> = Vec::new();
    assert_eq!(decrypt_cbc(&KEY, &IV, &mut data), Err(CryptoError::BadLength(0)));
}

#[test]
fn a_pad_byte_of_zero_is_refused() {
    // go2rtc indexes `b[n-padSize]` with no check at all; this unpad must not.
    let mut ciphertext = encrypt_cbc(&KEY, &IV, b"sixteen zero pad");
    set_plaintext_pad(&mut ciphertext, 0);
    assert_eq!(decrypt_cbc(&KEY, &IV, &mut ciphertext), Err(CryptoError::BadPadding));
}

#[test]
fn a_pad_byte_over_the_block_size_is_refused() {
    let mut ciphertext = encrypt_cbc(&KEY, &IV, b"short");
    set_plaintext_pad(&mut ciphertext, 200);
    assert_eq!(decrypt_cbc(&KEY, &IV, &mut ciphertext), Err(CryptoError::BadPadding));
}

#[test]
fn an_inconsistent_padding_is_refused_even_within_bounds() {
    // The last byte claims a pad of 2, but the byte before it does not match.
    let mut ciphertext = encrypt_cbc(&KEY, &IV, b"sixteen bytes!!!");
    set_plaintext_pad(&mut ciphertext, 2);
    assert_eq!(decrypt_cbc(&KEY, &IV, &mut ciphertext), Err(CryptoError::BadPadding));
}

/// Decrypts `ciphertext` to its padded plaintext, sets its last byte to
/// `pad`, and re-encrypts: lets a test corrupt exactly the byte the unpad
/// reads, without reasoning about ciphertext bytes it does not control.
fn set_plaintext_pad(ciphertext: &mut [u8], pad: u8) {
    let block_count = ciphertext.len() / BLOCK;
    let last_block = (block_count - 1) * BLOCK;
    let mut plain = ciphertext.to_vec();
    let cipher = aes::Aes128::new(&aes::cipher::Array::from(KEY));
    let mut prev = IV;
    for chunk in plain.as_chunks_mut::<BLOCK>().0 {
        let ct = *chunk;
        let mut block = aes::cipher::Array::from(*chunk);
        aes::cipher::BlockCipherDecrypt::decrypt_block(&cipher, &mut block);
        for (b, p) in block.iter_mut().zip(prev.iter()) {
            *b ^= *p;
        }
        chunk.copy_from_slice(block.as_ref());
        prev = ct;
    }
    *plain.last_mut().expect("at least one block") = pad;
    let mut prev = IV;
    for chunk in plain.as_chunks_mut::<BLOCK>().0 {
        for (b, p) in chunk.iter_mut().zip(prev.iter()) {
            *b ^= *p;
        }
        let mut block = aes::cipher::Array::from(*chunk);
        aes::cipher::BlockCipherEncrypt::encrypt_block(&cipher, &mut block);
        chunk.copy_from_slice(block.as_ref());
        prev = *chunk;
    }
    ciphertext[last_block..].copy_from_slice(&plain[last_block..]);
}
