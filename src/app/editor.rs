use eframe::egui;

use crate::state::tab_content::TabContent;
use crate::ui::{
    password_text,
    text_editor::{self, TextEditorConfig},
    theme::{self, Palette},
};
use crate::windows::new_file_window::NewFileWindow;

use super::{operations::UnlockTabTask, ModalWindow, NotepadApp};

fn last_focused_closed_tab_id() -> egui::Id {
    egui::Id::unique("last_focused_closed_tab")
}

pub(super) fn clear_last_focused_closed_tab(ctx: &egui::Context, key: u64) {
    ctx.data_mut(|d| {
        if d.get_temp::<u64>(last_focused_closed_tab_id()) == Some(key) {
            d.remove::<u64>(last_focused_closed_tab_id());
        }
    });
}

impl NotepadApp {
    pub(super) fn show_editor(&mut self, ui: &mut egui::Ui) {
        let editing_blocked = self.editing_blocked();
        let notes_dir_busy = self.notes_dir_busy();
        let has_modal = self.has_modal();
        let active_tab = self.active_tab;
        let active_tab_busy = active_tab.is_some_and(|key| self.is_tab_busy(key));
        let tab_blocked = editing_blocked || active_tab_busy;
        let can_unlock = !tab_blocked && !notes_dir_busy;
        for (&id, editor) in &mut self.editors {
            if Some(id) != active_tab {
                editor.layout_cache.clear_galleys();
            }
        }
        let can_autofocus_password = !tab_blocked && !has_modal;
        let palette = Palette::for_visuals(ui.visuals());
        let font_size = self.state.config.font_size;
        let word_wrap = self.state.config.word_wrap;
        let ctx = ui.ctx().clone();
        let mut open_new_file = false;

        egui::CentralPanel::default()
            .frame(egui::Frame::NONE.fill(palette.editor_bg))
            .show(ui, |ui| {
                ui.add_enabled_ui(!editing_blocked, |ui| {
                    let Some(key) = active_tab else {
                        let available = ui.available_rect_before_wrap();
                        let box_rect = egui::Rect::from_center_size(
                            available.center(),
                            egui::vec2(300.0, 120.0),
                        );
                        ui.scope_builder(egui::UiBuilder::new().max_rect(box_rect), |ui| {
                            ui.vertical_centered(|ui| {
                                ui.heading("No open notes");
                                ui.add_space(4.0);
                                ui.label(
                                    egui::RichText::new(
                                        "Create a plain or password-protected note to get started.",
                                    )
                                    .color(palette.text_muted),
                                );
                                ui.add_space(12.0);
                                if theme::primary_button(
                                    ui,
                                    !editing_blocked,
                                    "New note",
                                    egui::vec2(120.0, 32.0),
                                )
                                .clicked()
                                {
                                    open_new_file = true;
                                }
                            });
                        });
                        return;
                    };

                    let Some(tab) = self.state.tabs.try_get_mut(key) else {
                        return;
                    };
                    let tab_name = tab.name.clone();
                    let mut should_unlock = false;

                    match &mut tab.content {
                        TabContent::Clear { text } | TabContent::Opened { text, .. } => {
                            clear_last_focused_closed_tab(&ctx, key);

                            egui::Frame::NONE
                                .inner_margin(egui::Margin::symmetric(14, 12))
                                .show(ui, |ui| {
                                    let editor_state = self.editors.entry(key).or_default();
                                    text_editor::show(
                                        ui,
                                        text,
                                        editor_state,
                                        TextEditorConfig {
                                            id_salt: key,
                                            font_size,
                                            word_wrap,
                                            interactive: !tab_blocked && !has_modal,
                                            text_color: palette.text_primary,
                                        },
                                    );
                                });
                        }
                        TabContent::Closed { password, error } => {
                            let available_rect = ui.available_rect_before_wrap();
                            let card_width = 340.0_f32.min(available_rect.width() - 32.0);
                            let card_height = if error.is_some() { 210.0 } else { 184.0 };
                            let center_rect = egui::Rect::from_center_size(
                                available_rect.center(),
                                egui::vec2(card_width, card_height),
                            );

                            ui.scope_builder(egui::UiBuilder::new().max_rect(center_rect), |ui| {
                                egui::Frame::new()
                                    .fill(palette.card_bg)
                                    .stroke(egui::Stroke::new(1.0, palette.border))
                                    .corner_radius(egui::CornerRadius::same(10))
                                    .inner_margin(egui::Margin::same(22))
                                    .show(ui, |ui| {
                                        ui.set_width(card_width - 44.0);
                                        ui.horizontal(|ui| {
                                            theme::draw_lock_icon(
                                                ui,
                                                true,
                                                18.0,
                                                palette.lock_closed,
                                            );
                                            ui.heading(&tab_name);
                                        });
                                        ui.add_space(4.0);
                                        ui.label(
                                            egui::RichText::new(
                                                "This note is encrypted. Enter its password to unlock.",
                                            )
                                            .small()
                                            .color(palette.text_muted),
                                        );
                                        ui.add_space(14.0);

                                        let response = ui.add(
                                            egui::TextEdit::singleline(password)
                                                .id_salt(("note_password", key))
                                                .password(true)
                                                .hint_text("Enter password")
                                                .interactive(!tab_blocked && !has_modal)
                                                .desired_width(f32::INFINITY),
                                        );
                                        password_text::clear_edit_undoer(&ctx, response.id);

                                        if response.changed() {
                                            *error = None;
                                        }

                                        let last_focused = ctx.data(|d| {
                                            d.get_temp::<u64>(last_focused_closed_tab_id())
                                        });
                                        if tab_blocked && response.has_focus() {
                                            ui.memory_mut(|m| m.surrender_focus(response.id));
                                        } else if can_autofocus_password
                                            && last_focused != Some(key)
                                        {
                                            response.request_focus();
                                            ctx.data_mut(|d| {
                                                d.insert_temp(last_focused_closed_tab_id(), key)
                                            });
                                        }

                                        if let Some(err_msg) = error.as_deref() {
                                            ui.add_space(6.0);
                                            ui.label(
                                                egui::RichText::new(err_msg)
                                                    .small()
                                                    .color(palette.danger),
                                            );
                                        }

                                        ui.add_space(12.0);
                                        let enter = response.lost_focus()
                                            && ui.input(|i| i.key_pressed(egui::Key::Enter));
                                        let clicked = theme::primary_button(
                                            ui,
                                            can_unlock,
                                            "Unlock",
                                            egui::vec2(ui.available_width(), 32.0),
                                        )
                                        .clicked();

                                        if can_unlock && (enter || clicked) {
                                            should_unlock = true;
                                        }
                                    });
                            });
                        }
                    }

                    if should_unlock {
                        self.spawn(&ctx, UnlockTabTask::new(key));
                    }
                });
            });

        if open_new_file {
            self.modal = Some(ModalWindow::NewFile(NewFileWindow::new()));
        }
    }
}
