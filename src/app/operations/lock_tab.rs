use eframe::egui;

use crate::app::{editor, NotepadApp};
use crate::error::AppError;
use crate::state::{tab::Tab, tab_content::TabContent};
use crate::tasks::{BackgroundTask, ResourceAccess, TaskError};

use super::AppResource;

pub(super) struct LockTabTask {
    key: u64,
}

impl LockTabTask {
    pub(super) fn new(key: u64) -> Self {
        Self { key }
    }
}

impl BackgroundTask<NotepadApp> for LockTabTask {
    type Input = Tab;
    type State = u64;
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

    fn resources(&self) -> Vec<ResourceAccess<AppResource>> {
        vec![
            ResourceAccess::Shared(AppResource::Tabs),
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
        if !matches!(tab.content, TabContent::Opened { .. }) {
            return None;
        }
        Some((tab.clone(), self.key))
    }

    fn run(mut tab: Self::Input) -> Self::Output {
        tab.lock().map(|()| tab)
    }

    fn finish(
        key: Self::State,
        app: &mut NotepadApp,
        ctx: &egui::Context,
        result: Result<Self::Output, TaskError>,
    ) {
        match result {
            Ok(Ok(locked_tab)) => {
                app.lifecycle.acknowledge_recovery();
                if let Some(tab) = app.state.tabs.try_get_mut(key) {
                    tab.update(&locked_tab);
                }
                app.editors.remove(&key);
                editor::clear_last_focused_closed_tab(ctx, key);
                app.set_notice("Note locked");
            }
            Ok(Err(error)) => {
                if !app.is_exiting() {
                    app.show_error(format!("Could not lock note: {error}"));
                }
            }
            Err(error) => {
                if !app.is_exiting() {
                    let error = AppError::from(error);
                    app.show_error(format!("Could not lock note: {error}"));
                }
            }
        }
    }
}
