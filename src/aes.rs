use std::io::{self, Read};

use crypto::aes::{cbc_decryptor, KeySize};
use crypto::blockmodes::NoPadding;
use crypto::buffer::{ReadBuffer, RefReadBuffer, RefWriteBuffer, WriteBuffer};
use zeroize::{Zeroize, Zeroizing};

use crate::encrypted_note::decode_plaintext;
use crate::error::AppError;

pub(crate) const BLOCK_LEN: usize = 16;

// AES-CBC is used only to read legacy notes.
pub fn decrypt(
    input: &mut impl Read,
    iv: &[u8; BLOCK_LEN],
    key: &[u8; 32],
    len: usize,
) -> Result<String, AppError> {
    let mut decryptor = cbc_decryptor(KeySize::KeySize256, key, iv, NoPadding);
    let mut ciphertext = [0; BLOCK_LEN];
    let mut scratch = Zeroizing::new([0; 2 * BLOCK_LEN]);
    let mut plaintext = Zeroizing::new(Vec::new());
    plaintext
        .try_reserve_exact(len)
        .map_err(|_| AppError::InvalidEncryptedNote)?;
    let mut remaining = len;

    loop {
        let mut filled = 0;
        while filled < ciphertext.len() {
            match input.read(&mut ciphertext[filled..]) {
                Ok(0) => break,
                Ok(count) => filled += count,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error) => return Err(error.into()),
            }
        }
        let eof = filled == 0;
        if (eof && remaining != 0) || (!eof && filled != BLOCK_LEN) {
            return Err(AppError::InvalidEncryptedNote);
        }
        remaining = remaining
            .checked_sub(filled)
            .ok_or(AppError::InvalidEncryptedNote)?;
        let mut input_buffer = RefReadBuffer::new(&ciphertext[..filled]);
        let mut output_buffer = RefWriteBuffer::new(&mut *scratch);
        decryptor.decrypt(&mut input_buffer, &mut output_buffer, eof)?;
        if input_buffer.remaining() != 0 {
            return Err(AppError::InvalidEncryptedNote);
        }
        let output_buffer = output_buffer.peek_read_buffer();
        let output = output_buffer.peek_remaining();
        if output.len() > len - plaintext.len() {
            return Err(AppError::InvalidEncryptedNote);
        }
        plaintext.extend_from_slice(output);
        if eof {
            break;
        }
    }

    let text_len = strip_padding(&plaintext)?.len();
    plaintext[text_len..].zeroize();
    plaintext.truncate(text_len);
    decode_plaintext(plaintext)
}

fn strip_padding(bytes: &[u8]) -> Result<&[u8], AppError> {
    let &last = bytes.last().ok_or(AppError::InvalidEncryptedNote)?;
    let count = usize::from(last);
    if !(1..=BLOCK_LEN).contains(&count) {
        return Err(AppError::InvalidEncryptedNote);
    }
    let end = bytes
        .len()
        .checked_sub(count)
        .ok_or(AppError::InvalidEncryptedNote)?;
    if bytes[end..].iter().any(|&byte| byte != last) {
        return Err(AppError::InvalidEncryptedNote);
    }
    Ok(&bytes[..end])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_valid_legacy_padding() {
        assert_eq!(strip_padding(b"legacy\x02\x02").unwrap(), b"legacy");
        assert_eq!(strip_padding(b"legacy\x01").unwrap(), b"legacy");
        assert!(strip_padding(&[BLOCK_LEN as u8; BLOCK_LEN])
            .unwrap()
            .is_empty());
    }

    #[test]
    fn rejects_invalid_legacy_padding() {
        for bytes in [
            b"".as_slice(),
            b"legacy\x00",
            b"legacy\x11",
            b"\x02",
            b"legacy\x01\x02",
        ] {
            assert!(matches!(
                strip_padding(bytes),
                Err(AppError::InvalidEncryptedNote)
            ));
        }
    }
}
