use std::collections::HashSet;
use std::fs::{self, File};
use std::io::{self, copy};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};

use uuid::Uuid;
use zip::read::ZipFile;
use zip::ZipArchive;

use crate::state::tab_content::TabContent;
use crate::state::{is_link, is_note_filename, is_regular_file, preserve_permissions};
use crate::AppError;

const RESTORE_DIR_PREFIX: &str = ".notepad-restore-";

pub(crate) fn cleanup_abandoned_restores(folder: &Path) {
    let Ok(entries) = fs::read_dir(folder) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        if !name.starts_with(RESTORE_DIR_PREFIX) {
            continue;
        }
        let path = entry.path();
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if !meta.is_dir() || is_link(&meta) {
            continue;
        }
        let previous = path.join("previous");
        let safe_to_remove = match fs::symlink_metadata(&previous) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => true,
            Ok(prev_meta) if prev_meta.is_dir() && !is_link(&prev_meta) => {
                fs::read_dir(&previous).is_ok_and(|mut it| it.next().is_none())
            }
            _ => false,
        };
        if safe_to_remove {
            let _ = fs::remove_dir_all(&path);
        }
    }
}

fn restore_directory(folder: &Path) -> Result<PathBuf, AppError> {
    let metadata = fs::symlink_metadata(folder)?;
    if !metadata.is_dir() || is_link(&metadata) {
        return Err(invalid_backup(
            "The note folder must be a regular directory",
        ));
    }
    Ok(fs::canonicalize(folder)?)
}

pub(super) fn prepare(
    folder: &Path,
    download: impl FnOnce(&Path) -> Result<(), AppError>,
) -> Result<PreparedRestore, AppError> {
    let folder = restore_directory(folder)?;
    let path = folder.join(format!("{RESTORE_DIR_PREFIX}{}", Uuid::new_v4()));
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        fs::DirBuilder::new().mode(0o700).create(&path)?;
    }
    #[cfg(not(unix))]
    fs::create_dir(&path)?;
    let workspace = Workspace { path, keep: false };
    let archive_path = workspace.path.join("backup.zip");
    let incoming = workspace.path.join("incoming");
    fs::create_dir(&incoming)?;
    download(&archive_path)?;
    let names = stage_archive(&archive_path, &incoming)?;

    // The download may take time. Check the directory again before resolving destinations.
    restore_directory(&folder)?;
    fs::create_dir(workspace.path.join("previous"))?;
    let restore = PreparedRestore {
        workspace,
        folder,
        names,
    };
    // Check live destinations before allowing the caller to save pending edits.
    restore.plan()?;
    Ok(restore)
}

pub(crate) struct PreparedRestore {
    workspace: Workspace,
    folder: PathBuf,
    names: Vec<String>,
}

impl PreparedRestore {
    fn plan(&self) -> Result<Vec<RestoreFile>, AppError> {
        let incoming = self.workspace.path.join("incoming");
        let previous = self.workspace.path.join("previous");
        let mut destinations = HashSet::new();
        self.names
            .iter()
            .map(|name| {
                let file = RestoreFile::new(name, &self.folder, &incoming, &previous)?;
                if !destinations.insert(file.live.clone()) {
                    return Err(invalid_backup("Duplicate restore destination"));
                }
                Ok(file)
            })
            .collect()
    }

    pub(crate) fn publish<T>(
        mut self,
        reload: impl FnOnce(&[PathBuf]) -> Result<T, AppError>,
    ) -> Result<T, AppError> {
        restore_directory(&self.folder)?;
        let mut files = self.plan()?;
        let paths: Vec<_> = files.iter().map(|file| file.live.clone()).collect();
        // Once a live file has moved, retain its original until publication or rollback succeeds.
        self.workspace.keep = true;
        let result = catch_unwind(AssertUnwindSafe(|| {
            files.iter_mut().try_for_each(RestoreFile::publish)?;
            reload(&paths)
        }))
        .unwrap_or_else(|_| Err(AppError::internal("Restore stopped unexpectedly")));
        if let Err(error) = result {
            let rollback = catch_unwind(AssertUnwindSafe(|| {
                let mut first_error = None;
                for file in files.iter_mut().rev() {
                    if let Err(error) = file.rollback() {
                        first_error.get_or_insert(error);
                    }
                }
                first_error
            }))
            .unwrap_or_else(|_| Some(io::Error::other("Rollback stopped unexpectedly")));
            if let Some(rollback_error) = rollback {
                return Err(AppError::RestoreRollbackFailed {
                    restore: Box::new(error),
                    rollback: rollback_error,
                    previous: self.workspace.path.join("previous"),
                });
            }
            self.workspace.keep = false;
            return Err(error);
        }
        self.workspace.keep = false;
        result
    }
}

