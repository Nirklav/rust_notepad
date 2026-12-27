use eframe::egui;
use zeroize::Zeroizing;

use crate::app::{ModalWindow, NotepadApp};
use crate::error::AppError;
use crate::state::tab::Tab;
use crate::tasks::{BackgroundTask, ResourceAccess, TaskError};

use super::AppResource;

pub(super) struct CreateTabTask {
    name: String,
    password: Option<Zeroizing<String>>,
    modal_seq: u64,
}

impl CreateTabTask {
    pub(super) fn new(
        name: String,
        password: Option<Zeroizing<String>>,
        modal_seq: u64,
    ) -> Self {
        Self {
            name,
            password,
            modal_seq,
        }
    }
}

impl BackgroundTask<NotepadApp> for CreateTabTask {
    type Input = (String, Option<Zeroizing<String>>);
    type State = u64;
    type Output = Result<Tab, AppError>;

    fn name(&self) -> &'static str {
        "notepad-create-tab"
    }

    fn status(&self) -> &'static str {
        "Creating note…"
    }

    fn important(&self) -> bool {
        true
    }

    fn resources(&self) -> Vec<ResourceAccess<AppResource>> {
        vec![ResourceAccess::Exclusive(AppResource::Tabs)]
    }

    fn prepare(
        self,
        app: &mut NotepadApp,
        _ctx: &egui::Context,
    ) -> Option<(Self::Input, Self::State)> {
        if app.editing_blocked() {
            if let Some(ModalWindow::NewFile(window)) = &mut app.modal {
                if window.open_seq() == self.modal_seq {
                    window.set_creating(false);
                }
            }
            return None;
        }
        if app.state.tabs.has_name(&self.name) {
            let message = AppError::FileAlreadyExist.to_string();
            if let Some(ModalWindow::NewFile(window)) = &mut app.modal {
                if window.open_seq() == self.modal_seq {
                    window.set_error(message);
                    return None;
                }
            }
            app.fail(message, true);
            return None;
        }
        Some(((self.name, self.password), self.modal_seq))
    }

    fn run((name, password): Self::Input) -> Self::Output {
        Tab::new(0, name, password)
    }

    fn finish(
        modal_seq: Self::State,
        app: &mut NotepadApp,
        _ctx: &egui::Context,
        result: Result<Self::Output, TaskError>,
    ) {
        let result = match result {
            Ok(inner) => inner,
            Err(error) => Err(AppError::from(error)),
        };

        match result {
            Ok(tab) => {
                app.lifecycle.acknowledge_recovery();
                let id = app.state.tabs.insert_created(tab);
                if matches!(
                    &app.modal,
                    Some(ModalWindow::NewFile(window)) if window.open_seq() == modal_seq
                ) {
                    app.modal = None;
                }
                app.active_tab = Some(id);
            }
            Err(error) => {
                if let Some(ModalWindow::NewFile(window)) = &mut app.modal {
                    if window.open_seq() == modal_seq {
                        window.set_error(error.to_string());
                        return;
                    }
                }
                app.fail(format!("Could not create note: {error}"), true);
            }
        }
    }
}
