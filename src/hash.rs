use std::io::{self, Read};

use pbkdf2::pbkdf2_hmac;
use sha2::{Digest, Sha256};
use sha3::Sha3_256;
use subtle::ConstantTimeEq;
use zeroize::Zeroizing;

use crate::error::AppError;

pub const STORAGE_HASH_SIZE: usize = 48;
pub(crate) type Fingerprint = [u8; 32];

pub(crate) fn fingerprint(parts: &[&[u8]]) -> Fingerprint {
    let mut hasher = Sha256::new();
    for part in parts {
        hasher.update(part);
    }
    hasher.finalize().into()
}

pub(crate) fn fingerprint_reader(mut reader: impl Read) -> io::Result<Fingerprint> {
    let mut hasher = Sha256::new();
    let mut buffer = [0; 8 * 1024];
    loop {
        match reader.read(&mut buffer) {
            Ok(0) => return Ok(hasher.finalize().into()),
            Ok(count) => hasher.update(&buffer[..count]),
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        }
    }
}

const PRE_SALT: &str =
    "Bk8UdO46oAUe+nY1Dt5hMzazudCqegmrXta0/caJxQUjy6QcWU8FNbdAynFE+Qbyy6CYEY1sFfeTThN9IjU/u";
const POST_SALT: &str =
    "+QYlwnvqv+O9oBfmpJNK2wYf7MsWEFvnJUh/aW75DbNJHpNO59D9b+NDVfU7uiP05oJzDsGVUhi5ig1YdDqjz";

// The legacy format uses separate values for decryption and password verification.
pub fn cypher(password: &str) -> Zeroizing<[u8; 32]> {
    let mut hasher = Sha3_256::new();
    hasher.update(PRE_SALT.as_bytes());
    hasher.update(password.as_bytes());
    hasher.update(POST_SALT.as_bytes());

    let mut key = Zeroizing::new([0; 32]);
    hasher.finalize_into((&mut *key).into());
    key
}

pub fn storage_check(password: &str, hash_bytes: &[u8; STORAGE_HASH_SIZE]) -> Result<(), AppError> {
    let salt = &hash_bytes[..16];
    let input_dk = &hash_bytes[16..];
    let mut dk = Zeroizing::new([0; 32]);
    pbkdf2_hmac::<Sha3_256>(password.as_bytes(), salt, 100, &mut *dk);

    if bool::from(input_dk.ct_eq(&*dk)) {
        Ok(())
    } else {
        Err(AppError::InvalidPassword)
    }
}
