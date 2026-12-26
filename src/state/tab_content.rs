use std::fmt;
use std::io::{self, Read, Seek, SeekFrom, Write};

use zeroize::{Zeroize, Zeroizing};

use crate::error::AppError;
use crate::encrypted_note::EnvelopeFingerprint;
use crate::hash::Fingerprint;
use crate::state::note_text::NoteText;
use crate::ui::password_text::PasswordText;
use crate::{aes, encrypted_note, hash};

const LEGACY_MARKER: [u8; 3] = *b"ENC";
const LEGACY_HEADER_LEN: usize = LEGACY_MARKER.len() + hash::STORAGE_HASH_SIZE + aes::BLOCK_LEN;
const UTF8_BUFFER_LEN: usize = 8 * 1024;

#[cfg(test)]
// Legacy header, fixed test salt and verifier, IV, and AES-CBC ciphertext.
pub(super) const LEGACY_FIXTURE: &[u8] = b"ENC\x00\x01\x02\x03\x04\x05\x06\x07\x08\x09\x0a\x0b\x0c\x0d\x0e\x0f\
    \xaf\xee\x97\xc0\xf7\x38\x80\xc7\xc8\x8a\x98\xbc\x6f\xbb\xef\x87\
    \x21\x31\x29\x51\xab\x0a\x4e\x8d\xcd\x46\x3f\x92\x3d\xbb\xfb\xa0\
    \x10\x11\x12\x13\x14\x15\x16\x17\x18\x19\x1a\x1b\x1c\x1d\x1e\x1f\
    \xdd\x9d\x95\x28\x3c\x3b\x32\xb6\x41\x7f\x03\x6d\xf6\x2c\x7f\x2d\
    \x18\xa9\xfb\xb2\x73\x71\xe0\x71\x6a\x14\xff\xe8\x7e\x37\x40\xa0\
    \x58\xdf\x73\x38\x84\x67\xf6\xd3\x28\x5e\xe5\x50\x2f\x2d\x7f\xb6";

enum StoredNote {
    Unmarked,
    LegacyPrefixedText,
    Legacy(u64),
    MalformedLegacy,
    Authenticated,
}

#[derive(Clone, PartialEq)]
pub enum TabContent {
    Clear { text: NoteText },
    Opened { text: NoteText, password: String },
    Closed {
        password: PasswordText,
        error: Option<String>,
    },
}

impl fmt::Debug for TabContent {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Clear { .. } => "Clear { .. }",
            Self::Opened { .. } => "Opened { .. }",
            Self::Closed { .. } => "Closed { .. }",
        })
    }
}

impl Drop for TabContent {
    fn drop(&mut self) {
        if let Self::Opened { password, .. } = self {
            password.zeroize();
        }
    }
}

impl TabContent {
    pub fn closed() -> Self {
        Self::Closed {
            password: PasswordText::new(),
            error: None,
        }
    }

    pub fn new(password: Option<Zeroizing<String>>) -> Result<Self, AppError> {
        Ok(match password {
            None => TabContent::Clear {
                text: NoteText::new(),
            },
            Some(mut password) => TabContent::Opened {
                text: NoteText::new(),
                password: std::mem::take(&mut *password),
            },
        })
    }

    pub fn read(file: &mut (impl Read + Seek)) -> Result<Self, AppError> {
        Ok(match Self::read_format(file)? {
            StoredNote::Unmarked | StoredNote::LegacyPrefixedText => {
                let mut text = Zeroizing::new(String::new());
                file.rewind()?;
                file.read_to_string(&mut text)?;
                TabContent::Clear {
                    text: NoteText::from_zeroizing_string(text),
                }
            }
            // Keep damaged encrypted notes locked so unlock can report the error in the UI.
            StoredNote::Legacy(_) | StoredNote::MalformedLegacy | StoredNote::Authenticated => {
                TabContent::closed()
            }
        })
    }

    pub fn validate_backup(file: &mut (impl Read + Seek)) -> Result<(), AppError> {
        match Self::read_format(file)? {
            StoredNote::Unmarked => {
                file.rewind()?;
                if is_utf8(file)? {
                    Ok(())
                } else {
                    Err(io::Error::new(io::ErrorKind::InvalidData, "Invalid UTF-8 note").into())
                }
            }
            StoredNote::LegacyPrefixedText | StoredNote::Legacy(_) => Ok(()),
            StoredNote::MalformedLegacy => Err(AppError::InvalidEncryptedNote),
            StoredNote::Authenticated => encrypted_note::validate(file),
        }
    }

