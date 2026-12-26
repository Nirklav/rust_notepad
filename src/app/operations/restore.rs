use eframe::egui;

use crate::app::{AppMode, NotepadApp};
use crate::backups::{Backup, PreparedRestore};
use crate::error::AppError;
use crate::state::{
    self,
    config::Config,
    tab::Tab,
    tabs::{SavedNotes, Tabs},
};
use crate::tasks::{BackgroundTask, TaskError};

use super::AppResource;

pub(in crate::app) struct DownloadBackupTask {
    config: Config,
}

impl DownloadBackupTask {
    pub(in crate::app) fn new(config: Config) -> Self {
        Self { config }
    }
}

impl BackgroundTask<NotepadApp> for DownloadBackupTask {
    type Input = Config;
    type State = ();
    type Output = Result<PreparedRestore, AppError>;

    fn name(&self) -> &'static str {
        "notepad-restore-download"
    }

    fn status(&self) -> &'static str {
        "Downloading backup from Google Drive…"
    }

    fn important(&self) -> bool {
        false
    }

    fn resources(&self) -> Vec<AppResource> {
        vec![AppResource::RemoteBackup]
    }

    fn prepare(
        self,
        app: &mut NotepadApp,
        _ctx: &egui::Context,
    ) -> Option<(Self::Input, Self::State)> {
        if app.mode != AppMode::Restoring {
            return None;
        }
        Some((self.config, ()))
    }

    fn run(config: Self::Input) -> Self::Output {
        let path = state::docs_path()?;
        Backup::google_drive()?.prepare_restore((&config.backup_folder, &config.backup_file), &path)
    }

    fn finish(
        _state: Self::State,
        app: &mut NotepadApp,
        ctx: &egui::Context,
        result: Result<Self::Output, TaskError>,
    ) {
        if app.mode != AppMode::Restoring {
            return;
        }
        match result {
            Ok(Ok(prepared)) => {
                let notes = app.all_notes_resources();
                app.spawn(ctx, ApplyRestoreTask::new(prepared, notes));
            }
            Ok(Err(error)) => {
                app.mode = AppMode::Normal;
                app.show_error(format!("Could not download or prepare the backup. {error}"));
            }
            Err(error) => {
                app.mode = AppMode::Normal;
                let error = AppError::from(error);
                app.show_error(format!("Could not download or prepare the backup. {error}"));
            }
        }
    }
}

struct ApplyRestoreTask {
    prepared: PreparedRestore,
    resources: Vec<AppResource>,
}

impl ApplyRestoreTask {
    fn new(prepared: PreparedRestore, resources: Vec<AppResource>) -> Self {
        Self {
            prepared,
            resources,
        }
    }
}

enum ApplyRestoreOutput {
    SaveFailed(SavedNotes, AppError),
    Published(SavedNotes, Result<Vec<Tab>, AppError>),
}

impl BackgroundTask<NotepadApp> for ApplyRestoreTask {
    type Input = (Tabs, PreparedRestore);
    type State = ();
    type Output = ApplyRestoreOutput;

    fn name(&self) -> &'static str {
        "notepad-restore-apply"
    }

    fn status(&self) -> &'static str {
        "Applying restored notes…"
    }

    fn important(&self) -> bool {
        true
    }

    fn resources(&self) -> Vec<AppResource> {
        self.resources.clone()
    }

    fn prepare(
        self,
        app: &mut NotepadApp,
        _ctx: &egui::Context,
    ) -> Option<(Self::Input, Self::State)> {
        if app.mode != AppMode::Restoring {
            return None;
        }
        Some(((app.state.tabs.clone(), self.prepared), ()))
    }

    fn run((tabs, prepared): Self::Input) -> Self::Output {
        let (saved, result) = tabs.save();
        if let Err(error) = result {
            return ApplyRestoreOutput::SaveFailed(saved, error);
        }

        ApplyRestoreOutput::Published(
            saved,
            prepared.publish(|paths| paths.iter().map(|path| Tab::load(0, path)).collect()),
        )
    }

    fn finish(
        _state: Self::State,
        app: &mut NotepadApp,
        _ctx: &egui::Context,
        result: Result<Self::Output, TaskError>,
    ) {
        match result {
            Ok(ApplyRestoreOutput::SaveFailed(saved, error)) => {
                if app.mode == AppMode::Restoring {
                    app.mode = AppMode::Normal;
                }
                app.state.tabs.record_saved(saved);
                app.fail(format!("Could not save all notes locally. {error}"), true);
            }
            Ok(ApplyRestoreOutput::Published(saved, result)) => {
                app.state.tabs.record_saved(saved);
                app.state.tabs.saved();
                match result {
                    Ok(tabs) => {
                        if app.mode == AppMode::Restoring {
                            app.mode = AppMode::Normal;
                        }
                        app.state.tabs.merge_restored(tabs);
                        app.state.config.last_backup = None;
                        let _ = app.state.config.save();
                        app.editors.clear();
                        app.ensure_active_tab();
                        app.set_notice("Backup restored");
                    }
                    Err(error) => {
                        if matches!(error, AppError::RestoreRollbackFailed { .. }) {
                            app.mode = AppMode::RecoveryRequired;
                        } else {
                            app.mode = AppMode::Normal;
                        }
                        if app.has_exit_confirm() {
                            app.confirm_dialog = None;
                        }
                        app.show_error(format!("Could not restore the backup. {error}"));
                    }
                }
            }
            Err(error) => {
                if app.mode == AppMode::Restoring {
                    app.mode = AppMode::Normal;
                }
                let error = AppError::from(error);
                app.fail(format!("Could not apply the restored backup. {error}"), true);
            }
        }
    }
}
