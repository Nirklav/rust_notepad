use std::collections::VecDeque;

use eframe::egui;

use crate::ui::theme;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ConfirmKind {
    RemoveTab(u64),
    RestoreBackup,
    Exit { save_failed: bool },
}

pub struct ConfirmDialog {
    pub title: &'static str,
    pub message: String,
    pub action_label: &'static str,
    pub destructive: bool,
    pub kind: ConfirmKind,
}

pub struct InfoDialog {
    pub title: &'static str,
    pub message: String,
}

pub enum ConfirmResponse {
    Pending,
    Confirmed(ConfirmKind),
    Canceled(ConfirmKind),
}

pub fn show_confirm(ctx: &egui::Context, dialog: &mut Option<ConfirmDialog>) -> ConfirmResponse {
    let Some(current) = dialog.as_ref() else {
        return ConfirmResponse::Pending;
    };

    let mut confirmed = false;
    let mut canceled = false;
    let kind = current.kind;
    let title = current.title;
    let message = current.message.clone();
    let action_label = current.action_label;
    let destructive = current.destructive;

    let modal_resp = egui::Modal::new(egui::Id::unique("confirm_dialog")).show(ctx, |ui| {
        ui.set_width(380.0);
        ui.heading(title);
        ui.add_space(4.0);
        ui.separator();
        ui.add_space(6.0);

        egui::ScrollArea::vertical()
            .max_height(150.0)
            .show(ui, |ui| {
                ui.label(&message);
            });

        ui.add_space(14.0);
        ui.horizontal(|ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let confirm_resp = if destructive {
                    theme::danger_button(ui, true, action_label, egui::vec2(84.0, 28.0))
                } else {
                    theme::primary_button(ui, true, action_label, egui::vec2(84.0, 28.0))
                };
                if confirm_resp.clicked() {
                    confirmed = true;
                }
                ui.add_space(4.0);
                if ui
                    .add(egui::Button::new("Cancel").min_size(egui::vec2(80.0, 28.0)))
                    .clicked()
                {
                    canceled = true;
                }
            });
        });
    });

    if modal_resp.should_close() {
        canceled = true;
    }

    if confirmed {
        *dialog = None;
        ConfirmResponse::Confirmed(kind)
    } else if canceled {
        *dialog = None;
        ConfirmResponse::Canceled(kind)
    } else {
        ConfirmResponse::Pending
    }
}

pub fn show_information(ctx: &egui::Context, messages: &mut VecDeque<InfoDialog>) {
    let Some(current) = messages.front() else {
        return;
    };
    let title = current.title;
    let message = current.message.clone();

    let mut dismissed = false;

    let modal_resp = egui::Modal::new(egui::Id::unique("information_dialog")).show(ctx, |ui| {
        ui.set_width(380.0);
        ui.heading(title);
        ui.add_space(4.0);
        ui.separator();
        ui.add_space(6.0);

        egui::ScrollArea::vertical()
            .max_height(150.0)
            .show(ui, |ui| {
                ui.label(&message);
            });

        ui.add_space(14.0);
        ui.horizontal(|ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if theme::primary_button(ui, true, "Ok", egui::vec2(80.0, 28.0)).clicked() {
                    dismissed = true;
                }
            });
        });
    });

    if modal_resp.should_close() || ctx.input(|i| i.key_pressed(egui::Key::Enter)) {
        dismissed = true;
    }

    if dismissed {
        messages.pop_front();
    }
}
