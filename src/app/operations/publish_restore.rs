use eframe::egui;

use crate::app::NotepadApp;
use crate::backups::PreparedRestore;
use crate::error::AppError;
use crate::state::{
    tab::Tab,
    tabs::{SavedNotes, Tabs},
};
use crate::tasks::{BackgroundTask, ProgressReporter, TaskError};

pub(super) struct PublishRestoreTask {
    restore: PreparedRestore,
}

impl PublishRestoreTask {
    pub(super) fn new(restore: PreparedRestore) -> Self {
        Self { restore }
    }
}

pub(super) enum PublishOutput {
    SaveFailed(SavedNotes, AppError),
    Published(SavedNotes, Result<Vec<Tab>, AppError>),
}

impl BackgroundTask<NotepadApp> for PublishRestoreTask {
    type Input = (Tabs, PreparedRestore);
    type State = ();
    type Progress = ();
    type Output = PublishOutput;

    fn name(&self) -> &'static str {
        "notepad-restore-publish"
    }

    fn prepare(self, app: &mut NotepadApp, _ctx: &egui::Context) -> Option<(Self::Input, Self::State)> {
        app.state.editing_blocked = true;
        app.state.operation_status = "Applying restored notes…";
        app.state.tabs.set_disk_busy(true);
        Some(((app.state.tabs.clone(), self.restore), ()))
    }

    fn run(
        (tabs, restore): Self::Input,
        _progress: &ProgressReporter<Self::Progress>,
    ) -> Self::Output {
        let (saved, result) = tabs.save();
        if let Err(error) = result {
            return PublishOutput::SaveFailed(saved, error);
        }
        PublishOutput::Published(
            saved,
            restore.publish(|paths| paths.iter().map(|path| Tab::load(0, path)).collect()),
        )
    }

    fn finish(
        _state: Self::State,
        app: &mut NotepadApp,
        ctx: &egui::Context,
        result: Result<Self::Output, TaskError>,
    ) {
        app.clear_operation_flags();
        match result {
            Ok(PublishOutput::SaveFailed(saved, error)) => {
                app.state.tabs.record_saved(saved);
                app.fail(format!("Could not save all notes locally. {error}"), true);
            }
            Ok(PublishOutput::Published(saved, result)) => {
                app.state.tabs.record_saved(saved);
                app.state.tabs.saved();
                match result {
                    Ok(tabs) => {
                        app.state.tabs.merge_restored(tabs);
                        app.editors.clear();
                        app.ensure_active_tab();
                        app.set_notice("Backup restored");
                    }
                    Err(error) => {
                        app.exit = None;
                        let save_status = if matches!(error, AppError::RestoreRollbackFailed { .. })
                            && std::mem::take(&mut app.queued_save)
                        {
                            " The queued save was canceled."
                        } else {
                            ""
                        };
                        app.show_error(format!(
                            "Could not restore the backup.{save_status} {error}"
                        ));
                    }
                }
            }
            Err(error) => {
                let error = AppError::from(error);
                app.fail(format!("Could not apply the restored backup. {error}"), true);
            }
        }
        app.complete_operation(ctx, false);
    }
}
