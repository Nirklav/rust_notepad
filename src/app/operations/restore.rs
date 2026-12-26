use eframe::egui;

use crate::app::NotepadApp;
use crate::backups::Backup;
use crate::error::AppError;
use crate::state::{
    self,
    config::Config,
    tab::Tab,
    tabs::{SavedNotes, Tabs, TabsActivity},
};
use crate::tasks::{BackgroundTask, ProgressReporter, TaskError};

use super::AppResource;

pub(in crate::app) struct RestoreBackupTask {
    config: Config,
    resources: Vec<AppResource>,
}

impl RestoreBackupTask {
    pub(in crate::app) fn new(config: Config, resources: Vec<AppResource>) -> Self {
        Self { config, resources }
    }
}

pub(in crate::app) enum RestoreOutput {
    DownloadFailed(AppError),
    SaveFailed(SavedNotes, AppError),
    Published(SavedNotes, Result<Vec<Tab>, AppError>),
}

impl BackgroundTask<NotepadApp> for RestoreBackupTask {
    type Input = (Tabs, Config);
    type State = ();
    type Progress = ();
    type Output = RestoreOutput;

    fn name(&self) -> &'static str {
        "notepad-restore"
    }

    fn status(&self) -> &'static str {
        "Restoring backup from Google Drive…"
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
        if app.exit_planned {
            return None;
        }
        app.state.tabs.set_activity(TabsActivity::Restoring);
        Some(((app.state.tabs.clone(), self.config), ()))
    }

    fn run(
        (tabs, config): Self::Input,
        _progress: &ProgressReporter<Self::Progress>,
    ) -> Self::Output {
        let restore = (|| {
            let path = state::docs_path()?;
            Backup::google_drive()?
                .prepare_restore((&config.backup_folder, &config.backup_file), &path)
        })();
        let restore = match restore {
            Ok(restore) => restore,
            Err(error) => return RestoreOutput::DownloadFailed(error),
        };

        let (saved, result) = tabs.save();
        if let Err(error) = result {
            return RestoreOutput::SaveFailed(saved, error);
        }

        RestoreOutput::Published(
            saved,
            restore.publish(|paths| paths.iter().map(|path| Tab::load(0, path)).collect()),
        )
    }

    fn finish(
        _state: Self::State,
        app: &mut NotepadApp,
        _ctx: &egui::Context,
        result: Result<Self::Output, TaskError>,
    ) {
        app.state.tabs.set_activity(TabsActivity::Idle);
        match result {
            Ok(RestoreOutput::DownloadFailed(error)) => {
                if !app.exit_planned {
                    app.show_error(format!(
                        "Could not download or prepare the backup. {error}"
                    ));
                }
            }
            Ok(RestoreOutput::SaveFailed(saved, error)) => {
                app.last_save_failed = true;
                app.state.tabs.record_saved(saved);
                app.fail(format!("Could not save all notes locally. {error}"), true);
            }
            Ok(RestoreOutput::Published(saved, result)) => {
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
                        app.exit_planned = false;
                        if matches!(error, AppError::RestoreRollbackFailed { .. }) {
                            app.restore_rollback_failed = true;
                        }
                        if app.has_exit_confirm() {
                            app.confirm_dialog = None;
                        }
                        app.show_error(format!("Could not restore the backup. {error}"));
                    }
                }
            }
            Err(error) => {
                app.last_save_failed = true;
                let error = AppError::from(error);
                app.fail(format!("Could not apply the restored backup. {error}"), true);
            }
        }
    }
}
