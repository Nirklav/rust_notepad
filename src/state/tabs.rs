use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use crate::state;
use crate::error::AppError;
use crate::state::tab::{SaveStamp, Tab};

#[derive(Default)]
pub(crate) struct SavedNotes(Vec<(u64, SaveStamp)>);

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum TabsActivity {
    #[default]
    Idle,
    Saving,
    Restoring,
}

#[derive(Clone)]
pub struct Tabs {
    tabs: HashMap<u64, Tab>,
    to_remove: Vec<PathBuf>,
    rev: u64,
    activity: TabsActivity,
}

impl Tabs {
    pub fn load() -> Result<Self, AppError> {
        let docs_path = state::docs_path()?;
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
            activity: TabsActivity::Idle,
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
        self.tabs.values().any(|tab| tab.name == name)
    }

    pub fn add(&mut self, name: String, password: Option<String>) -> Result<u64, AppError> {
        self.ensure_idle()?;
        for tab in self.tabs.values() {
            if tab.name == name {
                return Err(AppError::FileAlreadyExist)
            }
        }

        self.rev += 1;
        let tab = Tab::new(self.rev, name, password)?;
        let id = tab.id;
        self.tabs.insert(id, tab);

        Ok(id)
    }

    pub fn remove(&mut self, key: u64) -> Result<(), AppError> {
        self.ensure_idle()?;
        let tab = self.tabs.get(&key).ok_or(AppError::internal("The note is already closed"))?;
        if tab.is_busy() {
            return Err(AppError::internal("The note is currently busy. Try again when finished"));
        }
        let path = tab.remove()?;

        self.tabs.remove(&key);
        self.to_remove.push(path);
        self.rev += 1;
        Ok(())
    }

    #[cfg(test)]
    pub(super) fn remove_in(&mut self, key: u64, dir: &Path) -> Result<(), AppError> {
        self.ensure_idle()?;
        let tab = self.tabs.get(&key).ok_or(AppError::internal("The note is already closed"))?;
        if tab.is_busy() {
            return Err(AppError::internal("The note is currently busy. Try again when finished"));
        }
        let path = tab.remove_in(dir)?;

        self.tabs.remove(&key);
        self.to_remove.push(path);
        self.rev += 1;
        Ok(())
    }

    pub fn is_idle(&self) -> bool {
        self.activity == TabsActivity::Idle
    }

    pub fn is_restoring(&self) -> bool {
        self.activity == TabsActivity::Restoring
    }

    pub(crate) fn set_activity(&mut self, activity: TabsActivity) {
        self.activity = activity;
    }

    fn ensure_idle(&self) -> Result<(), AppError> {
        if !self.is_idle() {
            return Err(AppError::internal("The notes are being saved or restored. Try again when finished"));
        }
        Ok(())
    }

    #[cfg(test)]
    pub(crate) fn same_notes(&self, other: &Self) -> bool {
        self.rev == other.rev && self.tabs == other.tabs
    }

    pub(crate) fn saved(&mut self) {
        self.to_remove.clear();
    }

    pub(crate) fn record_saved(&mut self, saved: SavedNotes) {
        for (id, stamp) in saved.0 {
            if let Some(tab) = self.tabs.get_mut(&id) {
                // The editor may have changed the text after the worker took its snapshot.
                tab.record_saved(stamp);
            }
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
            for (id, tab) in &self.tabs {
                if let Some(stamp) = tab.save_to(&docs_path.join(tab.file_name()))? {
                    saved.0.push((*id, stamp));
                }
            }

            for path in &self.to_remove {
                match fs::remove_file(path) {
                    Ok(()) => (),
                    Err(error) if error.kind() == io::ErrorKind::NotFound => (),
                    Err(error) => return Err(error.into()),
                }
            }

            Ok(())
        })();
        (saved, result)
    }
}
