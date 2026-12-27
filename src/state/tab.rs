use std::fmt;
use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};
use uuid::Uuid;
use crate::encrypted_note::EnvelopeFingerprint;
use crate::error::AppError;
use crate::hash::Fingerprint;
use crate::state;
use crate::state::tab_content::TabContent;

const SAVE_TEMP_PREFIX: &str = ".notepad-save-";
const SAVE_TEMP_SUFFIX: &str = ".tmp";
const DELETE_TEMP_PREFIX: &str = ".notepad-del-";
const DELETE_TEMP_SUFFIX: &str = ".tmp";

#[derive(Clone)]
pub(super) struct SaveStamp {
    text: Fingerprint,
    envelope: EnvelopeFingerprint,
}

impl SaveStamp {
    fn matches_file(&self, path: &Path) -> io::Result<bool> {
        #[cfg(windows)]
        let file = {
            use std::os::windows::fs::OpenOptionsExt;
            use winapi::um::winbase::FILE_FLAG_OPEN_REPARSE_POINT;
            use winapi::um::winnt::FILE_SHARE_READ;

            // Hold the file against writes and replacement throughout the comparison.
            File::options()
                .read(true)
                .share_mode(FILE_SHARE_READ)
                .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
                .open(path)?
        };
        #[cfg(not(windows))]
        let file = {
            if !state::is_regular_file(&fs::symlink_metadata(path)?) {
                return Ok(false);
            }
            File::open(path)?
        };

        let metadata = file.metadata()?;
        if !state::is_regular_file(&metadata) {
            return Ok(false);
        }
        self.envelope.matches(file, metadata.len())
    }
}

impl fmt::Debug for SaveStamp {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SaveStamp { .. }")
    }
}

#[derive(Clone, Debug)]
pub struct Tab {
    pub id: u64,
    pub name: String,
    filename: String,
    pub content: TabContent,
    save_stamp: Option<SaveStamp>,
}

impl PartialEq for Tab {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id
            && self.name == other.name
            && self.filename == other.filename
            && self.content == other.content
    }
}

pub(super) struct StagedSave {
    temp_path: PathBuf,
    target_path: PathBuf,
    stamp: Option<SaveStamp>,
    committed: bool,
}

impl StagedSave {
    pub(super) fn commit(mut self) -> Result<Option<SaveStamp>, AppError> {
        // A same-directory rename replaces the destination in one operation, including on Windows.
        fs::rename(&self.temp_path, &self.target_path)?;
        self.committed = true;
        Ok(self.stamp.take())
    }
}

impl Drop for StagedSave {
    fn drop(&mut self) {
        if !self.committed {
            let _ = fs::remove_file(&self.temp_path);
        }
    }
}

impl Tab {
    pub fn new(
        id: u64,
        name: String,
        password: Option<zeroize::Zeroizing<String>>,
    ) -> Result<Self, AppError> {
        let dir = state::docs_path()?;
        Self::new_in(id, name, password, &dir)
    }

    pub(super) fn new_in(
        id: u64,
        name: String,
        password: Option<zeroize::Zeroizing<String>>,
        dir: &Path,
    ) -> Result<Self, AppError> {
        if password.as_deref().is_some_and(String::is_empty) {
            return Err(AppError::InvalidPassword);
        }
        let filename = format!("{name}.txt");
        if !state::is_note_filename(&filename) {
            return Err(AppError::internal("Invalid note filename"));
        }
        let content = TabContent::new(password)?;
        let path = dir.join(&filename);
        let mut file = match File::options().write(true).create_new(true).open(&path) {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                return Err(AppError::FileAlreadyExist);
            }
            Err(error) => return Err(error.into()),
        };

        let save_stamp = if matches!(content, TabContent::Opened { .. }) {
            let written = content.save(&mut file).and_then(|envelope| {
                file.sync_all()?;
                Ok(envelope)
            });
            drop(file);
            match written {
                Ok(envelope) => content
                    .protected_text_fingerprint()
                    .zip(envelope)
                    .map(|(text, envelope)| SaveStamp { text, envelope }),
                Err(error) => {
                    let _ = fs::remove_file(&path);
                    return Err(error);
                }
            }
        } else {
            None
        };

