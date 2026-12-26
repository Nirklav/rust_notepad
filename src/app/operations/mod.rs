mod discard_restore;
mod lock_tab;
mod publish_restore;
mod save;
mod stage_restore;
mod unlock_tab;
mod upload_backup;

use eframe::egui;

use crate::error::AppError;
use crate::tasks::{spawn_task, BackgroundTask};
use crate::windows::dialogs::{ConfirmDialog, ConfirmKind};

use super::NotepadApp;

pub(super) use lock_tab::LockTabTask;
pub(super) use save::SaveNotesTask;
pub(super) use stage_restore::StageRestoreTask;
pub(super) use unlock_tab::UnlockTabTask;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Exit {
    Waiting,
    Saving,
    Confirming { save_failed: bool },
    Approved,
}

impl NotepadApp {
    pub(super) fn spawn(&mut self, ctx: &egui::Context, task: impl BackgroundTask<Self>) -> bool {
        spawn_task(self, ctx, task)
    }

    pub(super) fn can_start_operation(&self) -> bool {
        self.state.operation_status.is_empty() && !self.tasks.has_active() && self.exit.is_none()
    }

    fn clear_operation_flags(&mut self) {
        self.state.operation_status = "";
        self.state.tabs.set_disk_busy(false);
    }

    fn complete_operation(&mut self, ctx: &egui::Context, backup_current: bool) {
        match self.exit {
            Some(Exit::Saving) => self.approve_exit(ctx),
            Some(Exit::Waiting) if backup_current => self.approve_exit(ctx),
            Some(Exit::Waiting) => self.save_for_exit(ctx, self.state.config.auto_backup),
            Some(Exit::Confirming { .. } | Exit::Approved) => (),
            None => {
                self.state.editing_blocked = false;
                if std::mem::take(&mut self.queued_save) {
                    self.spawn(ctx, SaveNotesTask::auto());
                }
            }
        }
    }

    pub(super) fn request_save(&mut self, ctx: &egui::Context) {
        if self.exit.is_none() {
            if self.can_start_operation() {
                self.spawn(ctx, SaveNotesTask::auto());
            } else {
                self.queued_save = true;
                self.state.operation_status = "Operation in progress. Save queued…";
            }
        }
    }

    pub(super) fn request_exit(&mut self, ctx: &egui::Context) {
        if self.exit.is_some() {
            return;
        }

        if self.can_start_operation() {
            self.save_for_exit(ctx, self.state.config.auto_backup);
        } else {
            self.exit = Some(Exit::Waiting);
            self.state.operation_status = "Finishing the current operation before exit…";
        }
    }

    pub(super) fn save_for_exit(&mut self, ctx: &egui::Context, backup: bool) {
        self.spawn(ctx, SaveNotesTask::for_exit(backup));
    }

    pub(super) fn approve_exit(&mut self, ctx: &egui::Context) {
        self.exit = Some(Exit::Approved);
        self.state.editing_blocked = true;
        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    }

    fn fail(&mut self, message: String, saving: bool) {
        if self.exit.take().is_none() {
            self.show_error(message);
            return;
        }

        self.queued_save = false;
        self.state.editing_blocked = true;
        let action_label = if saving {
            "Exit without saving"
        } else {
            "Save locally and exit"
        };
        self.exit = Some(Exit::Confirming {
            save_failed: saving,
        });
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
        self.fail(
            format!("The requested notes were saved locally. Google Drive backup failed. {error}"),
            false,
        );
    }
}
