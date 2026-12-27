use eframe::egui;

use crate::windows::{
    about_window,
    backup_window::BackupAction,
    dialogs::{self, ConfirmDialog, ConfirmKind, ConfirmResponse},
    new_file_window::NewFileAction,
};

use super::{operations::AppResource, ModalWindow, NotepadApp};

impl NotepadApp {
    pub(super) fn confirm_remove_tab(&mut self, key: u64) {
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
        let editing_blocked = self.editing_blocked();
        let tabs_busy = self.tabs_busy();
        let statuses = self.tasks.statuses();
        let backup_busy = editing_blocked
            || tabs_busy
            || self.tasks.is_resource_busy(&AppResource::RemoteBackup);

        let has_overlay = !self.info_messages.is_empty() || self.confirm_dialog.is_some();

        if let Some(modal) = &mut self.modal {
            match modal {
                ModalWindow::NewFile(window) => {
                    match window.show(
                        ctx,
                        &self.state,
                        editing_blocked || tabs_busy,
                        has_overlay,
                    ) {
                        NewFileAction::None => (),
                        NewFileAction::Close => self.modal = None,
                        NewFileAction::Create { name, password } => {
                            if !(editing_blocked || tabs_busy) {
                                let modal_seq = window.open_seq();
                                window.set_creating(true);
                                self.request_create_tab(ctx, name, password, modal_seq);
                            }
                        }
                    }
                }
                ModalWindow::Backup(window) => {
                    match window.show(ctx, &statuses, backup_busy, has_overlay) {
                        BackupAction::None => (),
                        BackupAction::Close => self.modal = None,
                        BackupAction::MakeBackup(config) => {
                            if !backup_busy {
                                self.request_backup(ctx, config);
                            }
                        }
                        BackupAction::RestoreBackup(config) => {
                            if !backup_busy {
                                self.confirm_dialog = Some(ConfirmDialog {
                                    title: "Restore backup",
                                    message: "Restore notes from Google Drive? Matching local notes will be replaced with the backup versions.".to_owned(),
                                    action_label: "Restore",
                                    destructive: true,
                                    kind: ConfirmKind::RestoreBackup(config),
                                });
                            }
                        }
                        BackupAction::SaveConfig(config) => {
                            self.modal = None;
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
                }
                ModalWindow::About => {
                    if about_window::show(ctx, has_overlay) {
                        self.modal = None;
                    }
                }
            }
        }

        if !self.info_messages.is_empty() {
            dialogs::show_information(ctx, &mut self.info_messages);
        } else {
            match dialogs::show_confirm(ctx, &mut self.confirm_dialog) {
                ConfirmResponse::Pending => (),
                ConfirmResponse::Confirmed(ConfirmKind::RemoveTab(key)) => {
                    self.request_delete_tab(ctx, key);
                }
                ConfirmResponse::Canceled(ConfirmKind::RemoveTab(_)) => (),
                ConfirmResponse::Confirmed(ConfirmKind::RestoreBackup(config)) => {
                    self.request_restore(ctx, config);
                }
                ConfirmResponse::Canceled(ConfirmKind::RestoreBackup(_)) => (),
                ConfirmResponse::Confirmed(ConfirmKind::Exit { save_failed }) => {
                    if self.is_exiting() {
                        if save_failed {
                            self.lifecycle.confirm_force_exit();
                            self.try_finish_exit(ctx);
                        } else {
                            self.request_local_save_for_exit(ctx);
                        }
                    }
                }
                ConfirmResponse::Canceled(ConfirmKind::Exit { .. }) => {
                    self.lifecycle.cancel_exit();
                }
            }
        }
    }
}
