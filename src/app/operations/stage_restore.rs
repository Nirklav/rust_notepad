use eframe::egui;

use crate::app::NotepadApp;
use crate::backups::{Backup, PreparedRestore};
use crate::error::AppError;
use crate::state::{self, config::Config, tabs::Tabs};
use crate::tasks::{BackgroundTask, ProgressReporter, TaskError};

use super::{discard_restore::DiscardRestoreTask, publish_restore::PublishRestoreTask};

pub(in crate::app) struct StageRestoreTask {
    config: Config,
}

impl StageRestoreTask {
    pub(in crate::app) fn new(config: Config) -> Self {
        Self { config }
    }
}

impl BackgroundTask<NotepadApp> for StageRestoreTask {
    type Input = Config;
    type State = Tabs;
    type Progress = ();
    type Output = Result<PreparedRestore, AppError>;

    fn name(&self) -> &'static str {
        "notepad-restore-download"
    }

    fn prepare(self, app: &mut NotepadApp, _ctx: &egui::Context) -> Option<(Self::Input, Self::State)> {
        if !app.can_start_operation() || app.state.tabs.disk_busy() {
            return None;
        }
        let snapshot = app.state.tabs.clone();
        app.state.operation_status = "Downloading backup from Google Drive…";
        Some((self.config, snapshot))
    }

    fn run(config: Self::Input, _progress: &ProgressReporter<Self::Progress>) -> Self::Output {
        let path = state::docs_path()?;
        Backup::google_drive()?
            .prepare_restore((&config.backup_folder, &config.backup_file), &path)
    }

    fn finish(
        snapshot: Self::State,
        app: &mut NotepadApp,
        ctx: &egui::Context,
        result: Result<Self::Output, TaskError>,
    ) {
        app.clear_operation_flags();
        match result {
            Ok(Ok(restore)) => {
                let spawned = if app.exit.is_none() && app.state.tabs.same_notes(&snapshot) {
                    app.spawn(ctx, PublishRestoreTask::new(restore))
                } else {
                    if app.exit.is_none() {
                        app.show_info(
                            "Notes changed during the download. Restore was canceled. Try restoring again when you are ready to replace those notes.",
                        );
                    }
                    app.spawn(ctx, DiscardRestoreTask::new(restore))
                };
                if spawned {
                    return;
                }
            }
            Ok(Err(error)) if app.exit.is_none() => {
                app.show_error(format!(
                    "Could not download or prepare the backup. {error}"
                ));
            }
            Err(error) if app.exit.is_none() => {
                let error = AppError::from(error);
                app.show_error(format!(
                    "Could not download or prepare the backup. {error}"
                ));
            }
            Ok(Err(_)) | Err(_) => (),
        }
        app.complete_operation(ctx, false);
    }
}