fn stage_archive(archive_path: &Path, incoming: &Path) -> Result<Vec<String>, AppError> {
    let mut archive = ZipArchive::new(File::open(archive_path)?)?;
    let mut names = Vec::new();
    let mut seen = HashSet::new();
    for i in 0..archive.len() {
        let mut source = archive.by_index(i)?;
        let name = entry_name(&source)?.to_owned();
        if !seen.insert(name.clone()) {
            return Err(invalid_backup("Duplicate note filename"));
        }
        // The filesystem also checks collisions in its own case and short-name rules.
        let path = incoming.join(&name);
        let mut destination = File::options().write(true).create_new(true).open(&path)?;
        let expected_size = source.size();
        // Reading through EOF makes the ZIP reader verify the CRC.
        if copy(&mut source, &mut destination)? != expected_size {
            return Err(invalid_backup(
                "Backup entry length does not match its ZIP metadata",
            ));
        }
        destination.sync_all()?;
        drop(destination);
        TabContent::validate_backup(&mut File::open(&path)?)?;
        names.push(name);
    }
    Ok(names)
}

fn entry_name<'a>(entry: &'a ZipFile<'_>) -> Result<&'a str, AppError> {
    let name = entry.name();
    let kind = entry.unix_mode().unwrap_or(0) & 0o170000;
    if !entry.is_file() || !matches!(kind, 0 | 0o100000) {
        return Err(invalid_backup("Backup entries must be regular files"));
    }
    if name.as_bytes() != entry.name_raw() || !is_note_filename(name) {
        return Err(invalid_backup("Invalid note filename"));
    }
    Ok(name)
}

fn invalid_backup(message: &'static str) -> AppError {
    io::Error::new(io::ErrorKind::InvalidData, message).into()
}

struct Workspace {
    path: PathBuf,
    keep: bool,
}

impl Drop for Workspace {
    fn drop(&mut self) {
        if !self.keep {
            let _ = fs::remove_dir_all(&self.path);
        }
    }
}

struct RestoreFile {
    staged: PathBuf,
    live: PathBuf,
    previous: PathBuf,
    exists: bool,
    saved: bool,
    published: bool,
}

impl RestoreFile {
    fn new(name: &str, folder: &Path, incoming: &Path, previous: &Path) -> Result<Self, AppError> {
        let (live, exists) = live_destination(folder, name)?;
        let previous = previous.join(
            live.file_name()
                .ok_or_else(|| invalid_backup("Invalid restore destination"))?,
        );
        Ok(Self {
            staged: incoming.join(name),
            live,
            previous,
            exists,
            saved: false,
            published: false,
        })
    }

    fn publish(&mut self) -> Result<(), AppError> {
        if self.exists {
            let metadata = fs::symlink_metadata(&self.live)?;
            if !is_regular_file(&metadata) {
                return Err(invalid_backup(
                    "A restore destination changed during restore",
                ));
            }
            preserve_permissions(&self.live, &self.staged, &metadata)?;
            move_new(&self.live, &self.previous)?;
            self.saved = true;
        }
        move_new(&self.staged, &self.live)?;
        self.published = true;
        Ok(())
    }

    fn rollback(&mut self) -> io::Result<()> {
        if self.published {
            match fs::remove_file(&self.live) {
                Ok(()) => (),
                Err(error) if error.kind() == io::ErrorKind::NotFound => (),
                Err(error) => return Err(error),
            }
        }
        if self.saved {
            move_new(&self.previous, &self.live)?;
        }
        Ok(())
    }
}

