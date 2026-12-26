use eframe::egui;

use crate::state::config::Config;
use crate::tasks::TaskStatus;
use crate::ui::theme::{self, Palette};

pub struct BackupWindow {
    draft: Config,
    validation_error: Option<&'static str>,
}

pub enum BackupAction {
    None,
    MakeBackup(Config),
    RestoreBackup(Config),
    SaveConfig(Config),
    Close,
}

fn validated_config(draft: &mut Config) -> Result<Config, &'static str> {
    let folder = draft.backup_folder.trim();
    let file = draft.backup_file.trim();
    if folder.is_empty() && file.is_empty() {
        return Err("Folder and archive name cannot be empty.");
    }
    if folder.is_empty() {
        return Err("Folder name cannot be empty.");
    }
    if file.is_empty() {
        return Err("Archive name cannot be empty.");
    }
    draft.backup_folder = folder.to_string();
    draft.backup_file = file.to_string();
    Ok(draft.clone())
}

impl BackupWindow {
    pub fn new(config: &Config) -> Self {
        Self {
            draft: config.clone(),
            validation_error: None,
        }
    }

    pub fn show(
        &mut self,
        ctx: &egui::Context,
        statuses: &[TaskStatus],
        busy: bool,
        covered: bool,
    ) -> BackupAction {
        let draft = &mut self.draft;
        let mut validation_error = self.validation_error;
        let mut action = BackupAction::None;
        let mut canceled = false;

        let modal_resp = egui::Modal::new(egui::Id::unique("backup_modal")).show(ctx, |ui| {
            if covered {
                ui.disable();
            }
            let palette = Palette::for_visuals(ui.visuals());
            ui.set_width(410.0);

            ui.heading("Google Drive Backup");
            ui.add_space(4.0);
            ui.separator();
            ui.add_space(8.0);

            ui.label(
                egui::RichText::new("Actions")
                    .small()
                    .color(palette.text_muted),
            );
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                let button_width = (ui.available_width() - 8.0) * 0.5;
                if ui
                    .add_enabled_ui(!busy, |ui| {
                        ui.add_sized(
                            egui::vec2(button_width, 30.0),
                            egui::Button::new("Make backup"),
                        )
                    })
                    .inner
                    .clicked()
                {
                    match validated_config(draft) {
                        Ok(config) => {
                            validation_error = None;
                            action = BackupAction::MakeBackup(config);
                        }
                        Err(err) => validation_error = Some(err),
                    }
                }
                if ui
                    .add_enabled_ui(!busy, |ui| {
                        ui.add_sized(
                            egui::vec2(button_width, 30.0),
                            egui::Button::new("Restore backup"),
                        )
                    })
                    .inner
                    .clicked()
                {
                    match validated_config(draft) {
                        Ok(config) => {
                            validation_error = None;
                            action = BackupAction::RestoreBackup(config);
                        }
                        Err(err) => validation_error = Some(err),
                    }
                }
            });

            if !statuses.is_empty() {
                ui.add_space(8.0);
                for status in statuses {
                    ui.horizontal(|ui| {
                        if status.queued {
                            ui.add_space(ui.spacing().interact_size.y);
                        } else {
                            ui.spinner();
                        }
                        let text = if status.queued {
                            format!("{} (queued)", status.label)
                        } else {
                            status.label.to_owned()
                        };
                        ui.label(
                            egui::RichText::new(text)
                                .small()
                                .color(palette.text_muted),
                        );
                    });
                }
            }

            ui.add_space(10.0);
            ui.separator();
            ui.add_space(8.0);

            ui.label(
                egui::RichText::new("Settings")
                    .small()
                    .color(palette.text_muted),
            );
            ui.add_space(4.0);
            ui.checkbox(&mut draft.auto_backup, "Backup automatically after each save");

            ui.add_space(8.0);
            egui::Grid::new("backup_settings_grid")
                .num_columns(2)
                .spacing([10.0, 8.0])
                .show(ui, |ui| {
                    ui.label("Folder:");
                    if ui
                        .add(
                            egui::TextEdit::singleline(&mut draft.backup_folder)
                                .hint_text("Backups")
                                .desired_width(320.0),
                        )
                        .changed()
                    {
                        validation_error = None;
                    }
                    ui.end_row();

                    ui.label("Archive:");
                    if ui
                        .add(
                            egui::TextEdit::singleline(&mut draft.backup_file)
                                .hint_text("notepad_backup.zip")
                                .desired_width(320.0),
                        )
                        .changed()
                    {
                        validation_error = None;
                    }
                    ui.end_row();
                });

            if let Some(error) = validation_error {
                ui.add_space(6.0);
                ui.label(egui::RichText::new(error).small().color(palette.danger));
            }

            ui.add_space(14.0);
            ui.horizontal(|ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if theme::primary_button(ui, true, "Save", egui::vec2(84.0, 28.0)).clicked() {
                        match validated_config(draft) {
                            Ok(config) => {
                                validation_error = None;
                                action = BackupAction::SaveConfig(config);
                            }
                            Err(err) => validation_error = Some(err),
                        }
                    }
                    ui.add_space(4.0);
                    if ui
                        .add(egui::Button::new("Cancel").min_size(egui::vec2(76.0, 28.0)))
                        .clicked()
                    {
                        canceled = true;
                    }
                });
            });
        });

        self.validation_error = validation_error;

        if !covered && (modal_resp.should_close() || canceled) {
            return BackupAction::Close;
        }
        action
    }
}
