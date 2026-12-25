use eframe::egui;

use crate::windows::{
    about_window,
    backup_window::BackupAction,
    dialogs::{self, ConfirmDialog, ConfirmKind, ConfirmResponse},
    new_file_window::NewFileAction,
};

use super::{Exit, NotepadApp};

impl NotepadApp {
    pub(super) fn request_remove_tab(&mut self, key: u64) {
        let Some(tab) = self.state.tabs.try_get(key) else {
            return;
        };
        let tab_name = tab.name.clone();
        self.confirm_dialog = Some(ConfirmDialog {
            title: "Delete note",
            message: format!("Delete \"{tab_name}\"? This removes the note file."),
            action_label: "Delete",
            destructive: true,
            kind: ConfirmKind::RemoveTab(key),
        });
    }

    pub(super) fn show_dialogs(&mut self, ctx: &egui::Context) {
        match self.new_file_window.show(ctx, &mut self.state) {
            NewFileAction::None => (),
            NewFileAction::CreateClear => match self.state.add_new_clear_tab() {
                Ok(id) => {
                    self.new_file_window.close(&mut self.state);
                    self.active_tab = Some(id);
                }
                Err(error) => self.new_file_window.set_error(error.to_string()),
            },
            NewFileAction::CreateProtected => match self.state.add_new_protected_tab() {
                Ok(id) => {
                    self.new_file_window.close(&mut self.state);
                    self.active_tab = Some(id);
                }
                Err(error) => self.new_file_window.set_error(error.to_string()),
            },
        }

        match self.backup_window.show(ctx, &self.state) {
            BackupAction::None => (),
            BackupAction::MakeBackup(config) => {
                if self.state.operation_status.is_empty() && self.exit.is_none() {
                    self.start_save_with_config(ctx, Some(config));
                }
            }
            BackupAction::RestoreBackup(config) => {
                if self.state.operation_status.is_empty() && self.exit.is_none() {
                    self.pending_restore = Some(config);
                    self.confirm_dialog = Some(ConfirmDialog {
                        title: "Restore backup",
                        message: "Restore notes from Google Drive? Matching local notes will be replaced with the backup versions.".to_owned(),
                        action_label: "Restore",
                        destructive: true,
                        kind: ConfirmKind::RestoreBackup,
                    });
                }
            }
            BackupAction::SaveConfig(config) => {
                self.state.config.auto_backup = config.auto_backup;
                self.state.config.backup_folder = config.backup_folder;
                self.state.config.backup_file = config.backup_file;
                if let Err(error) = self.state.config.save() {
                    self.show_error(format!("Cannot save configs: {error}"));
                } else {
                    self.set_notice("Backup settings saved");
                }
            }
        }

        about_window::show(ctx, &mut self.about_open);

        if !self.info_messages.is_empty() {
            dialogs::show_information(ctx, &mut self.info_messages);
        } else {
            match dialogs::show_confirm(ctx, &mut self.confirm_dialog) {
                ConfirmResponse::Pending => (),
                ConfirmResponse::Confirmed(ConfirmKind::RemoveTab(key)) => {
                    if !self.state.editing_blocked {
                        if let Err(error) = self.state.tabs.remove(key) {
                            self.show_error(error.to_string());
                        } else {
                            if self
                                .unlock_error
                                .as_ref()
                                .is_some_and(|(err_key, _)| *err_key == key)
                            {
                                self.unlock_error = None;
                            }
                            self.ensure_active_tab();
                        }
                    }
                }
                ConfirmResponse::Canceled(ConfirmKind::RemoveTab(_)) => (),
                ConfirmResponse::Confirmed(ConfirmKind::RestoreBackup) => {
                    if let Some(config) = self.pending_restore.take() {
                        if self.state.operation_status.is_empty() && self.exit.is_none() {
                            self.start_restore(ctx, config);
                        }
                    }
                }
                ConfirmResponse::Canceled(ConfirmKind::RestoreBackup) => {
                    self.pending_restore = None;
                }
                ConfirmResponse::Confirmed(ConfirmKind::Exit { save_failed }) => {
                    if matches!(self.exit, Some(Exit::Confirming { .. })) {
                        if save_failed {
                            self.approve_exit(ctx);
                        } else {
                            self.save_for_exit(ctx, false);
                        }
                    }
                }
                ConfirmResponse::Canceled(ConfirmKind::Exit { .. }) => {
                    if matches!(self.exit, Some(Exit::Confirming { .. })) {
                        self.exit = None;
                        self.state.editing_blocked = false;
                    }
                }
            }
        }
    }
}
