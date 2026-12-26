use eframe::egui;

use crate::app::NotepadApp;
use crate::error::AppError;
use crate::state::tabs::{SavedNotes, Tabs, TabsActivity};
use crate::tasks::{BackgroundTask, ProgressReporter, TaskError};

use super::AppResource;

const SAVE_AUTO_KEY: &str = "save-auto";

pub(in crate::app) struct SaveNotesTask {
    resources: Vec<AppResource>,
    dedup_key: Option<&'static str>,
}

impl SaveNotesTask {
    pub(in crate::app) fn auto(resources: Vec<AppResource>) -> Self {
        Self {
            resources,
            dedup_key: Some(SAVE_AUTO_KEY),
        }
    }

    pub(in crate::app) fn manual(resources: Vec<AppResource>) -> Self {
        Self {
            resources,
            dedup_key: None,
        }
    }
}

pub(in crate::app) enum SaveOutput {
    Saved(SavedNotes),
    Failed(SavedNotes, AppError),
}

impl BackgroundTask<NotepadApp> for SaveNotesTask {
    type Input = Tabs;
    type State = ();
    type Progress = ();
    type Output = SaveOutput;

    fn name(&self) -> &'static str {
        "notepad-save"
    }

    fn status(&self) -> &'static str {
        "Saving notes…"
    }

    fn important(&self) -> bool {
        true
    }

    fn resources(&self) -> Vec<AppResource> {
        self.resources.clone()
    }

    fn dedup_key(&self) -> Option<&'static str> {
        self.dedup_key
    }

    fn prepare(
        self,
        app: &mut NotepadApp,
        _ctx: &egui::Context,
    ) -> Option<(Self::Input, Self::State)> {
        if app.has_exit_confirm() || app.restore_rollback_failed {
            return None;
        }
        app.last_save_failed = false;
        app.state.tabs.set_activity(TabsActivity::Saving);
        Some((app.state.tabs.clone(), ()))
    }

    fn run(tabs: Self::Input, _progress: &ProgressReporter<Self::Progress>) -> Self::Output {
        let (saved, result) = tabs.save();
        match result {
            Ok(()) => SaveOutput::Saved(saved),
            Err(error) => SaveOutput::Failed(saved, error),
        }
    }

    fn finish(
        _state: Self::State,
        app: &mut NotepadApp,
        _ctx: &egui::Context,
        result: Result<Self::Output, TaskError>,
    ) {
        app.state.tabs.set_activity(TabsActivity::Idle);
        match result {
            Ok(SaveOutput::Saved(saved)) => {
                app.state.tabs.record_saved(saved);
                app.state.tabs.saved();
                app.set_notice("All notes saved");
            }
            Ok(SaveOutput::Failed(saved, error)) => {
                app.last_save_failed = true;
                app.state.tabs.record_saved(saved);
                app.fail(format!("Could not save all notes locally. {error}"), true);
            }
            Err(error) => {
                app.last_save_failed = true;
                let error = AppError::from(error);
                app.fail(format!("Could not save all notes locally. {error}"), true);
            }
        }
    }
}
