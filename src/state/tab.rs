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
    pub content: TabContent
}

impl Tab {
    pub fn new(id: u64, name: String, password: Option<String>) -> Result<Self, AppError> {
        let path = Tab::path(&name)?;
        if path.exists() {
            return Err(AppError::FileAlreadyExist);
        }

        File::create(path)?;

        Ok(Tab {
            id,
            name,
            content: TabContent::new(password)?
        })
    }

    pub fn load(id: u64, name: impl AsRef<str>) -> Result<Self, AppError> {
        let path = Tab::path(&name)?;
        let mut file = File::open(path)?;
        Ok(Tab {
            id,
            name: name.as_ref().to_string(),
            content: TabContent::read(&mut file)?
        })
    }

    pub fn update(&mut self, another: &Tab) {
        self.content = another.content.clone();
    }

    pub fn open(&mut self) -> Result<(), AppError> {
        let path = Tab::path(&self.name)?;
        let mut file = File::open(path)?;
        self.content = self.content.open(&mut file)?;
        Ok(())
    }

    pub(super) fn save(&self) -> Result<(), AppError> {
        self.save_to(&Tab::path(&self.name)?)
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
            fs::symlink_metadata(path)?;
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

        let path = Tab::path(&self.name)?;
        let del_path = Tab::del_path(&self.name)?;

        fs::rename(&path, &del_path)?;

        Ok(del_path)
    }

    pub fn opened(&self) -> bool {
        match &self.content {
            TabContent::Closed { .. } => false,
            _ => true
        }
    }

    fn path(name: impl AsRef<str>) -> Result<PathBuf, AppError> {
        Ok(state::docs_path()?
            .join(name.as_ref())
            .with_extension("txt"))
    }

    pub(super) fn is_save_temp(path: &Path) -> bool {
        path.file_name()
            .and_then(|name| name.to_str())
            .and_then(|name| name.strip_prefix(SAVE_TEMP_PREFIX))
            .and_then(|name| name.strip_suffix(SAVE_TEMP_SUFFIX))
            .is_some_and(|id| Uuid::parse_str(id).is_ok())
    }

    fn del_path(name: impl AsRef<str>) -> Result<PathBuf, AppError> {
        let mut index = 0;
        loop {
            let path = state::docs_path()?
                .join(name.as_ref())
                .with_extension(format!("{}.del.txt", index));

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
            content: TabContent::Closed { password: PasswordText::new() },
        };

        tab.save_to(&path).unwrap();
        assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 0);
    }
}
