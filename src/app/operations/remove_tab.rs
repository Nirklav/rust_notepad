use std::path::PathBuf;

use eframe::egui;

use crate::app::{editor, NotepadApp};
use crate::error::AppError;
use crate::state::tab::Tab;
use crate::tasks::{BackgroundTask, ResourceAccess, TaskError};

use super::AppResource;

pub(super) struct RemoveTabTask {
    key: u64,
}

impl RemoveTabTask {
    pub(super) fn new(key: u64) -> Self {
        Self { key }
    }
}

impl BackgroundTask<NotepadApp> for RemoveTabTask {
    type Input = String;
    type State = u64;
    type Output = Result<PathBuf, AppError>;

    fn name(&self) -> &'static str {
        "notepad-remove-tab"
    }

    fn status(&self) -> &'static str {
        "Deleting note…"
    }

    fn important(&self) -> bool {
        true
    }

    fn resources(&self) -> Vec<ResourceAccess<AppResource>> {
        vec![
            ResourceAccess::Exclusive(AppResource::Tabs),
            ResourceAccess::Exclusive(AppResource::Tab(self.key)),
        ]
    }

    fn prepare(
        self,
        app: &mut NotepadApp,
        _ctx: &egui::Context,
    ) -> Option<(Self::Input, Self::State)> {
        if app.editing_blocked() {
            return None;
        }
        let tab = app.state.tabs.try_get(self.key)?;
        Some((tab.file_name().to_owned(), self.key))
    }

    fn run(filename: Self::Input) -> Self::Output {
        Tab::remove_file(&filename)
    }

    fn finish(
        key: Self::State,
        app: &mut NotepadApp,
        ctx: &egui::Context,
        result: Result<Self::Output, TaskError>,
    ) {
        let result = match result {
            Ok(inner) => inner,
            Err(error) => Err(AppError::from(error)),
        };

        match result {
            Ok(staged_path) => {
                app.lifecycle.acknowledge_recovery();
                app.state.tabs.commit_removed(key, staged_path);
                app.editors.remove(&key);
                editor::clear_last_focused_closed_tab(ctx, key);
                app.ensure_active_tab();
            }
            Err(error) => {
                app.fail(format!("Could not delete note: {error}"), true);
            }
        }
    }
}
