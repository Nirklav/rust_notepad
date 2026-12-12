use std::io::{self, Read, Seek, Write};

use druid::Data;

use crate::error::AppError;
use crate::ui::password_text::PasswordText;
use crate::{aes, encrypted_note, hash};

const LEGACY_MARKER: [u8; 3] = *b"ENC";

enum ProtectedFormat {
    Legacy,
    Authenticated,
}

#[derive(Clone, Data, Debug, PartialEq)]
pub enum TabContent {
    Clear { text: String },
    Opened { text: String, password: String },
    Closed { password: PasswordText },
}

impl TabContent {
    pub fn new(password: Option<String>) -> Result<Self, AppError> {
        Ok(match password {
            None => TabContent::Clear {
                text: String::new(),
            },
            Some(password) => TabContent::Opened {
                text: String::new(),
                password,
            },
        })
    }

    pub fn read(file: &mut (impl Read + Seek)) -> Result<Self, AppError> {
        Self::read_content(file, false)
    }

    pub fn validate_backup(file: &mut (impl Read + Seek)) -> Result<(), AppError> {
        Self::read_content(file, true)?;
        Ok(())
    }

    fn read_content(file: &mut (impl Read + Seek), validate: bool) -> Result<Self, AppError> {
        match Self::protected_format(file)? {
            Some(format) => {
                if validate && matches!(format, ProtectedFormat::Authenticated) {
                    encrypted_note::validate(file)?;
                }
                Ok(TabContent::Closed {
                    password: PasswordText::new(),
                })
            }
            None => {
                let mut text = String::new();
                file.rewind()?;
                file.read_to_string(&mut text)?;
                Ok(TabContent::Clear { text })
            }
        }
    }

    fn protected_format(
        file: &mut (impl Read + Seek),
    ) -> Result<Option<ProtectedFormat>, AppError> {
        file.rewind()?;
        let mut header = [0; LEGACY_MARKER.len()];
        match file.read_exact(&mut header[..1]) {
            Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
            result => result?,
        }
        if header[0] == encrypted_note::MARKER[0] {
            // Keep damaged encrypted notes locked so unlock can report the error in the UI.
            return Ok(Some(ProtectedFormat::Authenticated));
        }
        if header[0] == LEGACY_MARKER[0] {
            match file.read_exact(&mut header[1..]) {
                Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
                result => result?,
            }
            if header == LEGACY_MARKER {
                return Ok(Some(ProtectedFormat::Legacy));
            }
        }
        Ok(None)
    }

    pub fn open(&self, file: &mut (impl Read + Seek)) -> Result<Self, AppError> {
        let TabContent::Closed { password } = self else {
            return Err(AppError::internal("File is not closed"));
        };
        let password = password.value();
        let text = match Self::protected_format(file)? {
            Some(ProtectedFormat::Authenticated) => encrypted_note::open(file, password)?,
            Some(ProtectedFormat::Legacy) => Self::open_legacy(file, password)?,
            None => return Err(AppError::InvalidEncryptedNote),
        };
        Ok(TabContent::Opened {
            text,
            password: password.to_owned(),
        })
    }

    fn open_legacy(file: &mut impl Read, password: &str) -> Result<String, AppError> {
        let mut verifier = [0; hash::STORAGE_HASH_SIZE];
        file.read_exact(&mut verifier)?;
        hash::storage_check(password, &verifier)?;

        let mut iv = [0; 16];
        file.read_exact(&mut iv)?;
        let key = hash::cypher(password);
        aes::decrypt(file, &iv, &key)
    }

    pub fn save(&self, file: &mut impl Write) -> Result<(), AppError> {
        match self {
            TabContent::Clear { text } => file.write_all(text.as_bytes())?,
            TabContent::Opened { text, password } => encrypted_note::save(file, text, password)?,
            TabContent::Closed { .. } => return Err(AppError::internal("Cannot save closed file")),
        }
        file.flush()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use druid::text::EditableText;

    use super::*;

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
            text: text.to_owned(),
            password: password.to_owned(),
        }
    }

    fn unlock(bytes: &[u8], password: &str) -> Result<TabContent, AppError> {
        let mut input = Cursor::new(bytes);
        let mut note = TabContent::read(&mut input)?;
        let TabContent::Closed { password: entry } = &mut note else {
            panic!("Expected a locked note");
        };
        *entry = PasswordText::from_str(password);
        note.open(&mut input)
    }

    #[test]
    fn saves_clear_and_protected_notes_through_short_writes() {
        let text = "A note spanning multiple AES blocks, with café and 📝.";
        let clear = TabContent::Clear {
            text: text.to_owned(),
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
        let note = protected("", "test password");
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
        assert_eq!(unlock(&first, "test password").unwrap(), note);
    }

    #[test]
    fn unlocks_legacy_fixture_and_migrates_it_on_save() {
        // Legacy header, fixed test salt and verifier, IV, and AES-CBC ciphertext.
        let legacy = b"ENC\x00\x01\x02\x03\x04\x05\x06\x07\x08\x09\x0a\x0b\x0c\x0d\x0e\x0f\
            \xaf\xee\x97\xc0\xf7\x38\x80\xc7\xc8\x8a\x98\xbc\x6f\xbb\xef\x87\
            \x21\x31\x29\x51\xab\x0a\x4e\x8d\xcd\x46\x3f\x92\x3d\xbb\xfb\xa0\
            \x10\x11\x12\x13\x14\x15\x16\x17\x18\x19\x1a\x1b\x1c\x1d\x1e\x1f\
            \xdd\x9d\x95\x28\x3c\x3b\x32\xb6\x41\x7f\x03\x6d\xf6\x2c\x7f\x2d\
            \x18\xa9\xfb\xb2\x73\x71\xe0\x71\x6a\x14\xff\xe8\x7e\x37\x40\xa0\
            \x58\xdf\x73\x38\x84\x67\xf6\xd3\x28\x5e\xe5\x50\x2f\x2d\x7f\xb6";
        let password = "legacy passphrase";
        assert!(matches!(
            unlock(legacy, "wrong password"),
            Err(AppError::InvalidPassword)
        ));
        let note = unlock(legacy, password).unwrap();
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