    fn read_format(file: &mut (impl Read + Seek)) -> Result<StoredNote, AppError> {
        file.rewind()?;
        let mut header = Zeroizing::new([0; LEGACY_MARKER.len()]);
        match file.read_exact(&mut header[..1]) {
            Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => {
                return Ok(StoredNote::Unmarked);
            }
            result => result?,
        }
        if header[0] == encrypted_note::MARKER[0] {
            return Ok(StoredNote::Authenticated);
        }
        if header[0] != LEGACY_MARKER[0] {
            return Ok(StoredNote::Unmarked);
        }
        match file.read_exact(&mut header[1..]) {
            Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => {
                return Ok(StoredNote::Unmarked);
            }
            result => result?,
        }
        if *header != LEGACY_MARKER {
            return Ok(StoredNote::Unmarked);
        }

        // A legacy envelope can also be valid UTF-8. Interpret those bytes as text.
        if is_utf8(file)? {
            return Ok(StoredNote::LegacyPrefixedText);
        }
        let len = file.seek(SeekFrom::End(0))?;
        let payload_len = len
            .checked_sub(LEGACY_HEADER_LEN as u64)
            .filter(|&len| len > 0 && len % aes::BLOCK_LEN as u64 == 0);
        Ok(match payload_len {
            Some(len) => StoredNote::Legacy(len),
            None => StoredNote::MalformedLegacy,
        })
    }

    pub fn open(
        &self,
        file: &mut (impl Read + Seek),
    ) -> Result<(Self, Option<EnvelopeFingerprint>), AppError> {
        let TabContent::Closed { password, .. } = self else {
            return Err(AppError::internal("File is not closed"));
        };
        let password = password.value();
        let (text, envelope) = match Self::read_format(file)? {
            StoredNote::Authenticated => {
                let (text, envelope) = encrypted_note::open(file, password)?;
                (text, Some(envelope))
            }
            StoredNote::Legacy(len) => {
                file.seek(SeekFrom::Start(LEGACY_MARKER.len() as u64))?;
                (Self::open_legacy(file, password, len)?, None)
            }
            StoredNote::Unmarked | StoredNote::LegacyPrefixedText | StoredNote::MalformedLegacy => {
                return Err(AppError::InvalidEncryptedNote);
            }
        };
        Ok((
            TabContent::Opened {
                text: NoteText::from_zeroizing_string(Zeroizing::new(text)),
                password: password.to_owned(),
            },
            envelope,
        ))
    }

    fn open_legacy(file: &mut impl Read, password: &str, len: u64) -> Result<String, AppError> {
        let mut verifier = [0; hash::STORAGE_HASH_SIZE];
        file.read_exact(&mut verifier)?;
        hash::storage_check(password, &verifier)?;

        let mut iv = [0; aes::BLOCK_LEN];
        file.read_exact(&mut iv)?;
        let key = hash::cypher(password);
        let len = usize::try_from(len).map_err(|_| AppError::InvalidEncryptedNote)?;
        aes::decrypt(file, &iv, &key, len)
    }

    pub(super) fn protected_text_fingerprint(&self) -> Option<Fingerprint> {
        let TabContent::Opened { text, .. } = self else {
            return None;
        };
        Some(text.fingerprint())
    }

    pub fn save(&self, file: &mut impl Write) -> Result<Option<EnvelopeFingerprint>, AppError> {
        let envelope = match self {
            TabContent::Clear { text } => {
                text.write_to(file)?;
                None
            }
            TabContent::Opened { text, password } => {
                Some(encrypted_note::save(file, text, password)?)
            }
            TabContent::Closed { .. } => return Err(AppError::internal("Cannot save closed file")),
        };
        file.flush()?;
        Ok(envelope)
    }
}

