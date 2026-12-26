mod backup;
mod lock_tab;
mod restore;
mod save;
mod unlock_tab;

use eframe::egui;

use crate::error::AppError;
use crate::state::config::Config;
use crate::tasks::{spawn_task, BackgroundTask};
use crate::windows::dialogs::{ConfirmDialog, ConfirmKind};

use super::NotepadApp;

pub(super) use backup::BackupTask;
pub(super) use lock_tab::LockTabTask;
pub(super) use restore::RestoreBackupTask;
pub(super) use save::SaveNotesTask;
pub(super) use unlock_tab::UnlockTabTask;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum AppResource {
    Tab(u64),
    NotesDir,
    RemoteBackup,
}

impl NotepadApp {
    pub(super) fn spawn(&mut self, ctx: &egui::Context, task: impl BackgroundTask<Self>) {
        spawn_task(self, ctx, task);
    }

    pub(super) fn all_notes_resources(&self) -> Vec<AppResource> {
        let mut resources = vec![AppResource::NotesDir];
        resources.extend(self.state.tabs.keys().into_iter().map(AppResource::Tab));
        resources
    }

    pub(super) fn backup_resources(&self) -> Vec<AppResource> {
        let mut resources = self.all_notes_resources();
        resources.push(AppResource::RemoteBackup);
        resources
    }

    pub(super) fn editing_blocked(&self) -> bool {
        self.exit_planned || self.state.tabs.is_restoring()
    }

    pub(super) fn notes_dir_busy(&self) -> bool {
        !self.state.tabs.is_idle() || self.tasks.is_resource_busy(&AppResource::NotesDir)
    }

    pub(super) fn is_tab_busy(&self, key: u64) -> bool {
        self.state.tabs.try_get(key).is_some_and(|tab| tab.is_busy())
            || self.tasks.has_pending_exact(&[AppResource::Tab(key)])
    }

    pub(super) fn has_exit_confirm(&self) -> bool {
        matches!(
            self.confirm_dialog,
            Some(ConfirmDialog {
                kind: ConfirmKind::Exit { .. },
                ..
            })
        )
    }

    pub(super) fn can_exit_now(&self) -> bool {
        self.exit_planned && !self.tasks.has_important() && !self.has_exit_confirm()
    }

    pub(super) fn try_finish_exit(&self, ctx: &egui::Context) {
        if self.can_exit_now() {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }

    pub(super) fn request_save(&mut self, ctx: &egui::Context) {
        if !self.editing_blocked() {
            self.restore_rollback_failed = false;
            let notes = self.all_notes_resources();
            self.spawn(ctx, SaveNotesTask::auto(notes));
            if self.state.config.auto_backup {
                let backup = self.backup_resources();
                self.spawn(ctx, BackupTask::auto(backup));
            }
        }
    }

    pub(super) fn request_backup(&mut self, ctx: &egui::Context, config: Config) {
        if !self.exit_planned {
            self.restore_rollback_failed = false;
            let notes = self.all_notes_resources();
            let backup = self.backup_resources();
            self.spawn(ctx, SaveNotesTask::manual(notes));
            self.spawn(ctx, BackupTask::custom(config, backup));
        }
    }

    pub(super) fn request_restore(&mut self, ctx: &egui::Context, config: Config) {
        if !self.exit_planned {
            let backup = self.backup_resources();
            self.spawn(ctx, RestoreBackupTask::new(config, backup));
        }
    }

    pub(super) fn request_exit(&mut self, ctx: &egui::Context) {
        if self.exit_planned {
            return;
        }

        self.exit_planned = true;
        self.restore_rollback_failed = false;
        self.modal = None;
        self.confirm_dialog = None;
        self.info_messages.clear();

        let notes = self.all_notes_resources();
        self.spawn(ctx, SaveNotesTask::auto(notes));
        if self.state.config.auto_backup {
            let backup = self.backup_resources();
            self.spawn(ctx, BackupTask::auto(backup));
        }
    }

    pub(super) fn request_local_save_for_exit(&mut self, ctx: &egui::Context) {
        self.restore_rollback_failed = false;
        let notes = self.all_notes_resources();
        self.spawn(ctx, SaveNotesTask::manual(notes));
    }

    fn fail(&mut self, message: String, saving: bool) {
        if !self.exit_planned {
            self.show_error(message);
            return;
        }

        if !saving
            && matches!(
                self.confirm_dialog,
                Some(ConfirmDialog {
                    kind: ConfirmKind::Exit { save_failed: true },
                    ..
                })
            )
        {
            return;
        }

        let action_label = if saving {
            "Exit without saving"
        } else {
            "Save locally and exit"
        };
        self.confirm_dialog = Some(ConfirmDialog {
            title: "Exit Notepad",
            message,
            action_label,
            destructive: saving,
            kind: ConfirmKind::Exit {
                save_failed: saving,
            },
        });
    }

    fn backup_failed(&mut self, error: AppError) {
        let message = if self.exit_planned {
            format!("Google Drive backup failed. {error}")
        } else {
            format!("The requested notes were saved locally. Google Drive backup failed. {error}")
        };
        self.fail(message, false);
    }
}
