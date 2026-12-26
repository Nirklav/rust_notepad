use eframe::egui;

use crate::app::NotepadApp;
use crate::backups::{Backup, BackupArchive};
use crate::error::AppError;
use crate::state::{config::Config, tabs::TabsActivity};
use crate::tasks::{BackgroundTask, ProgressReporter, TaskError};

use super::AppResource;

const BACKUP_AUTO_KEY: &str = "backup-auto";

pub(in crate::app) struct BackupTask {
    config: Option<Config>,
    resources: Vec<AppResource>,
    dedup_key: Option<&'static str>,
}

impl BackupTask {
    pub(in crate::app) fn auto(resources: Vec<AppResource>) -> Self {
        Self {
            config: None,
            resources,
            dedup_key: Some(BACKUP_AUTO_KEY),
        }
    }

    pub(in crate::app) fn custom(config: Config, resources: Vec<AppResource>) -> Self {
        Self {
            config: Some(config),
            resources,
            dedup_key: None,
        }
    }
}

impl BackgroundTask<NotepadApp> for BackupTask {
    type Input = Config;
    type State = ();
    type Progress = ();
    type Output = Result<(), AppError>;

    fn name(&self) -> &'static str {
        "notepad-backup-upload"
    }

    fn status(&self) -> &'static str {
        "Backing up to Google Drive…"
    }

    fn important(&self) -> bool {
        true
    }

    fn resources(&self) -> Vec<AppResource> {
        self.resources.clone()
    }

    fn dedup_key(&self) -> Option<&'static str> {
        self.dedup_key
    }

    fn prepare(
        self,
        app: &mut NotepadApp,
        _ctx: &egui::Context,
    ) -> Option<(Self::Input, Self::State)> {
        if app.last_save_failed || app.has_exit_confirm() || app.restore_rollback_failed {
            return None;
        }
        let config = self
            .config
            .or_else(|| app.state.config.auto_backup.then(|| app.state.config.clone()))?;
        app.state.tabs.set_activity(TabsActivity::Saving);
        Some((config, ()))
    }

    fn run(config: Self::Input, _progress: &ProgressReporter<Self::Progress>) -> Self::Output {
        let archive = BackupArchive::create()?;
        Backup::google_drive()?.backup((&config.backup_folder, &config.backup_file), &archive)
    }

    fn finish(
        _state: Self::State,
        app: &mut NotepadApp,
        _ctx: &egui::Context,
        result: Result<Self::Output, TaskError>,
    ) {
        app.state.tabs.set_activity(TabsActivity::Idle);
        match result {
            Ok(Ok(())) => app.set_notice("Backup uploaded to Google Drive"),
            Ok(Err(error)) => app.backup_failed(error),
            Err(error) => app.backup_failed(error.into()),
        }
    }
}