fn is_utf8(file: &mut impl Read) -> io::Result<bool> {
    let mut buffer = Zeroizing::new([0; UTF8_BUFFER_LEN]);
    let mut pending = 0;
    loop {
        let count = match file.read(&mut buffer[pending..]) {
            Ok(0) => return Ok(pending == 0),
            Ok(count) => count,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        };
        let bytes = &mut buffer[..pending + count];
        match std::str::from_utf8(bytes) {
            Ok(_) => pending = 0,
            Err(error) if error.error_len().is_none() => {
                // Carry the incomplete code point into the next read.
                let incomplete = error.valid_up_to()..bytes.len();
                pending = incomplete.len();
                bytes.copy_within(incomplete, 0);
            }
            Err(_) => return Ok(false),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;

    struct CountedReader<'a> {
        input: Cursor<&'a [u8]>,
        bytes_read: usize,
        max_read: usize,
    }

    impl Read for CountedReader<'_> {
        fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
            let len = buffer.len().min(self.max_read);
            let count = self.input.read(&mut buffer[..len])?;
            self.bytes_read += count;
            Ok(count)
        }
    }

    impl Seek for CountedReader<'_> {
        fn seek(&mut self, position: SeekFrom) -> io::Result<u64> {
            self.input.seek(position)
        }
    }

    #[derive(Default)]
    struct ShortWriter(Vec<u8>);

    impl Write for ShortWriter {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            let len = bytes.len().min(2);
            self.0.extend_from_slice(&bytes[..len]);
            Ok(len)
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    fn protected(text: &str, password: &str) -> TabContent {
        TabContent::Opened {
            text: NoteText::from(text),
            password: password.to_owned(),
        }
    }

    fn unlock(bytes: &[u8], password: &str) -> Result<TabContent, AppError> {
        let mut input = Cursor::new(bytes);
        let mut note = TabContent::read(&mut input)?;
        let TabContent::Closed {
            password: entry, ..
        } = &mut note
        else {
            panic!("Expected a locked note");
        };
        *entry = PasswordText::from_str(password);
        note.open(&mut input).map(|(note, _)| note)
    }

    #[test]
    fn reads_and_validates_clear_text_with_legacy_marker() {
        let suffix_len = LEGACY_HEADER_LEN + aes::BLOCK_LEN - LEGACY_MARKER.len();
        let aligned = format!("ENC{}", "é".repeat(suffix_len / 'é'.len_utf8()));
        assert_eq!(aligned.len(), LEGACY_HEADER_LEN + aes::BLOCK_LEN);

        for text in ["", "E", "EN", "ENC", "ENClosed café 📝", &aligned] {
            let mut input = Cursor::new(text.as_bytes());
            let note = TabContent::read(&mut input).unwrap();
            assert_eq!(note, TabContent::Clear { text: text.into() });
            TabContent::validate_backup(&mut input).unwrap();
            let mut saved = Vec::new();
            note.save(&mut saved).unwrap();
            assert_eq!(saved, text.as_bytes());
        }
    }

    #[test]
    fn scans_utf8_with_a_code_point_split_across_reads() {
        let text = format!("ENC{}📝", "a".repeat(UTF8_BUFFER_LEN - 1));
        assert_eq!(
            TabContent::read(&mut Cursor::new(text.as_bytes())).unwrap(),
            TabContent::Clear { text: text.clone().into() }
        );
        TabContent::validate_backup(&mut Cursor::new(text.as_bytes())).unwrap();

        let truncated = &text.as_bytes()[..text.len() - 1];
        assert!(matches!(
            TabContent::validate_backup(&mut Cursor::new(truncated)),
            Err(AppError::InvalidEncryptedNote)
        ));
    }

    #[test]
    fn legacy_detection_stops_reading_after_an_invalid_utf8_chunk() {
        let mut bytes = vec![0; LEGACY_HEADER_LEN + 2 * UTF8_BUFFER_LEN + 1];
        bytes[..4].copy_from_slice(b"ENC\xff");
        let scan_limit = LEGACY_MARKER.len() + UTF8_BUFFER_LEN;

        for len in [bytes.len() - 1, bytes.len()] {
            let mut input = CountedReader {
                input: Cursor::new(&bytes[..len]),
                bytes_read: 0,
                max_read: usize::MAX,
            };
            let mut note = TabContent::read(&mut input).unwrap();
            let TabContent::Closed { password, .. } = &mut note else {
                panic!("Expected a locked note");
            };
            assert!(input.bytes_read <= scan_limit);

            input.bytes_read = 0;
            let validation = TabContent::validate_backup(&mut input);
            if len == bytes.len() {
                assert!(matches!(validation, Err(AppError::InvalidEncryptedNote)));
            } else {
                validation.unwrap();
            }
            assert!(input.bytes_read <= scan_limit);

            *password = PasswordText::from_str("wrong password");
            input.bytes_read = 0;
            let opened = note.open(&mut input);
            if len == bytes.len() {
                assert!(matches!(opened, Err(AppError::InvalidEncryptedNote)));
            } else {
                assert!(matches!(opened, Err(AppError::InvalidPassword)));
            }
            assert!(input.bytes_read <= scan_limit + hash::STORAGE_HASH_SIZE);
        }
    }

    #[test]
    fn malformed_legacy_binary_loads_locked_and_fails_unlock_and_backup_validation() {
        let mut bytes = [0; LEGACY_HEADER_LEN + aes::BLOCK_LEN + 1];
        bytes[..LEGACY_MARKER.len()].copy_from_slice(&LEGACY_MARKER);
        bytes[LEGACY_MARKER.len()] = 0xff;

        for len in [
            LEGACY_MARKER.len() + 1,
            LEGACY_HEADER_LEN - 1,
            LEGACY_HEADER_LEN,
            LEGACY_HEADER_LEN + aes::BLOCK_LEN - 1,
            bytes.len(),
        ] {
            let payload = &bytes[..len];
            assert!(matches!(
                unlock(payload, "any password"),
                Err(AppError::InvalidEncryptedNote)
            ));
            assert!(matches!(
                TabContent::validate_backup(&mut Cursor::new(payload)),
                Err(AppError::InvalidEncryptedNote)
            ));
        }
    }

    #[test]
    fn saves_clear_and_protected_notes_through_short_writes() {
        let text = "A note spanning multiple AES blocks, with café and 📝.";
        let clear = TabContent::Clear {
            text: NoteText::from(text),
        };
        let mut clear_output = ShortWriter::default();
        clear.save(&mut clear_output).unwrap();
        assert_eq!(clear_output.0, text.as_bytes());

        let password = "test password";
        let note = protected(text, password);
        let mut encrypted_output = ShortWriter::default();
        note.save(&mut encrypted_output).unwrap();
        assert!(encrypted_output.0.starts_with(&encrypted_note::MARKER));
        TabContent::validate_backup(&mut Cursor::new(&encrypted_output.0)).unwrap();
        assert_eq!(unlock(&encrypted_output.0, password).unwrap(), note);
    }

    #[test]
    fn authenticated_notes_reject_wrong_password_and_corruption() {
        let mut bytes = Vec::new();
        let password = "correct password";
        protected("A protected note", password)
            .save(&mut bytes)
            .unwrap();
        assert!(matches!(
            unlock(&bytes, "wrong password"),
            Err(AppError::NoteAuthenticationFailed)
        ));

        let salt_start = encrypted_note::MARKER.len() + 1;
        let nonce_start = salt_start + 16;
        let ciphertext_start = nonce_start + 12;
        for index in [salt_start, nonce_start, ciphertext_start, bytes.len() - 1] {
            let mut damaged = bytes.clone();
            damaged[index] ^= 1;
            assert!(matches!(
                unlock(&damaged, password),
                Err(AppError::NoteAuthenticationFailed)
            ));
        }

        let prefix = &bytes[..encrypted_note::MARKER.len()];
        assert!(matches!(
            unlock(prefix, password),
            Err(AppError::InvalidEncryptedNote)
        ));
        assert!(matches!(
            TabContent::validate_backup(&mut Cursor::new(prefix)),
            Err(AppError::InvalidEncryptedNote)
        ));

        bytes[encrypted_note::MARKER.len()] = 0;
        assert!(matches!(
            unlock(&bytes, password),
            Err(AppError::UnsupportedEncryptedNoteVersion)
        ));
    }

    #[test]
    fn repeated_saves_use_fresh_salts_and_nonces_for_empty_notes() {
        let note = protected("", "");
        let mut first = Vec::new();
        let mut second = Vec::new();
        note.save(&mut first).unwrap();
        note.save(&mut second).unwrap();
        let first_salt = encrypted_note::MARKER.len() + 1;
        let first_nonce = first_salt + 16;
        let end_nonce = first_nonce + 12;
        assert_ne!(
            first[first_salt..first_nonce],
            second[first_salt..first_nonce]
        );
        assert_ne!(
            first[first_nonce..end_nonce],
            second[first_nonce..end_nonce]
        );
        assert_eq!(unlock(&first, "").unwrap(), note);
    }

    #[test]
    fn debug_output_redacts_note_content_and_passphrases() {
        for (note, expected) in [
            (
                TabContent::Clear {
                    text: "note body".into(),
                },
                "Clear { .. }",
            ),
            (protected("note body", "sample passphrase"), "Opened { .. }"),
            (
                TabContent::Closed {
                    password: PasswordText::from_str("sample passphrase"),
                    error: None,
                },
                "Closed { .. }",
            ),
        ] {
            assert_eq!(format!("{note:?}"), expected);
        }
    }

    #[test]
    fn unlocks_legacy_fixture_and_migrates_it_on_save() {
        let legacy = LEGACY_FIXTURE;
        let password = "legacy passphrase";
        TabContent::validate_backup(&mut Cursor::new(legacy)).unwrap();
        assert!(matches!(
            unlock(legacy, "wrong password"),
            Err(AppError::InvalidPassword)
        ));
        let mut input = CountedReader {
            input: Cursor::new(legacy),
            bytes_read: 0,
            max_read: 3,
        };
        let locked = TabContent::Closed {
            password: PasswordText::from_str(password),
            error: None,
        };
        let (note, _) = locked.open(&mut input).unwrap();
        assert_eq!(
            note,
            protected("A legacy note for the migration test.", password)
        );

        let mut migrated = Vec::new();
        note.save(&mut migrated).unwrap();
        assert!(migrated.starts_with(&encrypted_note::MARKER));
        assert_eq!(unlock(&migrated, password).unwrap(), note);
    }
}