        Ok(Tab {
            id,
            name,
            filename,
            content,
            save_stamp,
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
            content: TabContent::read(&mut file)?,
            save_stamp: None,
        })
    }

    pub(crate) fn doc_rev(&self) -> Option<u64> {
        match &self.content {
            TabContent::Clear { text } | TabContent::Opened { text, .. } => Some(text.doc_rev()),
            TabContent::Closed { .. } => None,
        }
    }

    pub(crate) fn file_name(&self) -> &str {
        &self.filename
    }

    pub fn update(&mut self, another: &Tab) {
        self.content = another.content.clone();
        self.save_stamp = another.save_stamp.clone();
    }

    pub fn open(&mut self) -> Result<(), AppError> {
        self.open_from(&self.path()?)
    }

    pub fn lock(&mut self) -> Result<(), AppError> {
        if !matches!(self.content, TabContent::Opened { .. }) {
            return Ok(());
        }
        let path = self.path()?;
        if let Some(stamp) = self.save_to(&path)? {
            self.save_stamp = Some(stamp);
        }
        self.content = TabContent::closed();
        Ok(())
    }

    fn open_from(&mut self, path: &Path) -> Result<(), AppError> {
        let mut file = File::open(path)?;
        let (content, envelope) = self.content.open(&mut file)?;
        self.save_stamp = envelope.zip(content.protected_text_fingerprint())
            .map(|(envelope, text)| SaveStamp { text, envelope });
        self.content = content;
        Ok(())
    }

    pub(super) fn record_saved(&mut self, stamp: SaveStamp) {
        self.save_stamp = Some(stamp);
    }

    pub(super) fn stage_save_to(&self, path: &Path) -> Result<Option<StagedSave>, AppError> {
        if !self.opened() {
            return Ok(None);
        }

        let text = self.content.protected_text_fingerprint();
        if let Some(stamp) = self.save_stamp.as_ref().filter(|stamp| Some(stamp.text) == text) {
            if stamp.matches_file(path).unwrap_or(false) {
                return Ok(None);
            }
        }

        let saving_path = path.with_file_name(format!(
            "{SAVE_TEMP_PREFIX}{}{SAVE_TEMP_SUFFIX}",
            Uuid::new_v4()
        ));
        let mut saving_file = File::options().write(true).create_new(true).open(&saving_path)?;
        let mut staged = StagedSave {
            temp_path: saving_path,
            target_path: path.to_path_buf(),
            stamp: None,
            committed: false,
        };

        let envelope = self.content.save(&mut saving_file)?;
        saving_file.sync_all()?;
        drop(saving_file);

        let metadata = note_metadata(path)?;
        state::preserve_permissions(path, &staged.temp_path, &metadata)?;
        staged.stamp = text.zip(envelope).map(|(text, envelope)| SaveStamp { text, envelope });
        Ok(Some(staged))
    }

    pub(super) fn save_to(&self, path: &Path) -> Result<Option<SaveStamp>, AppError> {
        match self.stage_save_to(path)? {
            Some(staged) => staged.commit(),
            None => Ok(None),
        }
    }

    pub(crate) fn remove_file(filename: &str) -> Result<PathBuf, AppError> {
        let dir = state::docs_path()?;
        Self::remove_file_in(filename, &dir)
    }

    fn remove_file_in(filename: &str, dir: &Path) -> Result<PathBuf, AppError> {
        let path = dir.join(filename);
        let del_path = path.with_file_name(format!(
            "{DELETE_TEMP_PREFIX}{}{DELETE_TEMP_SUFFIX}",
            Uuid::new_v4()
        ));

        fs::rename(&path, &del_path)?;

        Ok(del_path)
    }

    #[cfg(test)]
    pub(super) fn remove_in(&self, dir: &Path) -> Result<PathBuf, AppError> {
        Self::remove_file_in(&self.filename, dir)
    }

    pub fn opened(&self) -> bool {
        !matches!(&self.content, TabContent::Closed { .. })
    }

    fn path(&self) -> Result<PathBuf, AppError> {
        Ok(state::docs_path()?.join(&self.filename))
    }
}

