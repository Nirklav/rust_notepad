use eframe::egui;

use crate::app::{AppMode, NotepadApp};
use crate::backups::BackupArchive;
use crate::error::AppError;
use crate::hash::Fingerprint;
use crate::state::{
    self,
    config::Config,
    tabs::{SavedNotes, Tabs, TabsRevision},
};
use crate::tasks::{BackgroundTask, TaskError};

use super::{backup::UploadBackupTask, AppResource};

const SAVE_AUTO_KEY: &str = "save-auto";

enum BackupAfter {
    None,
    Auto,
    Custom(Config),
}

pub(in crate::app) struct SaveNotesTask {
    resources: Vec<AppResource>,
    dedup_key: Option<&'static str>,
    backup_after: BackupAfter,
}

impl SaveNotesTask {
    pub(in crate::app) fn auto(resources: Vec<AppResource>) -> Self {
        Self {
            resources,
            dedup_key: Some(SAVE_AUTO_KEY),
            backup_after: BackupAfter::Auto,
        }
    }

    pub(in crate::app) fn manual(resources: Vec<AppResource>) -> Self {
        Self {
            resources,
            dedup_key: None,
            backup_after: BackupAfter::None,
        }
    }

    pub(in crate::app) fn manual_with_backup(resources: Vec<AppResource>, config: Config) -> Self {
        Self {
            resources,
            dedup_key: None,
            backup_after: BackupAfter::Custom(config),
        }
    }
}

pub(in crate::app) struct PackRequest {
    config: Config,
    skip_if: Option<String>,
    is_auto: bool,
}

pub(in crate::app) enum PackedBackup {
    Ready {
        config: Config,
        archive: BackupArchive,
        fingerprint: Fingerprint,
        is_auto: bool,
    },
    Failed(AppError),
}

pub(in crate::app) enum SaveOutput {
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
        if app.has_exit_confirm() || app.mode == AppMode::RecoveryRequired {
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
                app.state.tabs.record_saved(saved);
                app.state.tabs.saved();
                match packed {
                    Some(PackedBackup::Ready {
                        config,
                        archive,
                        fingerprint,
                        is_auto,
                    }) => {
                        app.spawn(
                            ctx,
                            UploadBackupTask::new(config, archive, fingerprint, saved_rev, is_auto),
                        );
                    }
                    Some(PackedBackup::Failed(error)) => {
                        app.backup_failed(error);
                    }
                    None => {
                        if app.state.tabs.revision() == saved_rev {
                            app.set_notice("All notes saved");
                        } else {
                            app.set_notice("Saved earlier snapshot (unsaved edits remain)");
                        }
                    }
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
    }
}
