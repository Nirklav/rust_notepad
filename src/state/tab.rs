use std::fs;
use std::fs::File;
use std::path::{Path, PathBuf};
use druid::{Data, Lens};
use uuid::Uuid;
use crate::error::AppError;
use crate::state;
use crate::state::tab_content::TabContent;

const SAVE_TEMP_PREFIX: &str = ".notepad-save-";
const SAVE_TEMP_SUFFIX: &str = ".tmp";

#[derive(Clone, Debug, Data, Lens, PartialEq)]
pub struct Tab {
    pub id: u64,
    pub name: String,
    filename: String,
    pub content: TabContent
}

impl Tab {
    pub fn new(id: u64, name: String, password: Option<String>) -> Result<Self, AppError> {
        let filename = format!("{name}.txt");
        if !state::is_note_filename(&filename) {
            return Err(AppError::internal("Invalid note filename"));
        }
        let path = state::docs_path()?.join(&filename);
        match File::options().write(true).create_new(true).open(path) {
            Ok(_) => (),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                return Err(AppError::FileAlreadyExist);
            }
            Err(error) => return Err(error.into()),
        }
        Ok(Tab {
            id,
            name,
            filename,
            content: TabContent::new(password)?
        })
    }

    pub fn load(id: u64, path: &Path) -> Result<Self, AppError> {
        let filename = path.file_name().and_then(|name| name.to_str())
            .ok_or_else(|| AppError::internal("Invalid note filename"))?;
        let name = path.file_stem().and_then(|name| name.to_str())
            .ok_or_else(|| AppError::internal("Invalid note filename"))?;
        let mut file = File::open(path)?;
        Ok(Tab {
            id,
            name: name.to_string(),
            filename: filename.to_string(),
            content: TabContent::read(&mut file)?
        })
    }

    pub(super) fn file_name(&self) -> &str {
        &self.filename
    }

    pub fn update(&mut self, another: &Tab) {
        self.content = another.content.clone();
    }

    pub fn open(&mut self) -> Result<(), AppError> {
        let path = self.path()?;
        let mut file = File::open(path)?;
        self.content = self.content.open(&mut file)?;
        Ok(())
    }

    pub(super) fn save(&self) -> Result<(), AppError> {
        self.save_to(&self.path()?)
    }

    fn save_to(&self, path: &Path) -> Result<(), AppError> {
        if !self.opened() {
            return Ok(());
        }

        let saving_path = path.with_file_name(format!(
            "{SAVE_TEMP_PREFIX}{}{SAVE_TEMP_SUFFIX}",
            Uuid::new_v4()
        ));
        let mut saving_file = File::options().write(true).create_new(true).open(&saving_path)?;
        let written = self.content.save(&mut saving_file)
            .and_then(|()| saving_file.sync_all().map_err(AppError::from));
        drop(saving_file);

        let result = written.and_then(|()| {
            // An already-open note may have been moved or deleted since it was loaded.
            let metadata = fs::symlink_metadata(path)?;
            if !state::is_regular_file(&metadata) {
                return Err(AppError::internal("The note is not a regular file"));
            }
            state::preserve_permissions(path, &saving_path, &metadata)?;
            // A same-directory rename replaces the destination in one operation, including on Windows.
            fs::rename(&saving_path, path)?;
            Ok(())
        });
        if result.is_err() {
            let _ = fs::remove_file(&saving_path);
        }
        result
    }

    pub fn remove(&self) -> Result<PathBuf, AppError> {
        self.save()?;

        let path = self.path()?;
        let del_path = self.del_path()?;

        fs::rename(&path, &del_path)?;

        Ok(del_path)
    }

    pub fn opened(&self) -> bool {
        match &self.content {
            TabContent::Closed { .. } => false,
            _ => true
        }
    }

    fn path(&self) -> Result<PathBuf, AppError> {
        Ok(state::docs_path()?.join(&self.filename))
    }

    fn del_path(&self) -> Result<PathBuf, AppError> {
        let live = self.path()?;
        let stem = live.file_stem().and_then(|name| name.to_str())
            .ok_or_else(|| AppError::internal("Invalid note filename"))?;
        let mut index = 0;
        loop {
            let path = live.with_file_name(format!("{stem}.{index}.del.txt"));

            if !path.exists() {
                return Ok(path);
            }

            index += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::password_text::PasswordText;

    struct TestDir(PathBuf);

    impl TestDir {
        fn new() -> Self {
            let path = std::env::temp_dir().join(format!("notepad-test-{}", Uuid::new_v4()));
            fs::create_dir(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for TestDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn failed_replacement_preserves_destination_and_allows_retry() {
        let dir = TestDir::new();
        let path = dir.0.join("note.txt");
        let tab = Tab {
            id: 1,
            name: "note".to_string(),
            filename: "note.txt".to_string(),
            content: TabContent::Clear { text: "new note".to_string() },
        };

        assert!(matches!(
            tab.save_to(&path),
            Err(AppError::Io(error)) if error.kind() == std::io::ErrorKind::NotFound
        ));
        assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 0);

        fs::create_dir(&path).unwrap();
        let marker = path.join("keep.txt");
        fs::write(&marker, "keep this").unwrap();
        assert!(tab.save_to(&path).is_err());
        assert_eq!(fs::read_to_string(marker).unwrap(), "keep this");
        assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 1);

        fs::remove_dir_all(&path).unwrap();
        fs::write(&path, "old note").unwrap();
        tab.save_to(&path).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "new note");
        assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 1);
    }

    #[cfg(windows)]
    #[test]
    fn denies_replacement_while_existing_note_is_open_without_delete_sharing() {
        use std::os::windows::fs::OpenOptionsExt;
        use winapi::shared::winerror::{ERROR_ACCESS_DENIED, ERROR_SHARING_VIOLATION};
        use winapi::um::winnt::{FILE_SHARE_READ, FILE_SHARE_WRITE};

        let dir = TestDir::new();
        let path = dir.0.join("note.txt");
        let old_contents = b"old note\r\n";
        fs::write(&path, old_contents).unwrap();
        let mut tab = Tab::load(1, &path).unwrap();
        tab.content = TabContent::Clear { text: "new note".into() };
        let held = File::options()
            .read(true)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
            .open(&path)
            .unwrap();

        let error = tab.save_to(&path).unwrap_err();
        assert!(matches!(&error, AppError::Io(error)
            if matches!(error.raw_os_error().map(|code| code as u32),
                Some(ERROR_ACCESS_DENIED | ERROR_SHARING_VIOLATION))), "{error:?}");
        assert_eq!(fs::read(&path).unwrap(), old_contents);
        assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 1);

        drop(held);
        tab.save_to(&path).unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"new note");
        assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 1);
    }

    #[test]
    fn listing_excludes_new_save_temps_and_keeps_legacy_names() {
        let dir = TestDir::new();
        let temp = dir.0.join(format!("{SAVE_TEMP_PREFIX}{}{SAVE_TEMP_SUFFIX}", Uuid::new_v4()));
        let legacy = dir.0.join("note.saving.txt");
        fs::write(&temp, "interrupted save").unwrap();
        fs::write(&legacy, "existing file").unwrap();

        assert_eq!(state::docs(&dir.0).unwrap(), vec![legacy]);
        assert!(temp.exists());
    }

    #[test]
    fn saving_a_locked_note_does_not_create_a_temp() {
        let dir = TestDir::new();
        let path = dir.0.join("missing").join("note.txt");
        let tab = Tab {
            id: 1,
            name: "note".to_string(),
            filename: "note.txt".to_string(),
            content: TabContent::Closed { password: PasswordText::new() },
        };

        tab.save_to(&path).unwrap();
        assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 0);
    }
}
