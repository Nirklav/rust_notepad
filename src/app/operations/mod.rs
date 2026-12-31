mod backup;
mod create_tab;
mod lock_tab;
mod remove_tab;
mod restore;
mod save;
mod unlock_tab;

use eframe::egui;
use zeroize::Zeroizing;

use crate::error::AppError;
use crate::state::config::Config;
use crate::tasks::{spawn_task, BackgroundTask};
use crate::windows::dialogs::{ConfirmDialog, ConfirmKind};

use super::{lifecycle::ExitTransition, NotepadApp};

use create_tab::CreateTabTask;
use lock_tab::LockTabTask;
use remove_tab::RemoveTabTask;
use restore::DownloadBackupTask;
use save::SaveNotesTask;
use unlock_tab::UnlockTabTask;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum AppResource {
    Tab(u64),
    Tabs,
    RemoteBackup,
}

impl NotepadApp {
    fn spawn(&mut self, ctx: &egui::Context, task: impl BackgroundTask<Self>) {
        spawn_task(self, ctx, task);
    }

    pub(super) fn is_exiting(&self) -> bool {
        self.lifecycle.is_exiting()
    }

    pub(super) fn editing_blocked(&self) -> bool {
        self.lifecycle.editing_blocked()
    }

    pub(super) fn tabs_busy(&self) -> bool {
        self.tasks.is_resource_busy(&AppResource::Tabs)
    }

    pub(super) fn tabs_exclusive(&self) -> bool {
        self.tasks.is_resource_exclusive(&AppResource::Tabs)
    }

    pub(super) fn is_tab_busy(&self, key: u64) -> bool {
        self.tasks.is_resource_busy(&AppResource::Tab(key))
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
        self.lifecycle
            .can_exit_now(self.tasks.has_important(), self.has_exit_confirm())
    }

    pub(super) fn try_finish_exit(&self, ctx: &egui::Context) {
        if self.can_exit_now() {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }

    pub(super) fn request_create_tab(
        &mut self,
        ctx: &egui::Context,
        name: String,
        password: Option<Zeroizing<String>>,
        modal_seq: u64,
    ) {
        if !self.editing_blocked() {
            self.spawn(ctx, CreateTabTask::new(name, password, modal_seq));
        }
    }

    pub(super) fn request_delete_tab(&mut self, ctx: &egui::Context, key: u64) {
        if !self.editing_blocked() {
            self.spawn(ctx, RemoveTabTask::new(key));
        }
    }

    pub(super) fn request_lock_tab(&mut self, ctx: &egui::Context, key: u64) {
        if !self.editing_blocked() {
            self.spawn(ctx, LockTabTask::new(key));
        }
    }

    pub(super) fn request_unlock_tab(&mut self, ctx: &egui::Context, key: u64) {
        if !self.editing_blocked() {
            self.spawn(ctx, UnlockTabTask::new(key));
        }
    }

    pub(super) fn request_save(&mut self, ctx: &egui::Context) {
        if !self.editing_blocked() {
            self.spawn(ctx, SaveNotesTask::auto());
        }
    }

    pub(super) fn request_backup(&mut self, ctx: &egui::Context, config: Config) {
        if !self.editing_blocked() {
            self.spawn(ctx, SaveNotesTask::manual_with_backup(config));
        }
    }

    pub(super) fn request_restore(&mut self, ctx: &egui::Context, config: Config) {
        if self.lifecycle.begin_restore() {
            self.spawn(ctx, DownloadBackupTask::new(config));
        }
    }

    pub(super) fn request_exit(&mut self, ctx: &egui::Context) {
        match self.lifecycle.request_exit() {
            ExitTransition::AlreadyExiting => (),
            ExitTransition::ConfirmRecoveryExit => {
                self.modal = None;
                self.confirm_dialog = Some(ConfirmDialog {
                    title: "Exit Notepad",
                    message: "A previous backup restore failed to roll back cleanly. Exiting without saving preserves the recovery folder so you can restore your notes manually.".to_owned(),
                    action_label: "Exit without saving",
                    destructive: true,
                    kind: ConfirmKind::Exit { save_failed: true },
                });
            }
            ExitTransition::StartAutoSaveExit => {
                self.modal = None;
                self.confirm_dialog = None;
                self.info_messages.clear();

                self.spawn(ctx, SaveNotesTask::auto_for_exit());
            }
        }
    }

    pub(super) fn request_local_save_for_exit(&mut self, ctx: &egui::Context) {
        self.lifecycle.confirm_local_exit();
        self.spawn(ctx, SaveNotesTask::manual());
    }

    fn fail(&mut self, message: String, saving: bool) {
        if self.lifecycle.is_force_exiting() {
            return;
        }
        if !self.is_exiting() {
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
        let message = if self.is_exiting() {
            format!("Google Drive backup failed. {error}")
        } else {
            format!("The requested notes were saved locally. Google Drive backup failed. {error}")
        };
        self.fail(message, false);
    }
}
