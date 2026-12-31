use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use crate::state;
use crate::error::AppError;
use crate::state::tab::{SaveStamp, Tab};

#[derive(Default)]
pub(crate) struct SavedNotes {
    stamps: Vec<(u64, SaveStamp)>,
    removed: Vec<PathBuf>,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) struct TabsRevision {
    structural: u64,
    docs: Vec<(u64, u64)>,
}

#[derive(Clone)]
pub struct Tabs {
    tabs: HashMap<u64, Tab>,
    to_remove: Vec<PathBuf>,
    rev: u64,
}

impl Tabs {
    pub fn load() -> Result<Self, AppError> {
        let docs_path = state::docs_path()?;
        if docs_path.exists() {
            crate::backups::cleanup_abandoned_restores(&docs_path);
        }
        match Self::load_from(&docs_path) {
            Err(AppError::Io(error)) if error.kind() == io::ErrorKind::NotFound && !docs_path.exists() => {
                fs::create_dir(&docs_path)?;
                let mut file = File::create(docs_path.join("text.txt"))?;
                write!(file, "New text")?;
                Self::load_from(&docs_path)
            }
            result => result,
        }
    }

    pub(crate) fn load_from(docs_path: &Path) -> Result<Self, AppError> {
        let (rev, tabs) = Self::load_tabs(docs_path)?;
        Ok(Tabs {
            tabs,
            to_remove: Vec::new(),
            rev,
        })
    }

    pub(crate) fn merge_restored(&mut self, tabs: Vec<Tab>) {
        for mut loaded_tab in tabs {
            let pair = self.tabs
                .iter_mut()
                .find(|p| p.1.file_name() == loaded_tab.file_name());

            if let Some((_, tab)) = pair {
                tab.update(&loaded_tab);
            } else {
                self.rev += 1;
                loaded_tab.id = self.rev;
                self.tabs.insert(self.rev, loaded_tab);
            }
        }
    }

    fn load_tabs(docs_path: &Path) -> Result<(u64, HashMap<u64, Tab>), AppError> {
        let mut tabs = HashMap::new();
        let mut rev = 0;
        for path in state::docs(docs_path)? {
            rev += 1;
            let tab = Tab::load(rev, &path)?;
            tabs.insert(tab.id, tab);
        }
        Ok((rev, tabs))
    }

    pub fn keys(&self) -> Vec<u64> {
        let mut keys = Vec::<u64>::new();
        for key in self.tabs.keys() {
            keys.push(*key);
        }
        keys.sort();
        keys
    }

    pub fn try_get(&self, key: u64) -> Option<&Tab> {
        self.tabs.get(&key)
    }

    pub fn try_get_mut(&mut self, key: u64) -> Option<&mut Tab> {
        self.tabs.get_mut(&key)
    }

    #[cfg(test)]
    pub fn get(&self, key: u64) -> &Tab {
        self.tabs.get(&key).expect("Index error")
    }

    #[cfg(test)]
    pub fn get_mut(&mut self, key: u64) -> &mut Tab {
        self.tabs.get_mut(&key).expect("Index error")
    }

    pub fn has_name(&self, name: &str) -> bool {
        #[cfg(windows)]
        {
            let target = name.to_lowercase();
            self.tabs
                .values()
                .any(|tab| tab.name.to_lowercase() == target)
        }
        #[cfg(not(windows))]
        {
            self.tabs.values().any(|tab| tab.name == name)
        }
    }

    pub(crate) fn insert_created(&mut self, mut tab: Tab) -> u64 {
        self.rev += 1;
        tab.id = self.rev;
        let id = tab.id;
        self.tabs.insert(id, tab);
        id
    }

    pub(crate) fn commit_removed(&mut self, key: u64, staged_path: PathBuf) {
        self.tabs.remove(&key);
        self.to_remove.push(staged_path);
        self.rev += 1;
    }

    #[cfg(test)]
    pub(super) fn remove_in(&mut self, key: u64, dir: &Path) -> Result<(), AppError> {
        let tab = self.tabs.get(&key).ok_or(AppError::internal("The note is already closed"))?;
        let path = tab.remove_in(dir)?;

        self.commit_removed(key, path);
        Ok(())
    }

    pub(crate) fn revision(&self) -> TabsRevision {
        let mut docs: Vec<(u64, u64)> = self
            .tabs
            .iter()
            .filter_map(|(&id, tab)| tab.doc_rev().map(|rev| (id, rev)))
            .collect();
        docs.sort_unstable();
        TabsRevision {
            structural: self.rev,
            docs,
        }
    }

    #[cfg(test)]
    pub(crate) fn same_notes(&self, other: &Self) -> bool {
        self.rev == other.rev && self.tabs == other.tabs
    }

    pub(crate) fn apply_saved(&mut self, saved: SavedNotes) {
        for (id, stamp) in saved.stamps {
            if let Some(tab) = self.tabs.get_mut(&id) {
                // The editor may have changed the text after the worker took its snapshot.
                tab.record_saved(stamp);
            }
        }
        if !saved.removed.is_empty() {
            self.to_remove.retain(|path| !saved.removed.contains(path));
        }
    }

    pub(crate) fn save(&self) -> (SavedNotes, Result<(), AppError>) {
        match state::docs_path() {
            Ok(path) => self.save_to(&path),
            Err(error) => (SavedNotes::default(), Err(error)),
        }
    }

