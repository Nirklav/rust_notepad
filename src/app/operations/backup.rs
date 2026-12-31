use eframe::egui;

use crate::app::NotepadApp;
use crate::backups::{Backup, BackupArchive};
use crate::error::AppError;
use crate::hash::Fingerprint;
use crate::state::{
    config::{self, BackupStamp, Config},
    tabs::TabsRevision,
};
use crate::tasks::{BackgroundTask, ResourceAccess, TaskError};

use super::AppResource;

const BACKUP_UPLOAD_AUTO_KEY: &str = "backup-upload-auto";

pub(super) struct UploadBackupTask {
    config: Config,
    archive: BackupArchive,
    fingerprint: Fingerprint,
    saved_rev: TabsRevision,
    dedup_key: Option<&'static str>,
}

impl UploadBackupTask {
    pub(super) fn new(
        config: Config,
        archive: BackupArchive,
        fingerprint: Fingerprint,
        saved_rev: TabsRevision,
        is_auto: bool,
    ) -> Self {
        Self {
            config,
            archive,
            fingerprint,
            saved_rev,
            dedup_key: is_auto.then_some(BACKUP_UPLOAD_AUTO_KEY),
        }
    }
}

pub(super) struct UploadState {
    folder: String,
    file: String,
    fingerprint: Fingerprint,
    saved_rev: TabsRevision,
}

impl BackgroundTask<NotepadApp> for UploadBackupTask {
    type Input = (Config, BackupArchive);
    type State = UploadState;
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

    fn resources(&self) -> Vec<ResourceAccess<AppResource>> {
        vec![ResourceAccess::Exclusive(AppResource::RemoteBackup)]
    }

    fn dedup_key(&self) -> Option<&'static str> {
        self.dedup_key
    }

    fn prepare(
        self,
        app: &mut NotepadApp,
        _ctx: &egui::Context,
    ) -> Option<(Self::Input, Self::State)> {
        if !app.lifecycle.allows_upload_prepare(app.has_exit_confirm()) {
            return None;
        }
        if self.dedup_key.is_some() {
            let expected = config::encode_fingerprint(self.fingerprint);
            if app.state.config.last_backup.as_ref().is_some_and(|stamp| {
                stamp.matches_target(&self.config) && stamp.fingerprint == expected
            }) {
                if app.state.tabs.revision() == self.saved_rev {
                    app.set_notice("All notes saved");
                } else {
                    app.set_notice("Saved earlier snapshot (unsaved edits remain)");
                }
                return None;
            }
        }
        let state = UploadState {
            folder: self.config.backup_folder.clone(),
            file: self.config.backup_file.clone(),
            fingerprint: self.fingerprint,
            saved_rev: self.saved_rev,
        };
        Some(((self.config, self.archive), state))
    }

    fn run((config, archive): Self::Input) -> Self::Output {
        Backup::google_drive()?.backup((&config.backup_folder, &config.backup_file), &archive)
    }

    fn finish(
        state: Self::State,
        app: &mut NotepadApp,
        _ctx: &egui::Context,
        result: Result<Self::Output, TaskError>,
    ) {
        match result {
            Ok(Ok(())) => {
                let stamp = BackupStamp::new(state.folder, state.file, state.fingerprint);
                if stamp.matches_target(&app.state.config) {
                    app.state.config.last_backup = Some(stamp);
                    let _ = app.state.config.save();
                }
                if app.state.tabs.revision() == state.saved_rev {
                    app.set_notice("Backup uploaded to Google Drive");
                } else {
                    app.set_notice("Backup uploaded (unsaved edits remain)");
                }
            }
            Ok(Err(error)) => app.backup_failed(error),
            Err(error) => app.backup_failed(error.into()),
        }
    }
}