fn live_destination(folder: &Path, name: &str) -> Result<(PathBuf, bool), AppError> {
    let requested = folder.join(name);
    match fs::symlink_metadata(&requested) {
        Ok(metadata) => {
            if !is_regular_file(&metadata) {
                return Err(invalid_backup(
                    "A restore destination is not a regular file",
                ));
            }
            let resolved = fs::canonicalize(&requested)?;
            if resolved.parent() != Some(folder) || !same_filename(name, &resolved) {
                return Err(invalid_backup(
                    "A restore destination uses an ambiguous filename",
                ));
            }
            Ok((resolved, true))
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok((requested, false)),
        Err(error) => Err(error.into()),
    }
}

#[cfg(windows)]
fn same_filename(name: &str, resolved: &Path) -> bool {
    #[link(name = "kernel32")]
    extern "system" {
        fn CompareStringOrdinal(
            first: *const u16,
            first_length: i32,
            second: *const u16,
            second_length: i32,
            ignore_case: i32,
        ) -> i32;
    }
    let Some(actual) = resolved.file_name().and_then(|name| name.to_str()) else {
        return false;
    };
    let actual: Vec<u16> = actual.encode_utf16().collect();
    let expected: Vec<u16> = name.encode_utf16().collect();
    // Windows filename components fit in i32 lengths. Compare using Windows case rules.
    const CSTR_EQUAL: i32 = 2;
    unsafe {
        CompareStringOrdinal(
            actual.as_ptr(),
            actual.len() as i32,
            expected.as_ptr(),
            expected.len() as i32,
            1,
        ) == CSTR_EQUAL
    }
}

#[cfg(not(windows))]
fn same_filename(name: &str, resolved: &Path) -> bool {
    resolved.file_name().and_then(|name| name.to_str()) == Some(name)
}

#[cfg(windows)]
fn move_new(from: &Path, to: &Path) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use winapi::um::winbase::MoveFileExW;

    let from: Vec<u16> = from
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let to: Vec<u16> = to
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    // The canonical folder and validated names supply NUL-terminated Windows paths.
    if unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), 0) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(not(windows))]
