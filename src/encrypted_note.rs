use std::io::{self, Read, Seek, SeekFrom, Write};

use aes_gcm::{aead::AeadInOut, Aes256Gcm, KeyInit, P_MAX};
use argon2::{Algorithm, Argon2, Block, Params, Version};
use zeroize::{Zeroize, Zeroizing};

use crate::error::AppError;
use crate::hash::{self, Fingerprint};

// The leading byte cannot occur in UTF-8. The format version fixes both the
// layout (marker, version, salt, nonce, ciphertext, tag) and the KDF parameters.
pub const MARKER: [u8; 3] = *b"\xffNP";
const FORMAT_VERSION: u8 = 1;
const SALT_LEN: usize = 16;
const NONCE_LEN: usize = 12;
const TAG_LEN: usize = 16;
const SALT_START: usize = MARKER.len() + 1;
const NONCE_START: usize = SALT_START + SALT_LEN;
const HEADER_LEN: usize = NONCE_START + NONCE_LEN;

#[derive(Clone)]
pub(crate) struct EnvelopeFingerprint {
    digest: Fingerprint,
    len: u64,
}

impl EnvelopeFingerprint {
    fn new(header: &[u8; HEADER_LEN], payload: &[u8]) -> Self {
        Self {
            digest: hash::fingerprint(&[header, payload]),
            len: HEADER_LEN as u64 + payload.len() as u64,
        }
    }

    pub(crate) fn matches(&self, reader: impl Read, len: u64) -> io::Result<bool> {
        if len != self.len {
            return Ok(false);
        }
        // Allow one extra byte to detect a file that grew after the length check.
        Ok(hash::fingerprint_reader(reader.take(self.len + 1))? == self.digest)
    }
}

pub fn validate(file: &mut (impl Read + Seek)) -> Result<(), AppError> {
    read_header(file)?;
    payload_len(file.seek(SeekFrom::End(0))?)?;
    Ok(())
}

pub fn open(
    file: &mut (impl Read + Seek),
    password: &str,
) -> Result<(String, EnvelopeFingerprint), AppError> {
    let header = read_header(file)?;
    let len = payload_len(file.seek(SeekFrom::End(0))?)?;
    file.seek(SeekFrom::Start(HEADER_LEN as u64))?;
    let mut bytes = Zeroizing::new(Vec::new());
    bytes
        .try_reserve_exact(len)
        .map_err(|_| AppError::InvalidEncryptedNote)?;
    bytes.resize(len, 0);
    read_exact(file, &mut bytes)?;
    match file.read_exact(&mut [0; 1]) {
        Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => (),
        Err(error) => return Err(error.into()),
        Ok(()) => return Err(AppError::InvalidEncryptedNote),
    }

    let envelope = EnvelopeFingerprint::new(&header, &bytes);
    let nonce: [u8; NONCE_LEN] = header[NONCE_START..]
        .try_into()
        .map_err(|_| AppError::InvalidEncryptedNote)?;
    let cipher = cipher(password, &header[SALT_START..NONCE_START])?;
    cipher
        .decrypt_in_place(&nonce.into(), &header, &mut *bytes)
        .map_err(|_| AppError::NoteAuthenticationFailed)?;
    Ok((decode_plaintext(bytes)?, envelope))
}

pub(crate) fn decode_plaintext(mut bytes: Zeroizing<Vec<u8>>) -> Result<String, AppError> {
    String::from_utf8(std::mem::take(&mut *bytes)).map_err(|error| {
        error.into_bytes().zeroize();
        AppError::InvalidEncryptedNote
    })
}