fn note_metadata(path: &Path) -> Result<fs::Metadata, AppError> {
    // An already-open note may have been moved or deleted since it was loaded.
    let metadata = fs::symlink_metadata(path)?;
    if !state::is_regular_file(&metadata) {
        return Err(AppError::internal("The note is not a regular file"));
    }
    Ok(metadata)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::encrypted_note;
    use crate::state::{note_text::NoteText, tab_content::LEGACY_FIXTURE, tabs::Tabs};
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

    fn unlock(tab: &mut Tab, path: &Path, passphrase: &str) {
        let TabContent::Closed { password, .. } = &mut tab.content else {
            panic!("Expected a locked note");
        };
        *password = PasswordText::from_str(passphrase);
        tab.open_from(path).unwrap();
    }

    fn save_all(tabs: &mut Tabs, dir: &TestDir) {
        let (saved, result) = tabs.save_to(&dir.0);
        result.unwrap();
        tabs.apply_saved(saved);
    }

    #[test]
    fn skips_unchanged_authenticated_note_and_checks_destination() {
        let dir = TestDir::new();
        let path = dir.0.join("note.txt");
        let mut file = File::create(&path).unwrap();
        encrypted_note::save(&mut file, &NoteText::from("protected text"), "passphrase").unwrap();
        drop(file);

        let original = fs::read(&path).unwrap();
        let mut tabs = Tabs::load_from(&dir.0).unwrap();
        unlock(tabs.get_mut(1), &path, "passphrase");
        save_all(&mut tabs, &dir);
        assert_eq!(fs::read(&path).unwrap(), original);

        fs::remove_file(&path).unwrap();
        let (saved, result) = tabs.save_to(&dir.0);
        assert!(matches!(
            result,
            Err(AppError::Io(error)) if error.kind() == std::io::ErrorKind::NotFound
        ));
        tabs.apply_saved(saved);
        assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 0);

        // A same-length external edit may leave the authenticated header untouched.
        let mut modified = original;
        *modified.last_mut().unwrap() ^= 1;
        fs::write(&path, &modified).unwrap();
        save_all(&mut tabs, &dir);
        let rewritten = fs::read(&path).unwrap();
        assert_ne!(rewritten, modified);
        let mut reopened = Tab::load(1, &path).unwrap();
        unlock(&mut reopened, &path, "passphrase");
        assert_eq!(reopened, *tabs.get(1));
        save_all(&mut tabs, &dir);
        assert_eq!(fs::read(&path).unwrap(), rewritten);
    }

    #[test]
    fn save_completion_preserves_later_edits_and_writes_fresh_envelopes() {
        let dir = TestDir::new();
        let path = dir.0.join("note.txt");
        File::create(&path).unwrap();
        let mut tabs = Tabs::load_from(&dir.0).unwrap();
        tabs.get_mut(1).content =
            TabContent::new(Some(zeroize::Zeroizing::new("passphrase".to_string()))).unwrap();
        let snapshot = tabs.clone();
        let TabContent::Opened { text, .. } = &mut tabs.get_mut(1).content else {
            panic!("Expected an open protected note");
        };
        *text = "typed during save".into();

        let (saved, result) = snapshot.save_to(&dir.0);
        result.unwrap();
        tabs.apply_saved(saved);
        let first = fs::read(&path).unwrap();
        let mut reopened = Tab::load(1, &path).unwrap();
        unlock(&mut reopened, &path, "passphrase");
        assert_eq!(&reopened, snapshot.get(1));
        assert!(!tabs.same_notes(&snapshot));

        save_all(&mut tabs, &dir);
        let second = fs::read(&path).unwrap();
        let salt_start = encrypted_note::MARKER.len() + 1;
        let nonce_start = salt_start + 16;
        let nonce_end = nonce_start + 12;
        assert_ne!(first[salt_start..nonce_start], second[salt_start..nonce_start]);
        assert_ne!(first[nonce_start..nonce_end], second[nonce_start..nonce_end]);
        let mut reopened = Tab::load(1, &path).unwrap();
        unlock(&mut reopened, &path, "passphrase");
        assert_eq!(&reopened, tabs.get(1));
        let snapshot = tabs.clone();
        save_all(&mut tabs, &dir);
        assert!(tabs.same_notes(&snapshot));
        assert_eq!(fs::read(&path).unwrap(), second);
    }

    #[test]
    fn migrates_an_unlocked_legacy_note_once() {
        let dir = TestDir::new();
        let path = dir.0.join("note.txt");
        fs::write(&path, LEGACY_FIXTURE).unwrap();
        let mut tabs = Tabs::load_from(&dir.0).unwrap();
        unlock(tabs.get_mut(1), &path, "legacy passphrase");
        let original = tabs.clone();

        save_all(&mut tabs, &dir);
        let migrated = fs::read(&path).unwrap();
        assert!(migrated.starts_with(&encrypted_note::MARKER));
        assert!(tabs.same_notes(&original));
        save_all(&mut tabs, &dir);
        assert_eq!(fs::read(&path).unwrap(), migrated);
    }

    #[test]
    fn failed_replacement_preserves_destination_and_allows_retry() {
        let dir = TestDir::new();
        let path = dir.0.join("note.txt");
        let tab = Tab {
            id: 1,
            name: "note".to_string(),
            filename: "note.txt".to_string(),
            content: TabContent::Clear { text: NoteText::from("new note") },
            save_stamp: None,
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

    #[cfg(windows)]
    #[test]
    fn authenticated_skip_falls_back_to_save_when_another_handle_can_write() {
        use std::os::windows::fs::OpenOptionsExt;
        use winapi::shared::winerror::{ERROR_ACCESS_DENIED, ERROR_SHARING_VIOLATION};
        use winapi::um::winnt::{FILE_SHARE_READ, FILE_SHARE_WRITE};

        let dir = TestDir::new();
        let path = dir.0.join("note.txt");
        let mut file = File::create(&path).unwrap();
        encrypted_note::save(&mut file, &NoteText::from("protected text"), "passphrase").unwrap();
        drop(file);
        let original = fs::read(&path).unwrap();
        let mut tab = Tab::load(1, &path).unwrap();
        unlock(&mut tab, &path, "passphrase");

        let writer = File::options()
            .write(true)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
            .open(&path)
            .unwrap();
        let error = tab.save_to(&path).unwrap_err();
        assert!(matches!(&error, AppError::Io(error)
            if matches!(error.raw_os_error().map(|code| code as u32),
                Some(ERROR_ACCESS_DENIED | ERROR_SHARING_VIOLATION))), "{error:?}");
        assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 1);

        drop(writer);
        assert!(tab.save_to(&path).unwrap().is_none());
        assert_eq!(fs::read(&path).unwrap(), original);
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
            content: TabContent::closed(),
            save_stamp: None,
        };

        tab.save_to(&path).unwrap();
        assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 0);
    }

    #[test]
    fn new_protected_tab_writes_envelope_immediately_and_sets_save_stamp() {
        let dir = TestDir::new();
        let tab = Tab::new_in(
            1,
            "secret_note".to_string(),
            Some(zeroize::Zeroizing::new("secret".to_string())),
            &dir.0,
        )
        .unwrap();
        let path = dir.0.join("secret_note.txt");

        let written = fs::read(&path).unwrap();
        assert!(written.starts_with(&encrypted_note::MARKER));
        assert!(tab.save_stamp.is_some());

        // Subsequent save_to skips rewriting because save_stamp matches the on-disk envelope.
        assert!(tab.save_to(&path).unwrap().is_none());
        assert_eq!(fs::read(&path).unwrap(), written);

        // Reloading produces a Closed tab that unlocks with the original password.
        let mut reloaded = Tab::load(1, &path).unwrap();
        assert!(matches!(reloaded.content, TabContent::Closed { .. }));
        unlock(&mut reloaded, &path, "secret");
        assert_eq!(reloaded, tab);
    }

    #[test]
    fn new_protected_tab_rejects_empty_password_without_creating_file() {
        let dir = TestDir::new();
        let result = Tab::new_in(
            1,
            "empty_pw".to_string(),
            Some(zeroize::Zeroizing::new(String::new())),
            &dir.0,
        );
        assert!(matches!(result, Err(AppError::InvalidPassword)));
        assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 0);
    }

    #[test]
    fn remove_in_moves_note_to_excluded_temp_without_rewriting() {
        let dir = TestDir::new();
        let mut tab = Tab::new_in(
            1,
            "secret".to_string(),
            Some(zeroize::Zeroizing::new("passphrase".to_string())),
            &dir.0,
        )
        .unwrap();
        let path = dir.0.join("secret.txt");
        let original = fs::read(&path).unwrap();

        let TabContent::Opened { text, .. } = &mut tab.content else {
            panic!("Expected an open protected note");
        };
        *text = "unsaved edit that must not be written".into();

        let del_path = tab.remove_in(&dir.0).unwrap();
        assert!(!path.exists());
        assert!(del_path.exists());
        assert_eq!(del_path.parent(), Some(dir.0.as_path()));
        let del_name = del_path.file_name().unwrap().to_str().unwrap();
        assert!(del_name.starts_with(DELETE_TEMP_PREFIX));
        assert!(del_name.ends_with(DELETE_TEMP_SUFFIX));
        assert_eq!(fs::read(&del_path).unwrap(), original);
        assert!(state::docs(&dir.0).unwrap().is_empty());
    }

    #[test]
    fn save_to_deletes_staged_delete_temp_file() {
        let dir = TestDir::new();
        let path = dir.0.join("note.txt");
        fs::write(&path, "temporary note").unwrap();

        let mut tabs = Tabs::load_from(&dir.0).unwrap();
        tabs.remove_in(1, &dir.0).unwrap();

        assert!(!path.exists());
        assert!(state::docs(&dir.0).unwrap().is_empty());
        let entries: Vec<_> = fs::read_dir(&dir.0)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .collect();
        assert_eq!(entries.len(), 1);
        let staged_name = entries[0].file_name().unwrap().to_str().unwrap();
        assert!(staged_name.starts_with(DELETE_TEMP_PREFIX));
        assert!(staged_name.ends_with(DELETE_TEMP_SUFFIX));

        save_all(&mut tabs, &dir);
        assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 0);
    }
}
