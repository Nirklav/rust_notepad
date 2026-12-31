use eframe::egui;

use crate::app::NotepadApp;
use crate::backups::BackupArchive;
use crate::error::AppError;
use crate::hash::Fingerprint;
use crate::state::{
    self,
    config::Config,
    tabs::{SavedNotes, Tabs, TabsRevision},
};
use crate::tasks::{BackgroundTask, ResourceAccess, TaskError};

use super::{backup::UploadBackupTask, AppResource};

const SAVE_AUTO_KEY: &str = "save-auto";

enum BackupAfter {
    None,
    Auto,
    Custom(Config),
}

pub(super) struct SaveNotesTask {
    dedup_key: Option<&'static str>,
    backup_after: BackupAfter,
    user_initiated: bool,
}

impl SaveNotesTask {
    pub(super) fn auto() -> Self {
        Self {
            dedup_key: Some(SAVE_AUTO_KEY),
            backup_after: BackupAfter::Auto,
            user_initiated: true,
        }
    }

    pub(super) fn auto_for_exit() -> Self {
        Self {
            dedup_key: Some(SAVE_AUTO_KEY),
            backup_after: BackupAfter::Auto,
            user_initiated: false,
        }
    }

    pub(super) fn manual() -> Self {
        Self {
            dedup_key: None,
            backup_after: BackupAfter::None,
            user_initiated: true,
        }
    }

    pub(super) fn manual_with_backup(config: Config) -> Self {
        Self {
            dedup_key: None,
            backup_after: BackupAfter::Custom(config),
            user_initiated: true,
        }
    }
}

pub(super) struct PackRequest {
    config: Config,
    skip_if: Option<String>,
    is_auto: bool,
}

pub(super) enum PackedBackup {
    Ready {
        config: Config,
        archive: BackupArchive,
        fingerprint: Fingerprint,
        is_auto: bool,
    },
    Failed(AppError),
}

pub(super) enum SaveOutput {
    Saved {
        saved: SavedNotes,
        packed: Option<PackedBackup>,
    },
    Failed(SavedNotes, AppError),
}

impl BackgroundTask<NotepadApp> for SaveNotesTask {
    type Input = (Tabs, Option<PackRequest>);
    type State = TabsRevision;
    type Output = SaveOutput;

    fn name(&self) -> &'static str {
        "notepad-save"
    }

    fn status(&self) -> &'static str {
        "Saving notes…"
    }

    fn important(&self) -> bool {
        true
    }

    fn resources(&self) -> Vec<ResourceAccess<AppResource>> {
        vec![ResourceAccess::Exclusive(AppResource::Tabs)]
    }

    fn dedup_key(&self) -> Option<&'static str> {
        self.dedup_key
    }

    fn prepare(
        self,
        app: &mut NotepadApp,
        _ctx: &egui::Context,
    ) -> Option<(Self::Input, Self::State)> {
        if !app
            .lifecycle
            .allows_save_prepare(app.has_exit_confirm(), self.user_initiated)
        {
            return None;
        }
        let pack = match self.backup_after {
            BackupAfter::None => None,
            BackupAfter::Auto => app.state.config.auto_backup.then(|| {
                let config = app.state.config.clone();
                let skip_if = config
                    .last_backup
                    .as_ref()
                    .filter(|stamp| stamp.matches_target(&config))
                    .map(|stamp| stamp.fingerprint.clone());
                PackRequest {
                    config,
                    skip_if,
                    is_auto: true,
                }
            }),
            BackupAfter::Custom(config) => Some(PackRequest {
                config,
                skip_if: None,
                is_auto: false,
            }),
        };
        let revision = app.state.tabs.revision();
        Some(((app.state.tabs.clone(), pack), revision))
    }

    fn run((tabs, pack): Self::Input) -> Self::Output {
        let (saved, result) = tabs.save();
        if let Err(error) = result {
            return SaveOutput::Failed(saved, error);
        }

        let packed = pack.and_then(|req| {
            let result = (|| {
                let folder = state::docs_path()?;
                BackupArchive::create_if_changed(&folder, req.skip_if.as_deref())
            })();
            match result {
                Ok(Some((archive, fingerprint))) => Some(PackedBackup::Ready {
                    config: req.config,
                    archive,
                    fingerprint,
                    is_auto: req.is_auto,
                }),
                Ok(None) => None,
                Err(error) => Some(PackedBackup::Failed(error)),
            }
        });

        SaveOutput::Saved { saved, packed }
    }

    fn finish(
        saved_rev: Self::State,
        app: &mut NotepadApp,
        ctx: &egui::Context,
        result: Result<Self::Output, TaskError>,
    ) {
        match result {
            Ok(SaveOutput::Saved { saved, packed }) => {
                app.lifecycle.acknowledge_recovery();
                app.state.tabs.apply_saved(saved);
                let saved_notice = if app.state.tabs.revision() == saved_rev {
                    "All notes saved"
                } else {
                    "Saved earlier snapshot (unsaved edits remain)"
                };
                match packed {
                    Some(PackedBackup::Ready {
                        config,
                        archive,
                        fingerprint,
                        is_auto,
                    }) if app.lifecycle.allows_upload_prepare(app.has_exit_confirm()) => {
                        app.spawn(
                            ctx,
                            UploadBackupTask::new(config, archive, fingerprint, saved_rev, is_auto),
                        );
                    }
                    Some(PackedBackup::Failed(error))
                        if app.lifecycle.allows_upload_prepare(app.has_exit_confirm()) =>
                    {
                        app.backup_failed(error);
                    }
                    Some(PackedBackup::Ready { .. })
                    | Some(PackedBackup::Failed(_))
                    | None => {
                        app.set_notice(saved_notice);
                    }
                }
            }
            Ok(SaveOutput::Failed(saved, error)) => {
                app.state.tabs.apply_saved(saved);
                app.fail(format!("Could not save all notes locally. {error}"), true);
            }
            Err(error) => {
                let error = AppError::from(error);
                app.fail(format!("Could not save all notes locally. {error}"), true);
            }
        }
    }
}
