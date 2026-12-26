use eframe::egui;

use crate::app::NotepadApp;
use crate::backups::BackupArchive;
use crate::error::AppError;
use crate::state::{
    config::Config,
    tabs::{SavedNotes, Tabs},
};
use crate::tasks::{BackgroundTask, ProgressReporter, TaskError};

use super::{upload_backup::UploadBackupTask, Exit};

enum SaveBackup {
    Auto,
    CurrentConfig,
    LocalOnly,
    Custom(Config),
}

pub(in crate::app) struct SaveNotesTask {
    backup: SaveBackup,
    for_exit: bool,
}

impl SaveNotesTask {
    pub(in crate::app) fn auto() -> Self {
        Self {
            backup: SaveBackup::Auto,
            for_exit: false,
        }
    }

    pub(in crate::app) fn with_backup(config: Config) -> Self {
        Self {
            backup: SaveBackup::Custom(config),
            for_exit: false,
        }
    }

    pub(super) fn for_exit(backup: bool) -> Self {
        Self {
            backup: if backup {
                SaveBackup::CurrentConfig
            } else {
                SaveBackup::LocalOnly
            },
            for_exit: true,
        }
    }
}

pub(in crate::app) enum SaveOutput {
    Saved(SavedNotes, Option<(Config, Result<BackupArchive, AppError>)>),
    Failed(SavedNotes, AppError),
}

impl BackgroundTask<NotepadApp> for SaveNotesTask {
    type Input = (Tabs, Option<Config>);
    type State = Option<Tabs>;
    type Progress = ();
    type Output = SaveOutput;

    fn name(&self) -> &'static str {
        "notepad-save"
    }

    fn prepare(self, app: &mut NotepadApp, _ctx: &egui::Context) -> Option<(Self::Input, Self::State)> {
        if self.for_exit {
            if !app.state.operation_status.is_empty() || app.tasks.has_active() {
                return None;
            }
            app.exit = Some(Exit::Saving);
            app.queued_save = false;
            app.state.editing_blocked = true;
        } else if !app.can_start_operation() || app.state.tabs.disk_busy() {
            return None;
        }

        let config = match self.backup {
            SaveBackup::Auto => app.state.config.auto_backup.then(|| app.state.config.clone()),
            SaveBackup::CurrentConfig => Some(app.state.config.clone()),
            SaveBackup::LocalOnly => None,
            SaveBackup::Custom(config) => Some(config),
        };
        let tabs = app.state.tabs.clone();
        let backup = config.is_some();
        let snapshot = backup.then(|| tabs.clone());
        app.state.operation_status = if backup {
            "Saving notes and preparing backup…"
        } else {
            "Saving notes…"
        };
        app.state.tabs.set_disk_busy(true);
        Some(((tabs, config), snapshot))
    }

    fn run(
        (tabs, config): Self::Input,
        _progress: &ProgressReporter<Self::Progress>,
    ) -> Self::Output {
        let (saved, result) = tabs.save();
        match result {
            Ok(()) => SaveOutput::Saved(
                saved,
                config.map(|config| (config, BackupArchive::create())),
            ),
            Err(error) => SaveOutput::Failed(saved, error),
        }
    }

    fn finish(
        snapshot: Self::State,
        app: &mut NotepadApp,
        ctx: &egui::Context,
        result: Result<Self::Output, TaskError>,
    ) {
        app.clear_operation_flags();
        match result {
            Ok(SaveOutput::Saved(saved, backup)) => {
                app.state.tabs.record_saved(saved);
                app.state.tabs.saved();
                if let Some((config, archive)) = backup {
                    match archive {
                        Ok(archive) => {
                            if app.spawn(ctx, UploadBackupTask::new(config, archive, snapshot)) {
                                return;
                            }
                        }
                        Err(error) => app.backup_failed(error),
                    }
                } else {
                    app.set_notice("All notes saved");
                }
            }
            Ok(SaveOutput::Failed(saved, error)) => {
                app.state.tabs.record_saved(saved);
                app.fail(format!("Could not save all notes locally. {error}"), true);
            }
            Err(error) => {
                let error = AppError::from(error);
                app.fail(format!("Could not save all notes locally. {error}"), true);
            }
        }
        app.complete_operation(ctx, false);
    }
}
