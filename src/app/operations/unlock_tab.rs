use eframe::egui;

use crate::app::{editor, NotepadApp};
use crate::error::AppError;
use crate::state::{tab::Tab, tab_content::TabContent};
use crate::tasks::{BackgroundTask, ProgressReporter, TaskError};

pub(in crate::app) struct UnlockTabTask {
    key: u64,
}

impl UnlockTabTask {
    pub(in crate::app) fn new(key: u64) -> Self {
        Self { key }
    }
}

impl BackgroundTask<NotepadApp> for UnlockTabTask {
    type Input = Tab;
    type State = u64;
    type Progress = ();
    type Output = Result<Tab, AppError>;

    fn name(&self) -> &'static str {
        "notepad-unlock"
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
        app.state.operation_status = "Unlocking note…";
        app.state.tabs.set_disk_busy(true);
        Some((tab, self.key))
    }

    fn run(mut tab: Self::Input, _progress: &ProgressReporter<Self::Progress>) -> Self::Output {
        tab.open().map(|()| tab)
    }

    fn finish(
        key: Self::State,
        app: &mut NotepadApp,
        ctx: &egui::Context,
        result: Result<Self::Output, TaskError>,
    ) {
        app.clear_operation_flags();
        match result {
            Ok(Ok(unlocked_tab)) => {
                if let Some(tab) = app.state.tabs.try_get_mut(key) {
                    tab.update(&unlocked_tab);
                }
                app.editors.remove(&key);
                editor::clear_last_focused_closed_tab(ctx);
            }
            Ok(Err(error)) => {
                if app.exit.is_none() {
                    if let Some(tab) = app.state.tabs.try_get_mut(key) {
                        if let TabContent::Closed {
                            error: tab_error, ..
                        } = &mut tab.content
                        {
                            *tab_error = Some(error.to_string());
                        }
                    }
                    editor::clear_last_focused_closed_tab(ctx);
                }
            }
            Err(error) => {
                if app.exit.is_none() {
                    if let Some(tab) = app.state.tabs.try_get_mut(key) {
                        if let TabContent::Closed {
                            error: tab_error, ..
                        } = &mut tab.content
                        {
                            *tab_error = Some(AppError::from(error).to_string());
                        }
                    }
                    editor::clear_last_focused_closed_tab(ctx);
                }
            }
        }
        app.complete_operation(ctx, false);
    }
}
