use std::fs;
use std::fs::File;
use std::io::copy;
use std::path::{Path, PathBuf};
use zip::ZipWriter;
use uuid::Uuid;
use crate::{AppError, GoogleDrive};
use crate::state;

pub mod google_drive;
mod restore;
pub(crate) use restore::PreparedRestore;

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

pub(crate) struct BackupArchive {
    path: PathBuf,
}

impl BackupArchive {
    pub(crate) fn create() -> Result<Self, AppError> {
        let folder = state::docs_path()?;
        let path = folder.join(format!(".notepad-backup-{}.zip", Uuid::new_v4()));
        let file = File::options().write(true).create_new(true).open(&path)?;
        let prepared = Self { path };
        let mut archive = ZipWriter::new(file);
        for path in state::docs(&folder)? {
            let name = path.file_name().and_then(|name| name.to_str())
                .ok_or_else(|| AppError::internal("Invalid note filename"))?;
            archive.start_file(name, Default::default())?;
            copy(&mut File::open(&path)?, &mut archive)?;
        }
        archive.finish()?;
        Ok(prepared)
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
