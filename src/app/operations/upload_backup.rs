use eframe::egui;

use crate::app::NotepadApp;
use crate::backups::{Backup, BackupArchive};
use crate::error::AppError;
use crate::state::{config::Config, tabs::Tabs};
use crate::tasks::{BackgroundTask, ProgressReporter, TaskError};

pub(super) struct UploadBackupTask {
    config: Config,
    archive: BackupArchive,
    snapshot: Option<Tabs>,
}

impl UploadBackupTask {
    pub(super) fn new(config: Config, archive: BackupArchive, snapshot: Option<Tabs>) -> Self {
        Self {
            config,
            archive,
            snapshot,
        }
    }
}

pub(super) struct UploadBackupState {
    config: Config,
    snapshot: Option<Tabs>,
}

impl BackgroundTask<NotepadApp> for UploadBackupTask {
    type Input = (Config, BackupArchive);
    type State = UploadBackupState;
    type Progress = ();
    type Output = Result<(), AppError>;

    fn name(&self) -> &'static str {
        "notepad-backup-upload"
    }

    fn prepare(self, app: &mut NotepadApp, _ctx: &egui::Context) -> Option<(Self::Input, Self::State)> {
        app.state.operation_status = "Backing up to Google Drive…";
        let state = UploadBackupState {
            config: self.config.clone(),
            snapshot: self.snapshot,
        };
        Some(((self.config, self.archive), state))
    }

    fn run(
        (config, archive): Self::Input,
        _progress: &ProgressReporter<Self::Progress>,
    ) -> Self::Output {
        Backup::google_drive()?.backup((&config.backup_folder, &config.backup_file), &archive)
    }

    fn finish(
        state: Self::State,
        app: &mut NotepadApp,
        ctx: &egui::Context,
        result: Result<Self::Output, TaskError>,
    ) {
        app.clear_operation_flags();
        let mut backup_current = false;
        match result {
            Ok(Ok(())) => {
                app.set_notice("Backup uploaded to Google Drive");
                backup_current = state
                    .snapshot
                    .as_ref()
                    .is_some_and(|tabs| app.state.tabs.same_notes(tabs))
                    && state.config.backup_folder == app.state.config.backup_folder
                    && state.config.backup_file == app.state.config.backup_file;
            }
            Ok(Err(error)) => app.backup_failed(error),
            Err(error) => app.backup_failed(error.into()),
        }
        app.complete_operation(ctx, backup_current);
    }
}
