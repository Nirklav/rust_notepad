use std::io;
use std::path::PathBuf;
use std::string::FromUtf8Error;
use serde_json;
use getrandom;
use crypto::symmetriccipher::SymmetricCipherError;
use thiserror::Error;
use zip::result::ZipError;

#[derive(Error, Debug)]
pub enum AppError {
    #[error("Internal error: {0}")]
    Internal(&'static str),
    #[error("File with that name already exist")]
    FileAlreadyExist,
    #[error("Invalid password")]
    InvalidPassword,
    #[error("Invalid or truncated encrypted note")]
    InvalidEncryptedNote,
    #[error("Unsupported encrypted note version")]
    UnsupportedEncryptedNoteVersion,
    #[error("Incorrect password or damaged encrypted note")]
    NoteAuthenticationFailed,
    #[error("Could not derive the encrypted note key")]
    NoteKeyDerivationFailed,
    #[error("Could not encrypt the note")]
    NoteEncryptionFailed,
    #[error("Backup file not found")]
    BackupNotFound,
    #[error("Restore failed ({restore}). Rollback failed ({rollback}). Previous notes are recoverable from {path}", path = .previous.display())]
    RestoreRollbackFailed {
        restore: Box<AppError>,
        rollback: io::Error,
        previous: PathBuf,
    },
    #[error("Io error: {0}")]
    Io(#[from] io::Error),
    #[error("Cypher error")]
    Cypher(SymmetricCipherError),
    #[error("Random error: {0}")]
    Random(#[from] getrandom::Error),
    #[error("FromUtf8 error: {0}")]
    FromUtf8(#[from] FromUtf8Error),
    #[error("Serde error: {0}")]
    Serde(#[from] serde_json::Error),
    #[error("Request error: {0}")]
    Request(#[from] reqwest::Error),
    #[error("Zip error: {0}")]
    Zip(#[from] ZipError),
    #[error("Google drive request client error {0}")]
    GoogleDriveClientError(u16)
}

impl AppError {
    pub fn internal(message: &'static str) -> Self {
        AppError::Internal(message)
    }
}

impl From<SymmetricCipherError> for AppError {
    fn from(e: SymmetricCipherError) -> Self {
        AppError::Cypher(e)
    }
}
