use eframe::egui;

use crate::app::{editor, NotepadApp};
use crate::error::AppError;
use crate::state::{tab::Tab, tab_content::TabContent};
use crate::tasks::{BackgroundTask, ResourceAccess, TaskError};

use super::AppResource;

pub(super) struct UnlockTabTask {
    key: u64,
}

impl UnlockTabTask {
    pub(super) fn new(key: u64) -> Self {
        Self { key }
    }
}

impl BackgroundTask<NotepadApp> for UnlockTabTask {
    type Input = Tab;
    type State = u64;
    type Output = Result<Tab, AppError>;

    fn name(&self) -> &'static str {
        "notepad-unlock"
    }

    fn status(&self) -> &'static str {
        "Unlocking note…"
    }

    fn important(&self) -> bool {
        false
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
        if !matches!(tab.content, TabContent::Closed { .. }) {
            return None;
        }
        Some((tab.clone(), self.key))
    }

    fn run(mut tab: Self::Input) -> Self::Output {
        tab.open().map(|()| tab)
    }

    fn finish(
        key: Self::State,
        app: &mut NotepadApp,
        ctx: &egui::Context,
        result: Result<Self::Output, TaskError>,
    ) {
        match result {
            Ok(Ok(unlocked_tab)) => {
                if let Some(tab) = app.state.tabs.try_get_mut(key) {
                    tab.update(&unlocked_tab);
                }
                app.editors.remove(&key);
                editor::clear_last_focused_closed_tab(ctx, key);
            }
            Ok(Err(error)) => {
                if !app.is_exiting() {
                    if let Some(tab) = app.state.tabs.try_get_mut(key) {
                        if let TabContent::Closed {
                            error: tab_error, ..
                        } = &mut tab.content
                        {
                            *tab_error = Some(error.to_string());
                        }
                    }
                    editor::clear_last_focused_closed_tab(ctx, key);
                }
            }
            Err(error) => {
                if !app.is_exiting() {
                    if let Some(tab) = app.state.tabs.try_get_mut(key) {
                        if let TabContent::Closed {
                            error: tab_error, ..
                        } = &mut tab.content
                        {
                            *tab_error = Some(AppError::from(error).to_string());
                        }
                    }
                    editor::clear_last_focused_closed_tab(ctx, key);
                }
            }
        }
    }
}
