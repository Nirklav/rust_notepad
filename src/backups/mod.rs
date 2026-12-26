use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use sha2::{Digest, Sha256};
use zip::ZipWriter;
use uuid::Uuid;
use crate::{AppError, GoogleDrive};
use crate::hash::{self, Fingerprint};
use crate::state::{self, config};

pub mod google_drive;
mod restore;

pub(crate) use restore::{cleanup_abandoned_restores, PreparedRestore};

pub trait BackupStorage {
    fn save<'a, 'b>(&mut self, names: Names<'a, 'b>, file: &Path) -> Result<(), AppError>;
    fn restore<'a, 'b>(&mut self, names: Names<'a, 'b>, file: &Path) -> Result<(), AppError>;
}

pub struct Backup<S> {
    storage: S
}

impl Backup<GoogleDrive> {
    pub fn google_drive() -> Result<Self, AppError> {
        Ok(Backup {
            storage: GoogleDrive::new()?
        })
    }
}

impl <S: BackupStorage> Backup<S> {
    pub fn backup<'a, 'b>(&mut self, names: impl Into<Names<'a, 'b>>, archive: &BackupArchive) -> Result<(), AppError> {
        self.storage.save(names.into(), &archive.path)
    }

    pub fn prepare_restore<'a, 'b>(
        &mut self,
        names: impl Into<Names<'a, 'b>>,
        folder: &Path,
    ) -> Result<restore::PreparedRestore, AppError> {
        restore::prepare(folder, |archive| self.storage.restore(names.into(), archive))
    }

}

fn sorted_note_entries(folder: &Path) -> Result<Vec<(String, PathBuf)>, AppError> {
    let mut entries: Vec<(String, PathBuf)> = Vec::new();
    for path in state::docs(folder)? {
        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or_else(|| AppError::internal("Invalid note filename"))?
            .to_owned();
        entries.push((name, path));
    }
    entries.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(entries)
}

pub(crate) fn notes_fingerprint(folder: &Path) -> Result<Fingerprint, AppError> {
    let entries = sorted_note_entries(folder)?;
    let mut hasher = Sha256::new();
    for (name, path) in entries {
        hasher.update((name.len() as u64).to_le_bytes());
        hasher.update(name.as_bytes());
        let file_hash = hash::fingerprint_reader(File::open(&path)?)?;
        hasher.update(file_hash);
    }
    Ok(hasher.finalize().into())
}

pub(crate) struct BackupArchive {
    path: PathBuf,
}

impl BackupArchive {
    pub(crate) fn create_if_changed(
        folder: &Path,
        skip_if: Option<&str>,
    ) -> Result<Option<(Self, Fingerprint)>, AppError> {
        if let Some(expected) = skip_if {
            let current = notes_fingerprint(folder)?;
            if config::encode_fingerprint(current) == expected {
                return Ok(None);
            }
        }
        Self::create_with_fingerprint(folder).map(Some)
    }

    pub(crate) fn create_with_fingerprint(folder: &Path) -> Result<(Self, Fingerprint), AppError> {
        let entries = sorted_note_entries(folder)?;
        let path = folder.join(format!(".notepad-backup-{}.zip", Uuid::new_v4()));
        let file = File::options().write(true).create_new(true).open(&path)?;
        let prepared = Self { path };
        let mut archive = ZipWriter::new(file);
        let mut dir_hasher = Sha256::new();
        let mut buffer = [0u8; 8 * 1024];

        for (name, note_path) in entries {
            dir_hasher.update((name.len() as u64).to_le_bytes());
            dir_hasher.update(name.as_bytes());
            archive.start_file(&name, Default::default())?;

            let mut note_file = File::open(&note_path)?;
            let mut file_hasher = Sha256::new();
            loop {
                match note_file.read(&mut buffer) {
                    Ok(0) => break,
                    Ok(count) => {
                        let chunk = &buffer[..count];
                        file_hasher.update(chunk);
                        archive.write_all(chunk)?;
                    }
                    Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                    Err(error) => return Err(error.into()),
                }
            }
            let file_hash: Fingerprint = file_hasher.finalize().into();
            dir_hasher.update(file_hash);
        }

        archive.finish()?;
        Ok((prepared, dir_hasher.finalize().into()))
    }
}

impl Drop for BackupArchive {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

pub struct Names<'a, 'b> {
    pub folder: &'a str,
    pub file: &'b str
}

impl<'a, 'b, T: AsRef<str>> From<(&'a T, &'b T)> for Names<'a, 'b> {
    fn from(arguments: (&'a T, &'b T)) -> Self {
        Names {
            folder: arguments.0.as_ref(),
            file: arguments.1.as_ref()
        }
    }
}

#[cfg(test)]
mod tests {
    use std::env;

    use super::*;

    struct TestDir(PathBuf);

    impl TestDir {
        fn new() -> Self {
            let path = env::temp_dir().join(format!("notepad-backup-hash-{}", Uuid::new_v4()));
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for TestDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn notes_fingerprint_tracks_content_and_names_and_ignores_temp_files() {
        let dir = TestDir::new();
        fs::write(dir.0.join("a.txt"), "hello").unwrap();
        fs::write(dir.0.join("b.txt"), "world").unwrap();
        let initial = notes_fingerprint(&dir.0).unwrap();

        // Non-.txt temp files must not affect the fingerprint.
        fs::write(dir.0.join(".notepad-save-1.tmp"), "temp").unwrap();
        assert_eq!(notes_fingerprint(&dir.0).unwrap(), initial);

        // Changing content changes the fingerprint.
        fs::write(dir.0.join("b.txt"), "world!").unwrap();
        let edited = notes_fingerprint(&dir.0).unwrap();
        assert_ne!(edited, initial);

        // Renaming a note changes the fingerprint.
        fs::rename(dir.0.join("b.txt"), dir.0.join("c.txt")).unwrap();
        let renamed = notes_fingerprint(&dir.0).unwrap();
        assert_ne!(renamed, edited);

        // Single-pass create_with_fingerprint must match notes_fingerprint.
        let (_archive, archived_fp) = BackupArchive::create_with_fingerprint(&dir.0).unwrap();
        assert_eq!(archived_fp, renamed);
    }
}