pub fn save(
    file: &mut impl Write,
    text: &str,
    password: &str,
) -> Result<EnvelopeFingerprint, AppError> {
    let plaintext_len = u64::try_from(text.len()).map_err(|_| AppError::NoteEncryptionFailed)?;
    if plaintext_len > P_MAX {
        return Err(AppError::NoteEncryptionFailed);
    }

    let mut header = [0; HEADER_LEN];
    header[..MARKER.len()].copy_from_slice(&MARKER);
    header[MARKER.len()] = FORMAT_VERSION;
    getrandom::getrandom(&mut header[SALT_START..NONCE_START])?;
    let mut nonce = [0; NONCE_LEN];
    getrandom::getrandom(&mut nonce)?;
    header[NONCE_START..].copy_from_slice(&nonce);

    let cipher = cipher(password, &header[SALT_START..NONCE_START])?;
    let mut bytes = Zeroizing::new(Vec::new());
    let capacity = text
        .len()
        .checked_add(TAG_LEN)
        .ok_or(AppError::NoteEncryptionFailed)?;
    bytes
        .try_reserve_exact(capacity)
        .map_err(|_| AppError::NoteEncryptionFailed)?;
    bytes.extend_from_slice(text.as_bytes());
    cipher
        .encrypt_in_place(&nonce.into(), &header, &mut *bytes)
        .map_err(|_| AppError::NoteEncryptionFailed)?;

    file.write_all(&header)?;
    file.write_all(&bytes)?;
    Ok(EnvelopeFingerprint::new(&header, &bytes))
}

fn read_header(file: &mut (impl Read + Seek)) -> Result<[u8; HEADER_LEN], AppError> {
    file.rewind()?;
    let mut header = [0; HEADER_LEN];
    read_exact(file, &mut header)?;
    if !header.starts_with(&MARKER) {
        return Err(AppError::InvalidEncryptedNote);
    }
    if header[MARKER.len()] != FORMAT_VERSION {
        return Err(AppError::UnsupportedEncryptedNoteVersion);
    }
    Ok(header)
}

fn payload_len(file_len: u64) -> Result<usize, AppError> {
    let len = file_len
        .checked_sub(HEADER_LEN as u64)
        .ok_or(AppError::InvalidEncryptedNote)?;
    if !(TAG_LEN as u64..=P_MAX + TAG_LEN as u64).contains(&len) {
        return Err(AppError::InvalidEncryptedNote);
    }
    isize::try_from(len)
        .map(|len| len as usize)
        .map_err(|_| AppError::InvalidEncryptedNote)
}

fn read_exact(file: &mut impl Read, bytes: &mut [u8]) -> Result<(), AppError> {
    match file.read_exact(bytes) {
        Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => {
            Err(AppError::InvalidEncryptedNote)
        }
        result => Ok(result?),
    }
}

fn cipher(password: &str, salt: &[u8]) -> Result<Aes256Gcm, AppError> {
    let mut key = Zeroizing::new([0; 32]);
    // Version 1 uses 19 MiB, two passes and one lane. File data cannot change these costs.
    let params = Params::new(19 * 1024, 2, 1, Some(key.len()))
        .map_err(|_| AppError::NoteKeyDerivationFailed)?;
    let block_count = params.block_count();
    let mut memory = Zeroizing::new(Vec::new());
    memory
        .try_reserve_exact(block_count)
        .map_err(|_| AppError::NoteKeyDerivationFailed)?;
    memory.resize(block_count, Block::default());
    Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
        .hash_password_into_with_memory(password.as_bytes(), salt, &mut *key, &mut *memory)
        .map_err(|_| AppError::NoteKeyDerivationFailed)?;
    Ok(Aes256Gcm::new((&*key).into()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_plaintext_in_the_buffer_it_already_owns() {
        let bytes = Zeroizing::new("Note with café and 📝".as_bytes().to_vec());
        let allocation = bytes.as_ptr();
        let note = decode_plaintext(bytes).unwrap();
        assert_eq!(note.as_ptr(), allocation);
        assert_eq!(note, "Note with café and 📝");
        assert!(matches!(
            decode_plaintext(Zeroizing::new(vec![0xff])),
            Err(AppError::InvalidEncryptedNote)
        ));
    }

    #[test]
    fn checks_payload_bounds_without_allocating_the_payload() {
        let min_file_len = (HEADER_LEN + TAG_LEN) as u64;
        assert!(matches!(
            payload_len(min_file_len - 1),
            Err(AppError::InvalidEncryptedNote)
        ));
        assert_eq!(payload_len(min_file_len).unwrap(), TAG_LEN);
        let max_payload = (P_MAX + TAG_LEN as u64).min(isize::MAX as u64);
        let max_file_len = HEADER_LEN as u64 + max_payload;
        assert_eq!(payload_len(max_file_len).unwrap(), max_payload as usize);
        assert!(matches!(
            payload_len(max_file_len + 1),
            Err(AppError::InvalidEncryptedNote)
        ));
    }
}
