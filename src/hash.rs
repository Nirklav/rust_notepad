use crypto::digest::Digest;
use crypto::hmac::Hmac;
use crypto::sha3::Sha3;
use zeroize::Zeroizing;

use crate::error::AppError;

pub const STORAGE_HASH_SIZE: usize = 48;

const PRE_SALT: &str =
    "Bk8UdO46oAUe+nY1Dt5hMzazudCqegmrXta0/caJxQUjy6QcWU8FNbdAynFE+Qbyy6CYEY1sFfeTThN9IjU/u";
const POST_SALT: &str =
    "+QYlwnvqv+O9oBfmpJNK2wYf7MsWEFvnJUh/aW75DbNJHpNO59D9b+NDVfU7uiP05oJzDsGVUhi5ig1YdDqjz";

// The legacy format uses separate values for decryption and password verification.
pub fn cypher(password: &str) -> Zeroizing<[u8; 32]> {
    let mut hasher = Sha3::sha3_256();
    hasher.input_str(PRE_SALT);
    hasher.input_str(password);
    hasher.input_str(POST_SALT);

    let mut key = Zeroizing::new([0; 32]);
    hasher.result(&mut *key);
    key
}

pub fn storage_check(password: &str, hash_bytes: &[u8; STORAGE_HASH_SIZE]) -> Result<(), AppError> {
    let salt = &hash_bytes[..16];
    let input_dk = &hash_bytes[16..];
    let mut mac = Hmac::new(Sha3::sha3_256(), password.as_bytes());
    let mut dk = Zeroizing::new([0; 32]);
    crypto::pbkdf2::pbkdf2(&mut mac, salt, 100, &mut *dk);

    if crypto::util::fixed_time_eq(input_dk, &*dk) {
        Ok(())
    } else {
        Err(AppError::InvalidPassword)
    }
}