fn move_new(from: &Path, to: &Path) -> io::Result<()> {
    // The application's named lock serializes app operations.
    match fs::symlink_metadata(to) {
        Ok(_) => Err(io::Error::from(io::ErrorKind::AlreadyExists)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => fs::rename(from, to),
        Err(error) => Err(error),
    }
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use zip::write::FileOptions;
    use zip::{CompressionMethod, ZipWriter};

    use super::*;
    use crate::state::{tab::Tab, tabs::Tabs};

    struct TestDir {
        root: PathBuf,
        docs: PathBuf,
        archive: PathBuf,
    }

    impl TestDir {
        fn new(entries: &[(&str, &[u8])]) -> Self {
            let root =
                std::env::temp_dir().join(format!("notepad-restore-test-{}", Uuid::new_v4()));
            let docs = root.join("docs");
            let archive = root.join("fixture.zip");
            fs::create_dir(&root).unwrap();
            let dir = Self {
                root,
                docs,
                archive,
            };
            fs::create_dir(&dir.docs).unwrap();
            fs::write(dir.docs.join("note.txt"), "old").unwrap();
            fs::write(dir.docs.join("local.txt"), "local").unwrap();

            let mut writer = ZipWriter::new(File::create(&dir.archive).unwrap());
            let options = FileOptions::default().compression_method(CompressionMethod::Stored);
            for (name, contents) in entries {
                writer.start_file(*name, options).unwrap();
                writer.write_all(contents).unwrap();
            }
            writer.finish().unwrap();
            dir
        }

        fn restore(
            &self,
            reload: impl FnOnce(&[PathBuf]) -> Result<(), AppError>,
        ) -> Result<(), AppError> {
            self.prepare()?.publish(reload)
        }

        fn prepare(&self) -> Result<PreparedRestore, AppError> {
            prepare(&self.docs, |destination| {
                fs::copy(&self.archive, destination)?;
                Ok(())
            })
        }

        fn read(&self, name: &str) -> String {
            fs::read_to_string(self.docs.join(name)).unwrap()
        }

        fn check_unchanged(&self) {
            assert_eq!(self.read("note.txt"), "old");
            assert_eq!(self.read("local.txt"), "local");
            assert_eq!(fs::read_dir(&self.docs).unwrap().count(), 2);
            assert_eq!(fs::read_dir(&self.root).unwrap().count(), 2);
        }
    }

    impl Drop for TestDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.root);
        }
    }

    #[test]
    fn restores_changed_and_new_notes_and_keeps_other_notes() {
        let dir = TestDir::new(&[("note.txt", b"restored"), ("new.txt", b"new")]);
        dir.restore(|_| {
            assert_eq!(dir.read("note.txt"), "restored");
            assert_eq!(dir.read("new.txt"), "new");
            Ok(())
        })
        .unwrap();
        assert_eq!(dir.read("local.txt"), "local");
        assert_eq!(fs::read_dir(&dir.root).unwrap().count(), 2);
    }

    #[cfg(windows)]
    #[test]
    fn preserves_existing_filename_spelling() {
        let dir = TestDir::new(&[("NOTE.txt", b"restored")]);
        dir.restore(|_| Ok(())).unwrap();
        assert_eq!(dir.read("note.txt"), "restored");
        assert!(fs::read_dir(&dir.docs)
            .unwrap()
            .any(|entry| entry.unwrap().file_name() == "note.txt"));
    }

    #[cfg(windows)]
    #[test]
    fn preserves_custom_windows_dacl() {
        use std::process::Command;

        let dir = TestDir::new(&[("note.txt", b"restored")]);
        let path = dir.docs.join("note.txt");
        let output = Command::new("icacls")
            .arg(&path)
            .arg("/inheritance:d")
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        let read_acl = || {
            let output = Command::new("icacls").arg(&path).output().unwrap();
            assert!(output.status.success(), "{output:?}");
            output.stdout
        };
        let previous_acl = read_acl();
        dir.restore(|_| Ok(())).unwrap();
        assert_eq!(read_acl(), previous_acl);
    }

    #[cfg(windows)]
    #[test]
    fn rejects_case_collisions_before_publication() {
        let dir = TestDir::new(&[("note.txt", b"restored"), ("NOTE.txt", b"duplicate")]);
        assert!(dir.restore(|_| panic!("must not reload")).is_err());
        dir.check_unchanged();
    }

    #[test]
    fn bad_checksum_in_later_entry_leaves_live_notes_unchanged() {
        let contents = b"second note data";
        let dir = TestDir::new(&[("note.txt", b"restored"), ("new.txt", contents)]);
        let mut archive = fs::read(&dir.archive).unwrap();
        let start = archive
            .windows(contents.len())
            .position(|bytes| bytes == contents)
            .unwrap();
        archive[start] ^= 1;
        fs::write(&dir.archive, archive).unwrap();

        assert!(dir.restore(|_| panic!("must not reload")).is_err());
        dir.check_unchanged();
    }

    #[test]
    fn reload_uses_exact_filenames_for_dotted_and_legacy_notes() {
        let dir = TestDir::new(&[
            ("note.v2.txt", b"restored"),
            ("legacy.saving.txt", b"legacy"),
        ]);
        fs::write(dir.docs.join("note.v2.txt"), "old dotted").unwrap();
        let mut tabs = Tabs::load_from(&dir.docs).unwrap();
        let snapshot = tabs.clone();
        let dotted_id = tabs
            .keys()
            .into_iter()
            .find(|&id| tabs.get(id).name == "note.v2")
            .unwrap();
        let _ = tabs.get_mut(dotted_id);
        assert!(tabs.same_notes(&snapshot));
        let local_id = tabs
            .keys()
            .into_iter()
            .find(|&id| tabs.get(id).name == "local")
            .unwrap();
        let unlocked = TabContent::Opened {
            text: "local".into(),
            password: "test password".into(),
        };
        tabs.get_mut(local_id).content = unlocked.clone();
        assert!(!tabs.same_notes(&snapshot));

        dir.restore(|files| {
            let loaded = files
                .iter()
                .map(|path| Tab::load(0, path))
                .collect::<Result<_, _>>()?;
            tabs.merge_restored(loaded);
            Ok(())
        })
        .unwrap();

        assert_eq!(tabs.keys().len(), 4);
        assert_eq!(tabs.get(local_id).content, unlocked);
        assert_eq!(
            tabs.get(dotted_id).content,
            TabContent::Clear {
                text: "restored".into()
            }
        );
        let legacy = tabs
            .keys()
            .into_iter()
            .map(|id| tabs.get(id))
            .find(|tab| tab.name == "legacy.saving")
            .unwrap();
        assert_eq!(
            legacy.content,
            TabContent::Clear {
                text: "legacy".into()
            }
        );
        assert_eq!(tabs.get(legacy.id).name, "legacy.saving");
        assert_eq!(dir.read("note.txt"), "old");
    }

    #[test]
    fn invalid_note_contents_fail_before_publication() {
        for contents in [b"\xff".as_slice(), b"ENC\xff"] {
            let dir = TestDir::new(&[("note.txt", b"restored"), ("new.txt", contents)]);
            assert!(matches!(
                dir.restore(|_| panic!("must not reload")),
                Err(AppError::InvalidEncryptedNote)
            ));
            dir.check_unchanged();
        }
    }

    #[test]
    fn failed_reload_rolls_back_replacements_and_additions() {
        let dir = TestDir::new(&[("note.txt", b"restored"), ("new.txt", b"new")]);
        let result = dir.restore(|_| {
            assert_eq!(dir.read("note.txt"), "restored");
            assert_eq!(dir.read("new.txt"), "new");
            Err(AppError::internal("reload failure"))
        });
        assert!(result.is_err());
        dir.check_unchanged();
    }

    #[test]
    fn failed_later_publication_rolls_back_replacements_and_additions() {
        let dir = TestDir::new(&[
            ("note.txt", b"restored"),
            ("new.txt", b"new"),
            ("last.txt", b"last"),
        ]);
        let restore = dir.prepare().unwrap();
        fs::remove_file(restore.workspace.path.join("incoming").join("last.txt")).unwrap();

        let result = restore.publish::<()>(|_| panic!("must not reload"));

        assert!(matches!(result, Err(AppError::Io(error)) if error.kind() == io::ErrorKind::NotFound));
        dir.check_unchanged();
    }

    #[test]
    fn interrupted_reload_rolls_back_replacements_and_additions() {
        let dir = TestDir::new(&[("note.txt", b"restored"), ("new.txt", b"new")]);
        let result = dir.restore(|_| {
            assert_eq!(dir.read("note.txt"), "restored");
            assert_eq!(dir.read("new.txt"), "new");
            panic!("simulated interruption");
        });
        assert!(matches!(
            result,
            Err(AppError::Internal("Restore stopped unexpectedly"))
        ));
        dir.check_unchanged();
    }

    #[test]
    fn rollback_restores_original_if_published_file_disappears() {
        let dir = TestDir::new(&[("note.txt", b"restored")]);
        let result = dir.restore(|_| {
            fs::remove_file(dir.docs.join("note.txt"))?;
            Err(AppError::internal("reload failure"))
        });
        assert!(result.is_err());
        dir.check_unchanged();
    }

    #[test]
    fn failed_rollback_keeps_original_note_in_recovery_directory() {
        let dir = TestDir::new(&[("note.txt", b"restored"), ("new.txt", b"new")]);
        let result = dir.restore(|_| {
            let note = dir.docs.join("note.txt");
            fs::remove_file(&note)?;
            fs::create_dir(note)?;
            Err(AppError::internal("reload failure"))
        });
        let workspace = fs::read_dir(&dir.docs)
            .unwrap()
            .map(|entry| entry.unwrap())
            .find(|entry| {
                entry
                    .file_name()
                    .to_string_lossy()
                    .starts_with(".notepad-restore-")
            })
            .unwrap()
            .path();
        let previous = fs::canonicalize(workspace.join("previous")).unwrap();
        let error = result.unwrap_err();
        assert!(error.to_string().contains(&*previous.to_string_lossy()));
        assert!(matches!(error, AppError::RestoreRollbackFailed { previous: path, .. } if path == previous));
        assert_eq!(
            fs::read_to_string(previous.join("note.txt")).unwrap(),
            "old"
        );
        assert_eq!(dir.read("local.txt"), "local");
        assert!(!dir.docs.join("new.txt").exists());
    }

    #[test]
    fn cleanup_abandoned_restores_removes_incomplete_and_keeps_recovery_dirs() {
        let dir = TestDir::new(&[]);
        let abandoned_no_prev = dir.docs.join(".notepad-restore-abandoned-1");
        fs::create_dir_all(abandoned_no_prev.join("incoming")).unwrap();
        fs::write(abandoned_no_prev.join("backup.zip"), b"zip").unwrap();

        let abandoned_empty_prev = dir.docs.join(".notepad-restore-abandoned-2");
        fs::create_dir_all(abandoned_empty_prev.join("previous")).unwrap();

        let recovery = dir.docs.join(".notepad-restore-recovery");
        fs::create_dir_all(recovery.join("previous")).unwrap();
        fs::write(recovery.join("previous").join("note.txt"), b"saved original").unwrap();

        cleanup_abandoned_restores(&dir.docs);

        assert!(!abandoned_no_prev.exists());
        assert!(!abandoned_empty_prev.exists());
        assert!(recovery.join("previous").join("note.txt").exists());
    }
}