    pub(super) fn save_to(&self, docs_path: &Path) -> (SavedNotes, Result<(), AppError>) {
        let mut saved = SavedNotes::default();
        let result = (|| {
            // Phase 1: write, sync, and prepare permissions for every changed note.
            // If any note fails here, dropping `staged` cleans up all temp files
            // without modifying any live note on disk.
            let mut staged = Vec::new();
            for (id, tab) in &self.tabs {
                if let Some(save) = tab.stage_save_to(&docs_path.join(tab.file_name()))? {
                    staged.push((*id, save));
                }
            }

            // Phase 2: atomically replace each destination file.
            for (id, save) in staged {
                if let Some(stamp) = save.commit()? {
                    saved.stamps.push((id, stamp));
                }
            }

            // Phase 3: remove files staged for deletion.
            for path in &self.to_remove {
                match fs::remove_file(path) {
                    Ok(()) => saved.removed.push(path.clone()),
                    Err(error) if error.kind() == io::ErrorKind::NotFound => {
                        saved.removed.push(path.clone());
                    }
                    Err(error) => return Err(error.into()),
                }
            }

            Ok(())
        })();
        (saved, result)
    }
}

#[cfg(test)]
mod tests {
    use std::env;
    use std::fs;
    use std::path::PathBuf;

    use uuid::Uuid;

    use super::*;
    use crate::state::note_text::NoteText;
    use crate::state::tab_content::TabContent;

    struct TestDir(PathBuf);

    impl TestDir {
        fn new() -> Self {
            let path = env::temp_dir().join(format!("notepad-tabs-test-{}", Uuid::new_v4()));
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
    fn staging_failure_leaves_other_notes_untouched_and_cleans_temps() {
        let dir = TestDir::new();
        let first_path = dir.0.join("first.txt");
        let second_path = dir.0.join("second.txt");
        fs::write(&first_path, "original first").unwrap();
        fs::write(&second_path, "original second").unwrap();

        let mut first = Tab::load(1, &first_path).unwrap();
        first.content = TabContent::Clear {
            text: NoteText::from("updated first"),
        };
        let mut second = Tab::load(2, &second_path).unwrap();
        second.content = TabContent::Clear {
            text: NoteText::from("updated second"),
        };

        // Replace second.txt with a directory so staging fails in note_metadata.
        fs::remove_file(&second_path).unwrap();
        fs::create_dir(&second_path).unwrap();

        let mut tabs_map = HashMap::new();
        tabs_map.insert(1, first);
        tabs_map.insert(2, second);

        let tabs = Tabs {
            tabs: tabs_map,
            to_remove: Vec::new(),
            rev: 0,
        };

        let (saved, result) = tabs.save_to(&dir.0);
        assert!(result.is_err());
        assert!(saved.stamps.is_empty());
        assert!(saved.removed.is_empty());
        // First note must remain untouched on disk because staging failed before commit.
        assert_eq!(fs::read_to_string(&first_path).unwrap(), "original first");

        // No temp files should remain in the directory.
        let leftovers: Vec<_> = fs::read_dir(&dir.0)
            .unwrap()
            .filter_map(Result::ok)
            .filter(|entry| entry.file_name().to_string_lossy().ends_with(".tmp"))
            .collect();
        assert!(leftovers.is_empty(), "leftover temp files: {:?}", leftovers);
    }

    #[test]
    fn apply_saved_retains_unremoved_deletes_on_partial_phase3_failure() {
        let dir = TestDir::new();
        let kept_path = dir.0.join("kept.txt");
        let del1_path = dir.0.join("del1.txt");
        let del2_dir = dir.0.join("del2-as-dir");
        fs::write(&kept_path, "before").unwrap();
        fs::write(&del1_path, "gone").unwrap();
        fs::create_dir(&del2_dir).unwrap();

        let mut tabs = Tabs::load_from(&dir.0).unwrap();
        let kept_id = tabs
            .keys()
            .into_iter()
            .find(|&id| tabs.get(id).name == "kept")
            .unwrap();
        let del1_id = tabs
            .keys()
            .into_iter()
            .find(|&id| tabs.get(id).name == "del1")
            .unwrap();
        tabs.get_mut(kept_id).content = TabContent::Clear {
            text: NoteText::from("after"),
        };
        tabs.remove_in(del1_id, &dir.0).unwrap();
        // Second staged delete points to a directory so fs::remove_file fails in Phase 3.
        tabs.to_remove.push(del2_dir.clone());

        let (saved, result) = tabs.save_to(&dir.0);
        assert!(result.is_err());
        assert_eq!(saved.removed.len(), 1);
        tabs.apply_saved(saved);

        assert_eq!(fs::read_to_string(&kept_path).unwrap(), "after");
        assert_eq!(tabs.to_remove, vec![del2_dir]);
    }

    #[test]
    fn insert_created_and_commit_removed_advance_revision() {
        let dir = TestDir::new();
        let mut tabs = Tabs::load_from(&dir.0).unwrap();
        let rev0 = tabs.revision();

        let tab = Tab::new_in(0, "created".to_string(), None, &dir.0).unwrap();
        let id = tabs.insert_created(tab);
        let rev1 = tabs.revision();
        assert_ne!(rev0, rev1);
        assert!(tabs.has_name("created"));

        let staged = tabs.get(id).remove_in(&dir.0).unwrap();
        tabs.commit_removed(id, staged);
        let rev2 = tabs.revision();
        assert_ne!(rev1, rev2);
        assert!(!tabs.has_name("created"));
    }
}
