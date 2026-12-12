use std::fs::File;
use std::io::{Cursor, Read, Seek, SeekFrom, Write};
use druid::{Data};
use crate::error::AppError;
use crate::{gen, hash};
use crate::aes::Aes;
use crate::ui::password_text::PasswordText;

const HEADER : [u8; 3] = [b'E', b'N', b'C'];

#[derive(Clone, Data, Debug, PartialEq)]
pub enum TabContent {
    Clear {
        text: String
    },
    Opened {
        text: String,
        password: String
    },
    Closed {
        password: PasswordText
    }
}

impl TabContent {
    pub fn new(password: Option<String>) -> Result<Self, AppError> {
        Ok(match password {
            None => TabContent::Clear {
                text: String::new()
            },
            Some(password) => TabContent::Opened {
                text: String::new(),
                password
            }
        })
    }

    pub fn read(file: &mut File) -> Result<Self, AppError> {
        let mut header = [0u8; 3];
        if let Ok(_) = file.read_exact(&mut header) {
            if header == HEADER {
                return Ok(TabContent::Closed {
                    password: PasswordText::new()
                })
            }
        }

        let mut text = String::new();
        file.seek(SeekFrom::Start(0))?;
        file.read_to_string(&mut text)?;
        Ok(TabContent::Clear {
            text
        })
    }

    pub fn open(&self, file: &mut File) -> Result<Self, AppError> {
        if let TabContent::Closed { password } = &self {
            let mut header = [0u8; 3];
            file.read_exact(&mut header)?;

            let mut hash = [0u8; hash::STORAGE_HASH_SIZE];
            file.read_exact(&mut hash)?;

            hash::storage_check(password.value(), &hash)?;

            let mut iv = [0u8; 16];
            file.read_exact(&mut iv)?;

            let key = hash::cypher(password.value());
            let mut aes = Aes::decryptor(&iv, &key);
            let mut text_bytes = Cursor::new(Vec::<u8>::new());
            aes.write(file, &mut text_bytes)?;

            Ok(TabContent::Opened {
                text: String::from_utf8(text_bytes.into_inner())?,
                password: password
                    .value()
                    .to_string()
            })
        } else {
            Err(AppError::internal("File is not closed"))
        }
    }

    pub fn save(&self, file: &mut impl Write) -> Result<(), AppError> {
        match self {
            TabContent::Clear { text } => {
                file.write_all(text.as_bytes())?;
            },
            TabContent::Opened { text, password } => {
                file.write_all(&HEADER)?;

                let hash = hash::storage_build(password)?;
                file.write_all(&hash)?;

                let iv = gen::iv()?;
                file.write_all(&iv)?;

                let key = hash::cypher(password);
                let mut aes = Aes::encryptor(&iv, &key);
                let mut text_bytes = Cursor::new(text.as_bytes());
                aes.write(&mut text_bytes, file)?;
            },
            TabContent::Closed { .. } => {
                return Err(AppError::internal("Cannot save closed file"));
            }
        }
        file.flush()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct ShortWriter(Vec<u8>);

    impl Write for ShortWriter {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            let len = bytes.len().min(2);
            self.0.extend_from_slice(&bytes[..len]);
            Ok(len)
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn saves_clear_and_protected_notes_through_short_writes() {
        let text = "A note spanning multiple AES blocks.";
        let clear = TabContent::Clear { text: text.to_string() };
        let mut clear_output = ShortWriter::default();
        clear.save(&mut clear_output).unwrap();
        assert_eq!(clear_output.0, text.as_bytes());

        let password = "test password";
        let protected = TabContent::Opened {
            text: text.to_string(),
            password: password.to_string(),
        };
        let mut encrypted_output = ShortWriter::default();
        protected.save(&mut encrypted_output).unwrap();

        let mut encrypted = Cursor::new(encrypted_output.0);
        let mut header = [0; HEADER.len()];
        encrypted.read_exact(&mut header).unwrap();
        assert_eq!(header, HEADER);
        let mut hash = [0; hash::STORAGE_HASH_SIZE];
        encrypted.read_exact(&mut hash).unwrap();
        hash::storage_check(password, &hash).unwrap();
        let mut iv = [0; 16];
        encrypted.read_exact(&mut iv).unwrap();
        let mut decrypted = ShortWriter::default();
        Aes::decryptor(&iv, &hash::cypher(password)).write(&mut encrypted, &mut decrypted).unwrap();
        assert_eq!(decrypted.0, text.as_bytes());
    }
}
