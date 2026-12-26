use eframe::egui;

use crate::app::{editor, NotepadApp};
use crate::error::AppError;
use crate::state::tab::Tab;
use crate::tasks::{BackgroundTask, ProgressReporter, TaskError};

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

    fn prepare(self, app: &mut NotepadApp, _ctx: &egui::Context) -> Option<(Self::Input, Self::State)> {
        if !app.can_start_operation()
            || app.state.editing_blocked
            || app.state.tabs.disk_busy()
        {
            return None;
        }
        let tab = app.state.tabs.try_get(self.key).cloned()?;
        app.state.editing_blocked = true;
        app.state.operation_status = "Locking note…";
        app.state.tabs.set_disk_busy(true);
        Some((tab, self.key))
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
        app.clear_operation_flags();
        match result {
            Ok(Ok(locked_tab)) => {
                if let Some(tab) = app.state.tabs.try_get_mut(key) {
                    tab.update(&locked_tab);
                }
                app.editors.remove(&key);
                editor::clear_last_focused_closed_tab(ctx);
                app.set_notice("Note locked");
            }
            Ok(Err(error)) => {
                if app.exit.is_none() {
                    app.show_error(format!("Could not lock note: {error}"));
                }
            }
            Err(error) => {
                if app.exit.is_none() {
                    let error = AppError::from(error);
                    app.show_error(format!("Could not lock note: {error}"));
                }
            }
        }
        app.complete_operation(ctx, false);
    }
}
