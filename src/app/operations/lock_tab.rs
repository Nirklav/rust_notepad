use eframe::egui;

use crate::app::{editor, NotepadApp};
use crate::error::AppError;
use crate::state::{
    tab::{Tab, TabActivity},
    tab_content::TabContent,
};
use crate::tasks::{BackgroundTask, ProgressReporter, TaskError};

use super::AppResource;

pub(in crate::app) struct LockTabTask {
    key: u64,
}

impl LockTabTask {
    pub(in crate::app) fn new(key: u64) -> Self {
        Self { key }
    }
}

impl BackgroundTask<NotepadApp> for LockTabTask {
    type Input = Tab;
    type State = u64;
    type Progress = ();
    type Output = Result<Tab, AppError>;

    fn name(&self) -> &'static str {
        "notepad-lock"
    }

    fn status(&self) -> &'static str {
        "Locking note…"
    }

    fn important(&self) -> bool {
        true
    }

    fn resources(&self) -> Vec<AppResource> {
        vec![AppResource::Tab(self.key)]
    }

    fn prepare(
        self,
        app: &mut NotepadApp,
        _ctx: &egui::Context,
    ) -> Option<(Self::Input, Self::State)> {
        if app.exit_planned || !app.state.tabs.is_idle() {
            return None;
        }
        let tab = app.state.tabs.try_get_mut(self.key)?;
        if tab.is_busy() || !matches!(tab.content, TabContent::Opened { .. }) {
            return None;
        }
        tab.set_activity(TabActivity::Locking);
        Some((tab.clone(), self.key))
    }

    fn run(mut tab: Self::Input, _progress: &ProgressReporter<Self::Progress>) -> Self::Output {
        tab.lock().map(|()| tab)
    }

    fn finish(
        key: Self::State,
        app: &mut NotepadApp,
        ctx: &egui::Context,
        result: Result<Self::Output, TaskError>,
    ) {
        if let Some(tab) = app.state.tabs.try_get_mut(key) {
            tab.set_activity(TabActivity::Idle);
        }
        match result {
            Ok(Ok(locked_tab)) => {
                if let Some(tab) = app.state.tabs.try_get_mut(key) {
                    tab.update(&locked_tab);
                }
                app.editors.remove(&key);
                editor::clear_last_focused_closed_tab(ctx, key);
                app.set_notice("Note locked");
            }
            Ok(Err(error)) => {
                if !app.exit_planned {
                    app.show_error(format!("Could not lock note: {error}"));
                }
            }
            Err(error) => {
                if !app.exit_planned {
                    let error = AppError::from(error);
                    app.show_error(format!("Could not lock note: {error}"));
                }
            }
        }
    }
}
